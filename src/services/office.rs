use crate::config::{find_in_path, OfficeConfig};
use crate::error::{tool_failed, KeyedError};
use crate::services::process;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct OfficeConverter {
    config: OfficeConfig,
    client: Client,
}

#[derive(Deserialize)]
struct GoogleToken {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expiry_date: Option<i64>,
}

#[derive(Deserialize)]
struct TokenRefreshResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct DriveUploadResponse {
    id: String,
}

impl OfficeConverter {
    pub fn new(config: OfficeConfig) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("failed to build office http client");
        Self { config, client }
    }

    pub fn is_libreoffice_available(&self) -> bool {
        find_in_path(&self.config.libreoffice_path)
    }

    pub fn is_available(&self) -> bool {
        self.is_libreoffice_available() || self.config.has_google_drive()
    }

    /// Converts an Office document (DOCX/DOC/PPTX/PPT/XLSX/XLS) to PDF bytes.
    /// Prefers local headless LibreOffice; falls back to Google Drive API if configured.
    pub async fn convert_to_pdf(
        &self,
        input_path: &Path,
        source_mime: &str,
        google_mime: &str,
        temp_dir: &Path,
        cancel_token: CancellationToken,
    ) -> Result<Vec<u8>> {
        check_input(input_path).await?;

        if self.is_libreoffice_available() {
            return self
                .convert_with_libreoffice(input_path, temp_dir, cancel_token)
                .await;
        }

        if self.config.has_google_drive() {
            return self
                .convert_with_google_drive(input_path, source_mime, google_mime, cancel_token)
                .await;
        }

        Err(tool_failed(
            "errors.toolMissing",
            "Office conversion is not available on the server",
            "install LibreOffice (soffice) or configure Google Drive OAuth",
        ))
    }

    async fn convert_with_libreoffice(
        &self,
        input_path: &Path,
        temp_dir: &Path,
        cancel_token: CancellationToken,
    ) -> Result<Vec<u8>> {
        let profile_dir = temp_dir.join("lo-profile");
        tokio::fs::create_dir_all(&profile_dir).await?;
        let out_dir = temp_dir.join("lo-out");
        tokio::fs::create_dir_all(&out_dir).await?;

        let mut cmd = process::command(&self.config.libreoffice_path);
        cmd.arg(format!(
            "-env:UserInstallation=file://{}",
            profile_dir.display()
        ))
        .args([
            "--headless",
            "--norestore",
            "--nolockcheck",
            "--convert-to",
            "pdf",
            "--outdir",
        ])
        .arg(&out_dir)
        .arg(input_path);

        let output = process::run(
            "LibreOffice",
            cmd,
            self.config.timeout,
            &cancel_token,
            |_| async {},
        )
        .await?;

        if !output.status.success() {
            return Err(unreadable(format!(
                "LibreOffice: {}",
                output.stderr_tail.join(" | ")
            )));
        }

        // LibreOffice often exits with 0 after failing to load a file.
        let pdf_path = find_pdf_in_dir(&out_dir)
            .await
            .map_err(|err| unreadable(format!("{err}: {}", output.stderr_tail.join(" | "))))?;
        let bytes = tokio::fs::read(&pdf_path)
            .await
            .context("Failed to read converted PDF")?;
        Ok(bytes)
    }

    async fn convert_with_google_drive(
        &self,
        input_path: &Path,
        source_mime: &str,
        google_mime: &str,
        cancel_token: CancellationToken,
    ) -> Result<Vec<u8>> {
        let access_token = self.resolve_google_access_token().await?;
        let file_bytes = tokio::fs::read(input_path).await?;

        let metadata = json!({
            "name": format!("distilla_temp_{}", chrono::Utc::now().timestamp_millis()),
            "mimeType": google_mime
        });

        let form = reqwest::multipart::Form::new()
            .part(
                "metadata",
                reqwest::multipart::Part::text(metadata.to_string())
                    .mime_str("application/json; charset=UTF-8")?,
            )
            .part(
                "file",
                reqwest::multipart::Part::bytes(file_bytes).mime_str(source_mime)?,
            );

        let upload_fut = self
            .client
            .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart&fields=id")
            .bearer_auth(&access_token)
            .multipart(form)
            .send();

        let upload_res = tokio::select! {
            _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
            r = upload_fut => r.context("Google Drive upload request failed")?,
        };

        if !upload_res.status().is_success() {
            let text = upload_res.text().await.unwrap_or_default();
            return Err(anyhow!("Google Drive upload failed: {}", text));
        }

        let uploaded: DriveUploadResponse = upload_res.json().await?;
        let file_id = uploaded.id;

        let export_result = async {
            let export_url = format!(
                "https://www.googleapis.com/drive/v3/files/{}/export?mimeType=application/pdf",
                file_id
            );
            let export_res = tokio::select! {
                _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
                r = self.client.get(&export_url).bearer_auth(&access_token).send() => {
                    r.context("Google Drive export failed")?
                }
            };

            if !export_res.status().is_success() {
                let text = export_res.text().await.unwrap_or_default();
                return Err(anyhow!("Google Drive PDF export failed: {}", text));
            }
            let bytes = export_res.bytes().await?;
            Ok(bytes.to_vec())
        }
        .await;

        // Always delete temporary Drive file
        let delete_url = format!("https://www.googleapis.com/drive/v3/files/{}", file_id);
        let _ = self
            .client
            .delete(&delete_url)
            .bearer_auth(&access_token)
            .send()
            .await;

        export_result
    }

    async fn resolve_google_access_token(&self) -> Result<String> {
        let token_str = self
            .config
            .google_token_json
            .as_deref()
            .ok_or_else(|| anyhow!("GOOGLE_TOKEN not configured"))?;
        let token: GoogleToken =
            serde_json::from_str(token_str).context("Invalid GOOGLE_TOKEN JSON")?;

        let now_ms = chrono::Utc::now().timestamp_millis();
        if let (Some(access), Some(expiry)) = (token.access_token.as_ref(), token.expiry_date) {
            if expiry > now_ms + 60_000 {
                return Ok(access.clone());
            }
        }

        let refresh_token = token
            .refresh_token
            .ok_or_else(|| anyhow!("Google OAuth refresh_token missing"))?;
        let client_id = self
            .config
            .google_client_id
            .as_deref()
            .ok_or_else(|| anyhow!("GOOGLE_CLIENT_ID missing"))?;
        let client_secret = self
            .config
            .google_client_secret
            .as_deref()
            .ok_or_else(|| anyhow!("GOOGLE_CLIENT_SECRET missing"))?;

        let res = self
            .client
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("refresh_token", refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .context("Failed to refresh Google OAuth token")?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(anyhow!("Google OAuth token refresh failed: {}", text));
        }

        let refreshed: TokenRefreshResponse = res.json().await?;
        Ok(refreshed.access_token)
    }
}

