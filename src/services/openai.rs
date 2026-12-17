use crate::config::{OpenAiConfig, PdfInputMode};
use crate::prompts::{
    clean_ai_filename, clean_markdown_fence, sanitize_filename, DOCUMENT_PROMPT, FILENAME_PROMPT,
    MEDIA_PROMPT, SUMMARIZE_PROMPT,
};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// Binary payload for the AI request. `File` is streamed from disk and base64-encoded
/// on the fly, so memory stays O(chunk) regardless of file size.
#[derive(Debug)]
pub enum BinarySource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug)]
pub enum PreparedInput {
    Text {
        content: String,
        filename: String,
    },
    Image {
        source: BinarySource,
        mime: String,
    },
    Pdf {
        source: BinarySource,
        filename: String,
    },
    Audio {
        source: BinarySource,
        format: String,
    },
}

/// Raw bytes per base64 chunk; a multiple of 3 so no padding appears mid-stream.
const B64_CHUNK_RAW: usize = 3 * 64 * 1024;

#[derive(Clone)]
pub struct OpenAiService {
    client: Client,
    config: OpenAiConfig,
}

impl OpenAiService {
    pub fn new(config: OpenAiConfig) -> Self {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client");
        Self { client, config }
    }

    pub fn is_configured(&self) -> bool {
        !self.config.api_key.trim().is_empty()
    }

    pub async fn stream_convert<F, Fut>(
        &self,
        input: PreparedInput,
        model: &str,
        cancel_token: CancellationToken,
        on_chunk: F,
    ) -> Result<String>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        // The binary data is never put into the JSON tree: a unique token marks its
        // place, and the request body is streamed as prefix + base64(file) + suffix.
        let token = format!("__distilla_bin_{}__", uuid::Uuid::new_v4().simple());
        let mut binary: Option<BinarySource> = None;

        let (content_parts, is_media) = match input {
            PreparedInput::Text { content, filename } => (
                vec![json!({
                    "type": "text",
                    "text": format!(
                        "{}\n\n---\nDosya: {}\n---\n{}",
                        DOCUMENT_PROMPT, filename, content
                    )
                })],
                false,
            ),
            PreparedInput::Image { source, mime } => {
                binary = Some(source);
                let url = format!("data:{};base64,{}", mime, token);
                (
                    vec![
                        json!({ "type": "image_url", "image_url": { "url": url } }),
                        json!({ "type": "text", "text": DOCUMENT_PROMPT }),
                    ],
                    false,
                )
            }
            PreparedInput::Pdf { source, filename } => {
                binary = Some(source);
                let data_uri = format!("data:application/pdf;base64,{}", token);
                let pdf_part = match self.config.pdf_input_mode {
                    PdfInputMode::File => json!({
                        "type": "file",
                        "file": { "filename": filename, "file_data": data_uri }
                    }),
                    PdfInputMode::ImageUrl => {
                        json!({ "type": "image_url", "image_url": { "url": data_uri } })
                    }
                };
                (
                    vec![pdf_part, json!({ "type": "text", "text": DOCUMENT_PROMPT })],
                    false,
                )
            }
            PreparedInput::Audio { source, format } => {
                binary = Some(source);
                (
                    vec![
                        json!({
                            "type": "input_audio",
                            "input_audio": { "data": token, "format": format }
                        }),
                        json!({ "type": "text", "text": MEDIA_PROMPT }),
                    ],
                    true,
                )
            }
        };

        let mut payload = json!({
            "model": model,
            "messages": [{ "role": "user", "content": null }],
            "stream": true,
            "temperature": if is_media { 0.15 } else { 0.1 },
            "top_p": 0.95
        });
        set_value(
            &mut payload,
            "/messages/0/content",
            Value::Array(content_parts),
        );

        let json_bytes = serde_json::to_vec(&payload).context("Failed to serialize AI request")?;
        drop(payload);

