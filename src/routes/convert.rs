use crate::error::KeyedError;
use crate::formats::{detect_format, FormatKind, FormatSpec};
use crate::jobs::JobKind;
use crate::limits::ActivePermit;
use crate::routes::{acquire_slot, json_error, model_error, stream_job_events, AppState, ClientIp};
use crate::services::openai::{BinarySource, PreparedInput};
use axum::extract::multipart::MultipartError;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// A stalled upload would otherwise hold its job slot forever.
const UPLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const REJECTED_UPLOAD_DRAIN: Duration = Duration::from_secs(60);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    "Failed to remove temp directory {}: {}",
                    self.path.display(),
                    err
                );
            }
        }
    }
}

/// POST /api/convert/jobs - Single-step streaming multipart upload to isolated temp dir + async job start
pub async fn start_job(
    State(state): State<AppState>,
    client: ClientIp,
    mut multipart: Multipart,
) -> Response {
    let resp = match acquire_slot(&state.job_limits, client) {
        Ok(permit) => receive_and_start(state, permit, &mut multipart).await,
        Err(resp) => resp,
    };
    if !resp.status().is_success() {
        // Browsers report a network error instead of our response if the connection closes
        // while they are still sending, so discard the rest of a rejected upload.
        let _ = tokio::time::timeout(REJECTED_UPLOAD_DRAIN, async {
            while let Ok(Some(_)) = multipart.next_field().await {}
        })
        .await;
    }
    resp
}

async fn receive_and_start(
    state: AppState,
    permit: ActivePermit,
    multipart: &mut Multipart,
) -> Response {
    let job_dir = state
        .config
        .temp_root
        .join(format!("job-{}", Uuid::new_v4()));
    if let Err(err) = tokio::fs::create_dir_all(&job_dir).await {
        tracing::error!("Failed to create job temp dir: {}", err);
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to prepare upload storage",
            "errors.serverError",
        );
    }

    let mut guard = Some(TempDirGuard::new(job_dir.clone()));
    let mut requested_model: Option<String> = None;
    let mut saved_file: Option<(PathBuf, String, &'static FormatSpec)> = None;

    loop {
        let mut field = match with_upload_timeout(multipart.next_field()).await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(resp) => return resp,
        };
        let field_name = field.name().unwrap_or_default().to_string();

        if field_name == "model" {
            requested_model = match with_upload_timeout(field.text()).await {
                Ok(value) => Some(value),
                Err(resp) => return resp,
            };
            continue;
        }

        if field_name == "file" && saved_file.is_none() {
            let orig_name = field
                .file_name()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "upload".to_string());
            let content_type = field.content_type().unwrap_or_default().to_string();

            let Some(spec) = detect_format(&orig_name, &content_type) else {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    format!("Unsupported file format: {} ({})", orig_name, content_type),
                    "errors.unsupportedFormat",
                );
            };

            let target_path = job_dir.join(format!("input{}", spec.primary_ext));
            let mut file = match tokio::fs::File::create(&target_path).await {
                Ok(f) => f,
                Err(err) => {
                    tracing::error!("Failed to create temp upload file: {}", err);
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to store uploaded file",
                        "errors.uploadFailed",
                    );
                }
            };

            let is_text = matches!(spec.kind, FormatKind::Text);
            let max_bytes = if is_text {
                state
                    .config
                    .text_max_input_bytes()
                    .min(state.config.max_upload_bytes())
            } else {
                state.config.max_upload_bytes()
            };
            let mut total_written: u64 = 0;
            loop {
                match with_upload_timeout(field.chunk()).await {
                    Ok(Some(chunk)) => {
                        total_written += chunk.len() as u64;
                        if total_written > max_bytes {
                            drop(file);
                            return json_error(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                format!(
                                    "File exceeds the maximum size of {} MB",
                                    max_bytes / (1024 * 1024)
                                ),
                                if is_text {
                                    "errors.textTooLarge"
                                } else {
                                    "errors.fileTooLarge"
                                },
                            );
                        }
                        if let Err(err) = file.write_all(&chunk).await {
                            tracing::error!("Failed writing upload chunk: {}", err);
                            return json_error(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "Failed while saving uploaded file",
                                "errors.uploadFailed",
                            );
                        }
                    }
                    Ok(None) => break,
                    Err(resp) => return resp,
                }
            }

            if let Err(err) = file.flush().await {
                tracing::error!("Failed flushing uploaded file: {}", err);
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Failed to finalize uploaded file",
                    "errors.uploadFailed",
                );
            }

            if total_written == 0 {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "Uploaded file is empty",
                    "errors.emptyFile",
                );
            }

            saved_file = Some((target_path, orig_name, spec));
        }
    }

    let Some((input_path, filename, spec)) = saved_file else {
        return json_error(StatusCode::BAD_REQUEST, "No file uploaded", "errors.noFile");
    };

    let selected_model = match state
        .config
        .openai
        .resolve_convert_model(requested_model.as_deref())
    {
        Ok(model) => model,
        Err(err) => return model_error(err, "CONVERT_MODELS"),
    };

    let (job_id, cancel_token) = state
        .jobs
        .create_job(JobKind::Convert, Some(filename.clone()))
        .await;

    tracing::info!(
        job_id = %job_id,
        file = %filename,
        format = spec.name,
        model = %selected_model,
        "Started single-file conversion job"
    );

    // Move ownership of the temp dir cleanup guard into the background task
    let task_guard = guard.take().expect("guard present");
    let task_state = state.clone();
    let task_job_id = job_id.clone();

    tokio::spawn(async move {
        let _permit = permit;
        let _cleanup_guard = task_guard;
        run_conversion_job(
            task_state,
            task_job_id,
            input_path,
            filename,
            spec,
            selected_model,
            job_dir,
            cancel_token,
        )
        .await;
    });

    (
        StatusCode::ACCEPTED,
        Json(json!({
            "success": true,
            "jobId": job_id,
            "status": "pending"
        })),
    )
        .into_response()
}