/// Compound file (legacy .doc/.xls/.ppt, and encrypted .docx/.xlsx/.pptx).
const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

fn unreadable(detail: impl std::fmt::Display) -> anyhow::Error {
    tool_failed(
        "errors.officeFailed",
        "The document could not be opened",
        detail,
    )
}

/// LibreOffice only says "could not be loaded" for a password, and reads binary noise as a
/// text file, so both are looked for first.
async fn check_input(path: &Path) -> Result<()> {
    let mut head = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(4096)
        .read_to_end(&mut head)
        .await?;
    if head.starts_with(&OLE_MAGIC) {
        // The directory that names the streams may sit anywhere in the file.
        head = tokio::fs::read(path).await?;
    }
    check_content(&head)
}

fn check_content(content: &[u8]) -> Result<()> {
    if content.starts_with(&OLE_MAGIC) {
        let marker: Vec<u8> = "EncryptedPackage"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        if content.windows(marker.len()).any(|w| w == marker) {
            return Err(KeyedError::new(
                "errors.officeProtected",
                "The document is password-protected",
            )
            .into());
        }
        return Ok(());
    }
    // What is left is a zip package or a text format (RTF, HTML, CSV) under an Office name;
    // text has no NUL bytes unless it is UTF-16.
    let is_text_or_zip = content.starts_with(b"PK")
        || content.starts_with(&[0xFF, 0xFE])
        || content.starts_with(&[0xFE, 0xFF])
        || !content.contains(&0);
    if !is_text_or_zip {
        return Err(unreadable("neither an Office file nor text"));
    }
    Ok(())
}

async fn find_pdf_in_dir(dir: &Path) -> Result<PathBuf> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            return Ok(path);
        }
    }
    Err(anyhow!("LibreOffice did not produce a PDF file"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::error::error_key;

    /// Runs the converter on `content`, with `false` as a LibreOffice that fails to load it.
    async fn key_for(name: &str, content: &[u8], libreoffice: &str) -> Option<&'static str> {
        let dir = std::env::temp_dir().join(format!("distilla-office-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join(name);
        std::fs::write(&input, content).unwrap();
        let converter = OfficeConverter::new(OfficeConfig {
            libreoffice_path: libreoffice.into(),
            google_client_id: None,
            google_client_secret: None,
            google_token_json: None,
            timeout: Duration::from_secs(10),
        });
        let err = converter
            .convert_to_pdf(&input, "", "", &dir, CancellationToken::new())
            .await
            .unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        error_key(&err)
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[tokio::test]
    async fn failures_have_a_translatable_key() {
        let encrypted = [&OLE_MAGIC[..], &[0; 600], &utf16("EncryptedPackage")].concat();
        assert_eq!(
            key_for("input.docx", &encrypted, "false").await,
            Some("errors.officeProtected")
        );
        assert_eq!(
            key_for("input.docx", b"PK\x03\x04cut off", "false").await,
            Some("errors.officeFailed")
        );
        // Binary noise: LibreOffice would import it as text and "succeed".
        assert_eq!(
            key_for("input.xls", &[7, 0, 200, 0, 13], "true").await,
            Some("errors.officeFailed")
        );
        assert_eq!(
            key_for("input.docx", b"PK\x03\x04", "no-such-program").await,
            Some("errors.toolMissing")
        );
    }

    #[test]
    fn text_based_and_real_office_files_are_passed_on() {
        for content in [
            &b"{\\rtf1 hello}"[..],
            b"<html><table></table></html>",
            b"a,b\n1,2\n",
            b"\xff\xfea\x00,\x00b\x00",
            b"PK\x03\x04\x00\x00",
            &[&OLE_MAGIC[..], &[0; 600]].concat(),
        ] {
            assert!(check_content(content).is_ok(), "{content:?}");
        }
    }
}