        let (body, content_length) = match binary {
            None => {
                let len = json_bytes.len() as u64;
                (reqwest::Body::from(json_bytes), len)
            }
            Some(source) => build_streamed_body(json_bytes, token.as_bytes(), source).await?,
        };

        let raw = self
            .stream_chat_completion(body, content_length, cancel_token, on_chunk)
            .await?;
        Ok(clean_markdown_fence(&raw))
    }

    pub async fn stream_summarize<F, Fut>(
        &self,
        markdown: &str,
        model: &str,
        cancel_token: CancellationToken,
        on_chunk: F,
    ) -> Result<String>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        let payload = json!({
            "model": model,
            "messages": [
                {
                    "role": "user",
                    "content": format!("{}\n\n{}", SUMMARIZE_PROMPT, markdown)
                }
            ],
            "stream": true,
            "temperature": 0.3,
            "top_p": 0.95
        });
        let json_bytes = serde_json::to_vec(&payload).context("Failed to serialize AI request")?;
        drop(payload);
        let len = json_bytes.len() as u64;

        let raw = self
            .stream_chat_completion(reqwest::Body::from(json_bytes), len, cancel_token, on_chunk)
            .await?;
        Ok(clean_markdown_fence(&raw))
    }

    pub async fn generate_filename(
        &self,
        markdown: &str,
        model_override: Option<&str>,
    ) -> Result<String> {
        if !self.is_configured() {
            return Err(anyhow!("OPENAI_API_KEY is not configured"));
        }

        let model = self
            .config
            .filename_model
            .as_deref()
            .or(model_override)
            .or(self.config.default_summarize_model.as_deref())
            .or(self.config.default_convert_model.as_deref())
            .ok_or_else(|| anyhow!("No AI model configured for filename generation"))?;

        let sample = sample_markdown(markdown, 4000);
        let prompt = format!("{}\n{}\n\nDosya adı:", FILENAME_PROMPT, sample);

        let payload = json!({
            "model": model,
            "messages": [
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "temperature": 0.3,
            // Reasoning models spend tokens on thinking; keep room for the answer.
            "max_tokens": 8192,
            "reasoning_effort": "low",
            "top_p": 0.8
        });

        let url = format!("{}/chat/completions", self.config.base_url);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.config.api_key)
            .timeout(Duration::from_secs(30))
            .json(&payload)
            .send()
            .await
            .context("Failed to reach AI API for filename generation")?;

        let status = response.status();
        let body: Value = response
            .json()
            .await
            .context("Invalid JSON response from AI API")?;

        if !status.is_success() {
            let msg = extract_api_error(&body).unwrap_or_else(|| format!("HTTP {}", status));
            return Err(anyhow!("AI API error: {}", msg));
        }

        let finish_reason = body
            .pointer("/choices/0/finish_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let text = body
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if text.trim().is_empty() {
            return Err(anyhow!(
                "AI returned empty filename (finish_reason: {})",
                finish_reason
            ));
        }

        let name = sanitize_filename(&clean_ai_filename(text));
        if name == "document" {
            return Err(anyhow!(
                "AI filename unusable after sanitizing (finish_reason: {}, raw: {:?})",
                finish_reason,
                text.chars().take(80).collect::<String>()
            ));
        }
        Ok(name)
    }

    async fn stream_chat_completion<F, Fut>(
        &self,
        body: reqwest::Body,
        content_length: u64,
        cancel_token: CancellationToken,
        mut on_chunk: F,
    ) -> Result<String>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        let url = format!("{}/chat/completions", self.config.base_url);

        let send_fut = self
            .client
            .post(&url)
            .bearer_auth(&self.config.api_key)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            // Explicit length: some proxies reject chunked uploads.
            .header("Content-Length", content_length)
            .body(body)
            .send();

        let response = tokio::select! {
            _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
            res = send_fut => res.context("Failed to connect to AI API")?,
        };

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| extract_api_error(&v))
                .unwrap_or_else(|| {
                    if text.is_empty() {
                        format!("HTTP {}", status)
                    } else {
                        text.chars().take(300).collect()
                    }
                });
            return Err(anyhow!("AI API error ({}): {}", status.as_u16(), detail));
        }

        let mut stream = response.bytes_stream();
        let mut buffer: Vec<u8> = Vec::with_capacity(4096);
        let mut full_text = String::new();

        loop {
            let next_chunk = tokio::select! {
                _ = cancel_token.cancelled() => return Err(anyhow!("Cancelled")),
                item = stream.next() => item,
            };

            let Some(chunk_result) = next_chunk else {
                break;
            };
            let bytes = chunk_result.context("AI stream read error")?;
            buffer.extend_from_slice(&bytes);

            while let Some(newline_pos) = buffer.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = buffer.drain(..=newline_pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with(':') {
                    continue;
                }
                if let Some(data) = trimmed.strip_prefix("data:") {
                    let data = data.trim();
                    if data == "[DONE]" {
                        return Ok(full_text);
                    }
                    if let Ok(parsed) = serde_json::from_str::<Value>(data) {
                        if let Some(err) = extract_api_error(&parsed) {
                            return Err(anyhow!("AI stream error: {}", err));
                        }
                        if let Some(delta) = parsed
                            .pointer("/choices/0/delta/content")
                            .and_then(|v| v.as_str())
                        {
                            if !delta.is_empty() {
                                full_text.push_str(delta);
                                on_chunk(delta.to_string()).await;
                            }
                        }
                    }
                }
            }
        }

        // Handle non-SSE JSON response if proxy ignored stream=true
        if full_text.is_empty() && !buffer.is_empty() {
            if let Ok(parsed) = serde_json::from_slice::<Value>(&buffer) {
                if let Some(err) = extract_api_error(&parsed) {
                    return Err(anyhow!("AI API error: {}", err));
                }
                if let Some(content) = parsed
                    .pointer("/choices/0/message/content")
                    .and_then(|v| v.as_str())
                {
                    full_text.push_str(content);
                    on_chunk(content.to_string()).await;
                }
            }
        }

        Ok(full_text)
    }
}

