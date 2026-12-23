pub mod auth;
pub mod config;
pub mod convert;
pub mod pdf;
pub mod summarize;
pub mod title;

use crate::config::{AppConfig, ModelError};
use crate::jobs::{JobEvent, JobManager};
use crate::limits::{client_ip, ActiveLimiter, ActivePermit, LimitError};
use crate::services::media::MediaEncoder;
use crate::services::office::OfficeConverter;
use crate::services::openai::OpenAiService;
use crate::services::pdf::PdfService;
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream::Stream;
use serde_json::json;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub jobs: JobManager,
    pub openai: OpenAiService,
    pub media: MediaEncoder,
    pub office: OfficeConverter,
    pub pdf: PdfService,
    /// Shared permit pool for RAM-heavy work; see AppConfig::heavy_max_concurrency.
    pub heavy: Arc<tokio::sync::Semaphore>,
    /// Convert/summarize jobs, held from upload start until the job ends.
    pub job_limits: ActiveLimiter,
    /// PDF and filename requests. Separate, so exporting works while jobs are running.
    pub request_limits: ActiveLimiter,
}

/// Client address for the per-IP limits; `None` if it cannot be determined.
pub struct ClientIp(pub Option<IpAddr>);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = state.config.client_ip_header.as_deref();
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .and_then(|info| client_ip(info.0.ip(), &parts.headers, header)),
        ))
    }
}

/// Takes a slot or returns the 429 response to send.
#[allow(clippy::result_large_err)]
pub fn acquire_slot(limiter: &ActiveLimiter, ip: ClientIp) -> Result<ActivePermit, Response> {
    limiter.try_acquire(ip.0).map_err(|err| {
        let (message, key) = match err {
            LimitError::PerIp => (
                "Too many concurrent jobs from your address; wait for one to finish",
                "errors.tooManyJobs",
            ),
            LimitError::Global => ("Server is busy, try again shortly", "errors.serverBusy"),
        };
        json_error(StatusCode::TOO_MANY_REQUESTS, message, key)
    })
}

pub fn model_error(err: ModelError, env_name: &str) -> Response {
    match err {
        ModelError::NotConfigured => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("No AI model configured (set {} in .env)", env_name),
            "errors.noModelConfigured",
        ),
        ModelError::NotAllowed => json_error(
            StatusCode::BAD_REQUEST,
            format!("Model is not allowed (not listed in {})", env_name),
            "errors.modelNotAllowed",
        ),
    }
}

pub fn json_error(status: StatusCode, error: impl Into<String>, error_key: &str) -> Response {
    (
        status,
        Json(json!({
            "error": error.into(),
            "errorKey": error_key
        })),
    )
        .into_response()
}

/// Shared SSE stream builder for both conversion and summarization jobs.
pub async fn stream_job_events(state: AppState, job_id: String) -> Response {
    let Some((initial_snapshot, rx)) = state.jobs.subscribe(&job_id).await else {
        return json_error(StatusCode::NOT_FOUND, "Job not found", "errors.jobNotFound");
    };

    let jobs_mgr = state.jobs.clone();
    let stream = async_stream(job_id, initial_snapshot, rx, jobs_mgr);

    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response()
}

fn async_stream(
    job_id: String,
    initial_snapshot: crate::jobs::JobSnapshot,
    mut rx: broadcast::Receiver<JobEvent>,
    jobs_mgr: JobManager,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let (tx, rx_out) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);

    tokio::spawn(async move {
        let already_done = initial_snapshot.status.is_terminal();
        if let Ok(payload) = serde_json::to_string(&initial_snapshot) {
            if tx
                .send(Ok(Event::default().event("snapshot").data(payload)))
                .await
                .is_err()
            {
                return;
            }
        }
        if already_done {
            return;
        }

        loop {
            match rx.recv().await {
                Ok(event) => {
                    let is_done = matches!(event, JobEvent::Done { .. });
                    let event_name = match event {
                        JobEvent::State { .. } => "state",
                        JobEvent::Chunk { .. } => "chunk",
                        JobEvent::Done { .. } => "done",
                    };
                    if let Ok(payload) = serde_json::to_string(&event) {
                        if tx
                            .send(Ok(Event::default().event(event_name).data(payload)))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    if is_done {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(snap) = jobs_mgr.get_snapshot(&job_id).await {
                        let done = snap.status.is_terminal();
                        if let Ok(payload) = serde_json::to_string(&snap) {
                            if tx
                                .send(Ok(Event::default().event("snapshot").data(payload)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        if done {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    tokio_stream::wrappers::ReceiverStream::new(rx_out)
}
