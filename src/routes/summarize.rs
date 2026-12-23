use crate::jobs::JobKind;
use crate::routes::{acquire_slot, json_error, model_error, stream_job_events, AppState, ClientIp};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub struct SummarizeRequest {
    pub markdown: String,
    pub model: Option<String>,
}

pub async fn start_job(
    State(state): State<AppState>,
    client: ClientIp,
    payload: Result<Json<SummarizeRequest>, JsonRejection>,
) -> Response {
    let limit_mb = state.config.text_max_input_mb;
    let payload = match payload {
        Ok(Json(payload)) => payload,
        Err(err) if err.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return text_too_large(limit_mb)
        }
        Err(err) => return json_error(err.status(), err.body_text(), "errors.badRequest"),
    };
    if payload.markdown.len() as u64 > state.config.text_max_input_bytes() {
        return text_too_large(limit_mb);
    }

    let text = payload.markdown.trim().to_string();
    if text.is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Text cannot be empty",
            "errors.emptyText",
        );
    }

    let model = match state
        .config
        .openai
        .resolve_summarize_model(payload.model.as_deref())
    {
        Ok(model) => model,
        Err(err) => return model_error(err, "SUMMARIZE_MODELS"),
    };

    let permit = match acquire_slot(&state.job_limits, client) {
        Ok(permit) => permit,
        Err(resp) => return resp,
    };

    let (job_id, cancel_token) = state.jobs.create_job(JobKind::Summarize, None).await;
    tracing::info!(job_id = %job_id, model = %model, "Started summarization job");

    let task_state = state.clone();
    let task_job_id = job_id.clone();

    tokio::spawn(async move {
        let _permit = permit;
        task_state
            .jobs
            .set_phase(
                &task_job_id,
                "ai-conversion",
                "progress.summarizing",
                15,
                None,
            )
            .await;

        let jobs_ref = task_state.jobs.clone();
        let jid_ref = task_job_id.clone();

        match task_state
            .openai
            .stream_summarize(&text, &model, cancel_token.clone(), move |delta| {
                let jobs = jobs_ref.clone();
                let jid = jid_ref.clone();
                async move {
                    jobs.append_chunk(&jid, &delta).await;
                }
            })
            .await
        {
            Ok(output) => {
                if cancel_token.is_cancelled() {
                    task_state.jobs.cancel(&task_job_id).await;
                    return;
                }

                let title = match task_state
                    .openai
                    .generate_filename(&output.text, Some(&model))
                    .await
                {
                    Ok(t) => Some(t),
                    Err(err) => {
                        tracing::warn!("Summary filename generation failed: {}", err);
                        Some("summary".to_string())
                    }
                };

                let warning = output.incomplete.map(|i| i.warning_key());
                if let Some(warning) = warning {
                    tracing::warn!(job_id = %task_job_id, warning, "Summary is incomplete");
                }
                task_state
                    .jobs
                    .complete(&task_job_id, output.text, title, warning)
                    .await;
            }
            Err(err) => {
                if cancel_token.is_cancelled() {
                    task_state.jobs.cancel(&task_job_id).await;
                } else {
                    tracing::error!(job_id = %task_job_id, "Summarization failed: {}", err);
                    task_state.jobs.fail(&task_job_id, &err).await;
                }
            }
        }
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

fn text_too_large(limit_mb: u64) -> Response {
    json_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("Text exceeds the {} MB limit (TEXT_MAX_INPUT_MB)", limit_mb),
        "errors.textTooLarge",
    )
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
            tracing::info!(job_id = %id, "Summarization job cancelled");
            Json(json!({ "success": true, "job": snap })).into_response()
        }
        None => json_error(StatusCode::NOT_FOUND, "Job not found", "errors.jobNotFound"),
    }
}