/// Splits the serialized JSON at `token` and returns a body that streams
/// `prefix + base64(source) + suffix`, plus its exact length.
async fn build_streamed_body(
    json_bytes: Vec<u8>,
    token: &[u8],
    source: BinarySource,
) -> Result<(reqwest::Body, u64)> {
    let pos = find_subslice(&json_bytes, token)
        .ok_or_else(|| anyhow!("internal: binary placeholder missing from AI request"))?;
    let prefix = bytes::Bytes::copy_from_slice(&json_bytes[..pos]);
    let suffix = bytes::Bytes::copy_from_slice(&json_bytes[pos + token.len()..]);
    drop(json_bytes);

    let raw_len = match &source {
        BinarySource::File(path) => tokio::fs::metadata(path)
            .await
            .with_context(|| format!("Failed to stat {}", path.display()))?
            .len(),
        BinarySource::Bytes(b) => b.len() as u64,
    };
    let total = prefix.len() as u64 + base64_len(raw_len) + suffix.len() as u64;

    let middle: futures_util::stream::BoxStream<'static, std::io::Result<bytes::Bytes>> =
        match source {
            BinarySource::Bytes(b) => {
                let encoded = BASE64.encode(&b);
                drop(b);
                futures_util::stream::once(async move { Ok(bytes::Bytes::from(encoded)) }).boxed()
            }
            BinarySource::File(path) => {
                let file = tokio::fs::File::open(&path)
                    .await
                    .with_context(|| format!("Failed to open {}", path.display()))?;
                base64_file_stream(file, raw_len).boxed()
            }
        };

    let stream = futures_util::stream::once(async move { Ok(prefix) })
        .chain(middle)
        .chain(futures_util::stream::once(async move { Ok(suffix) }));
    Ok((reqwest::Body::wrap_stream(stream), total))
}

