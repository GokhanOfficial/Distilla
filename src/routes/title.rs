use crate::config::ModelError;
use crate::prompts::sanitize_filename;
use crate::routes::{acquire_slot, json_error, model_error, AppState, ClientIp};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct TitleRequest {
    pub markdown: String,
    pub model: Option<String>,
}

pub async fn generate(
    State(state): State<AppState>,
    client: ClientIp,
    Json(payload): Json<TitleRequest>,
) -> Response {
    if payload.markdown.trim().is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Markdown content is required",
            "errors.noContent",
        );
    }

    let model = payload
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    if model.is_some_and(|m| !state.config.openai.is_known_model(m)) {
        return model_error(ModelError::NotAllowed, "CONVERT_MODELS or SUMMARIZE_MODELS");
    }

    let _permit = match acquire_slot(&state.request_limits, client) {
        Ok(permit) => permit,
        Err(resp) => return resp,
    };

    match state
        .openai
        .generate_filename(&payload.markdown, model)
        .await
    {
        Ok(title) => Json(json!({
            "success": true,
            "title": title,
            "fallback": false
        }))
        .into_response(),
        Err(err) => {
            tracing::warn!("Filename generation failed, using fallback: {}", err);
            let from_h1 = crate::services::pdf::extract_metadata(&payload.markdown)
                .title
                .map(|h| sanitize_filename(&h))
                .filter(|n| n != "document");
            let title =
                from_h1.unwrap_or_else(|| format!("document-{}", &Uuid::new_v4().to_string()[..8]));
            Json(json!({
                "success": true,
                "title": title,
                "fallback": true
            }))
            .into_response()
        }
    }
}