/// Awaits the next piece of the upload; `Err` is the response to send.
#[allow(clippy::result_large_err)]
async fn with_upload_timeout<T>(
    read: impl std::future::Future<Output = Result<T, MultipartError>>,
) -> Result<T, Response> {
    match tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, read).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => {
            tracing::warn!("Multipart upload interrupted: {}", err);
            Err(json_error(
                StatusCode::BAD_REQUEST,
                format!("Upload interrupted: {}", err),
                "errors.uploadFailed",
            ))
        }
        Err(_) => {
            tracing::warn!("Multipart upload stalled");
            Err(json_error(
                StatusCode::REQUEST_TIMEOUT,
                "Upload stalled",
                "errors.uploadFailed",
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_conversion_job(
    state: AppState,
    job_id: String,
    input_path: PathBuf,
    filename: String,
    spec: &'static FormatSpec,
    model: String,
    job_dir: PathBuf,
    cancel_token: CancellationToken,
) {
    // Office/ffmpeg/binary prep is RAM-heavy: take a global permit, released before
    // the (long, low-memory) AI streaming phase.
    let heavy_permit = if matches!(spec.kind, FormatKind::Text) {
        None
    } else {
        match state.heavy.clone().try_acquire_owned() {
            Ok(p) => Some(p),
            Err(_) => {
                state
                    .jobs
                    .set_phase(&job_id, "queued", "progress.queued", 5, None)
                    .await;
                tokio::select! {
                    _ = cancel_token.cancelled() => {
                        state.jobs.cancel(&job_id).await;
                        return;
                    }
                    p = state.heavy.clone().acquire_owned() => p.ok(),
                }
            }
        }
    };

    state
        .jobs
        .set_phase(&job_id, "preparing", "progress.preparing", 10, None)
        .await;

    let prepared = match prepare_input(
        &state,
        &job_id,
        &input_path,
        &filename,
        spec,
        &job_dir,
        cancel_token.clone(),
    )
    .await
    {
        Ok(inp) => inp,
        Err(err) => {
            if cancel_token.is_cancelled() {
                state.jobs.cancel(&job_id).await;
            } else {
                tracing::error!(job_id = %job_id, "Preparation failed: {}", err);
                state.jobs.fail(&job_id, &err).await;
            }
            return;
        }
    };

    drop(heavy_permit);

    if cancel_token.is_cancelled() {
        state.jobs.cancel(&job_id).await;
        return;
    }

    state
        .jobs
        .set_phase(&job_id, "ai-conversion", "progress.aiConverting", 65, None)
        .await;

    let jobs_for_chunk = state.jobs.clone();
    let job_id_for_chunk = job_id.clone();

    match state
        .openai
        .stream_convert(prepared, &model, cancel_token.clone(), move |delta| {
            let jobs = jobs_for_chunk.clone();
            let jid = job_id_for_chunk.clone();
            async move {
                jobs.append_chunk(&jid, &delta).await;
            }
        })
        .await
    {
        Ok(output) => {
            if cancel_token.is_cancelled() {
                state.jobs.cancel(&job_id).await;
            } else {
                let warning = output.incomplete.map(|i| i.warning_key());
                tracing::info!(
                    job_id = %job_id,
                    chars = output.text.len(),
                    warning,
                    "Conversion completed"
                );
                state
                    .jobs
                    .complete(&job_id, output.text, None, warning)
                    .await;
            }
        }
        Err(err) => {
            if cancel_token.is_cancelled() {
                state.jobs.cancel(&job_id).await;
            } else {
                tracing::error!(job_id = %job_id, "AI conversion failed: {}", err);
                state.jobs.fail(&job_id, &err).await;
            }
        }
    }
}

fn ai_input_too_large(size: u64, limit_mb: u64) -> anyhow::Error {
    KeyedError::new(
        "errors.aiInputTooLarge",
        format!(
            "File is too large to send to the AI model ({} MB > {} MB limit, AI_MAX_INPUT_MB)",
            size / (1024 * 1024),
            limit_mb
        ),
    )
    .into()
}

/// Rejects documents/images larger than AI_MAX_INPUT_MB before they are sent to the model.
async fn ensure_ai_input_size(state: &AppState, path: &FsPath) -> anyhow::Result<()> {
    let size = tokio::fs::metadata(path).await?.len();
    if size > state.config.ai_max_input_bytes() {
        return Err(ai_input_too_large(size, state.config.ai_max_input_mb));
    }
    Ok(())
}

/// Loads a text upload into memory only if it is within `limit_mb`.
async fn read_text_input(path: &FsPath, limit_mb: u64) -> anyhow::Result<String> {
    let size = tokio::fs::metadata(path).await?.len();
    if size > limit_mb * 1024 * 1024 {
        return Err(KeyedError::new(
            "errors.textTooLarge",
            format!("Text exceeds the {} MB limit (TEXT_MAX_INPUT_MB)", limit_mb),
        )
        .into());
    }
    let bytes = tokio::fs::read(path).await?;
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

async fn prepare_input(
    state: &AppState,
    job_id: &str,
    input_path: &FsPath,
    filename: &str,
    spec: &'static FormatSpec,
    job_dir: &FsPath,
    cancel_token: CancellationToken,
) -> anyhow::Result<PreparedInput> {
    match spec.kind {
        FormatKind::Text => {
            let content = read_text_input(input_path, state.config.text_max_input_mb).await?;
            Ok(PreparedInput::Text {
                content,
                filename: filename.to_string(),
            })
        }
        FormatKind::Image => {
            ensure_ai_input_size(state, input_path).await?;
            Ok(PreparedInput::Image {
                source: BinarySource::File(input_path.to_path_buf()),
                mime: spec.canonical_mime.to_string(),
            })
        }
        FormatKind::Pdf => {
            ensure_ai_input_size(state, input_path).await?;
            Ok(PreparedInput::Pdf {
                source: BinarySource::File(input_path.to_path_buf()),
                filename: filename.to_string(),
            })
        }
        FormatKind::Office { google_mime } => {
            state
                .jobs
                .set_phase(
                    job_id,
                    "office-conversion",
                    "progress.officeConverting",
                    25,
                    None,
                )
                .await;
            let pdf_bytes = state
                .office
                .convert_to_pdf(
                    input_path,
                    spec.canonical_mime,
                    google_mime,
                    job_dir,
                    cancel_token,
                )
                .await?;
            let max = state.config.ai_max_input_bytes();
            if pdf_bytes.len() as u64 > max {
                return Err(ai_input_too_large(
                    pdf_bytes.len() as u64,
                    state.config.ai_max_input_mb,
                ));
            }
            Ok(PreparedInput::Pdf {
                source: BinarySource::Bytes(pdf_bytes),
                filename: format!("{}.pdf", filename),
            })
        }
        FormatKind::DirectAudio { .. } | FormatKind::EncodeAudio | FormatKind::EncodeVideo => {
            let jobs_ref = state.jobs.clone();
            let jid = job_id.to_string();
            let prepared_audio = state
                .media
                .prepare_audio(input_path, spec, job_dir, cancel_token, move |mp| {
                    let jobs = jobs_ref.clone();
                    let jid = jid.clone();
                    async move {
                        let overall = 15 + ((mp.percent as u16 * 45) / 100) as u8;
                        jobs.set_phase(
                            &jid,
                            "media-encoding",
                            "progress.mediaEncoding",
                            overall.min(60),
                            Some(mp),
                        )
                        .await;
                    }
                })
                .await?;

            tracing::info!(
                job_id = %job_id,
                format = %prepared_audio.format,
                size_bytes = prepared_audio.size_bytes,
                bitrate_kbps = ?prepared_audio.bitrate_kbps,
                "Audio prepared for AI"
            );
            Ok(PreparedInput::Audio {
                source: BinarySource::File(prepared_audio.path.clone()),
                format: prepared_audio.format,
            })
        }
    }
}

pub async fn get_job(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.jobs.get_snapshot(&id).await {
        Some(snap) => Json(snap).into_response(),
        None => json_error(StatusCode::NOT_FOUND, "Job not found", "errors.jobNotFound"),
    }
}

pub async fn job_events(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    stream_job_events(state, id).await
}

pub async fn cancel_job(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.jobs.cancel(&id).await {
        Some(snap) => {
            tracing::info!(job_id = %id, "Conversion job cancelled");
            Json(json!({ "success": true, "job": snap })).into_response()
        }
        None => json_error(StatusCode::NOT_FOUND, "Job not found", "errors.jobNotFound"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::error_key;

    #[tokio::test]
    async fn text_input_is_size_checked_before_reading() {
        let path = std::env::temp_dir().join(format!("distilla-text-{}", Uuid::new_v4()));
        // Sparse 8 GiB file: reading it would be slow and exhaust memory.
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(8 << 30).unwrap();
        let err = read_text_input(&path, 5).await.unwrap_err();
        assert_eq!(error_key(&err), Some("errors.textTooLarge"));

        std::fs::write(&path, b"caf\xe9").unwrap();
        assert_eq!(read_text_input(&path, 5).await.unwrap(), "caf\u{fffd}");
        std::fs::remove_file(&path).unwrap();
    }
}