/// Reads `file` in B64_CHUNK_RAW blocks and yields base64 text. Fails if the file
/// length differs from `expected_len` (the declared Content-Length would be wrong).
fn base64_file_stream(
    file: tokio::fs::File,
    expected_len: u64,
) -> impl futures_util::Stream<Item = std::io::Result<bytes::Bytes>> + Send + 'static {
    futures_util::stream::try_unfold(
        (file, 0u64, false),
        move |(mut file, read, done)| async move {
            if done {
                return Ok(None);
            }
            let mut buf = vec![0u8; B64_CHUNK_RAW];
            let mut filled = 0;
            while filled < buf.len() {
                let n = file.read(&mut buf[filled..]).await?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            let read = read + filled as u64;
            let eof = filled < buf.len();
            if eof && read != expected_len {
                return Err(std::io::Error::other(format!(
                    "file size changed while streaming ({} != {})",
                    read, expected_len
                )));
            }
            if filled == 0 {
                return Ok(None);
            }
            let encoded = BASE64.encode(&buf[..filled]);
            Ok(Some((bytes::Bytes::from(encoded), (file, read, eof))))
        },
    )
}

fn base64_len(raw: u64) -> u64 {
    raw.div_ceil(3) * 4
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Replaces the value at JSON pointer `ptr` by move (no clone).
fn set_value(target: &mut Value, ptr: &str, value: Value) {
    if let Some(slot) = target.pointer_mut(ptr) {
        *slot = value;
    }
}

fn extract_api_error(val: &Value) -> Option<String> {
    val.pointer("/error/message")
        .and_then(|v| v.as_str())
        .or_else(|| val.pointer("/error").and_then(|v| v.as_str()))
        .or_else(|| val.pointer("/detail").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
}

fn sample_markdown(markdown: &str, edge_chars: usize) -> String {
    let total = markdown.chars().count();
    if total <= edge_chars * 2 {
        return markdown.to_string();
    }
    let first: String = markdown.chars().take(edge_chars).collect();
    let last: String = markdown.chars().skip(total - edge_chars).collect();
    format!("{}\n\n[...]\n\n{}", first, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_file_as_exact_base64() {
        let dir = std::env::temp_dir().join(format!("distilla-b64-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        // Spans several chunks and ends on a non-multiple of 3.
        let data: Vec<u8> = (0..(B64_CHUNK_RAW * 2 + 7))
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        let path = dir.join("in.bin");
        tokio::fs::write(&path, &data).await.unwrap();

        let file = tokio::fs::File::open(&path).await.unwrap();
        let chunks: Vec<_> = base64_file_stream(file, data.len() as u64)
            .collect::<Vec<_>>()
            .await;
        let joined: Vec<u8> = chunks
            .into_iter()
            .flat_map(|c| c.unwrap().to_vec())
            .collect();
        assert_eq!(joined, BASE64.encode(&data).into_bytes());
        assert_eq!(joined.len() as u64, base64_len(data.len() as u64));

        // A wrong expected length must fail rather than send a bad Content-Length.
        let file = tokio::fs::File::open(&path).await.unwrap();
        let results: Vec<_> = base64_file_stream(file, data.len() as u64 + 1)
            .collect::<Vec<_>>()
            .await;
        assert!(results.iter().any(|r| r.is_err()));

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn finds_placeholder_in_serialized_json() {
        let token = "__distilla_bin_abc__";
        let v = json!({ "url": format!("data:application/pdf;base64,{}", token) });
        let bytes = serde_json::to_vec(&v).unwrap();
        let pos = find_subslice(&bytes, token.as_bytes()).unwrap();
        assert_eq!(&bytes[..pos], br#"{"url":"data:application/pdf;base64,"#);
        assert_eq!(&bytes[pos + token.len()..], br#""}"#);
    }

    #[test]
    fn samples_unicode_safely() {
        let s = "ğ".repeat(100);
        let sampled = sample_markdown(&s, 20);
        assert!(sampled.contains("[...]"));
        assert!(sampled.chars().count() < 60);
    }
}
