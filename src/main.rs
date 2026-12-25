mod config;
mod error;
mod formats;
mod jobs;
mod limits;
mod prompts;
mod routes;
mod services;
mod temp;

use crate::config::AppConfig;
use crate::jobs::JobManager;
use crate::limits::ActiveLimiter;
use crate::routes::AppState;
use crate::services::media::MediaEncoder;
use crate::services::office::OfficeConverter;
use crate::services::openai::OpenAiService;
use crate::services::pdf::PdfService;
use axum::extract::DefaultBodyLimit;
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use rust_embed::Embed;
use std::net::SocketAddr;
use std::sync::Arc;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

#[derive(Embed)]
#[folder = "web/dist/"]
struct FrontendAssets;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("distilla=info,tower_http=info")),
        )
        .init();

    let mut config = AppConfig::load();
    // Lives until the server stops; its lock marks the folder as in use.
    let temp = temp::claim(&config.temp_root)?;
    config.temp_root = temp.path.clone();
    let config = Arc::new(config);

    let state = build_state(config.clone());
    let jobs = state.jobs.clone();
    let app = build_router(state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    tracing::info!(
        "Distilla server listening on http://localhost:{} (max upload: {} MB)",
        config.port,
        config.max_upload_size_mb
    );
    if !state.openai.is_configured() {
        tracing::warn!("OPENAI_API_KEY is not set!");
    }
    if config.api_token.is_none() {
        tracing::info!("API_TOKEN is not set: anyone who can reach this server can use it");
    }

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let temp_root = config.temp_root.clone();

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(jobs, temp_root))
    .await?;

    Ok(())
}

fn build_state(config: Arc<AppConfig>) -> AppState {
    let openai = OpenAiService::new(config.openai.clone());
    let media = MediaEncoder::new(config.media.clone());
    let office = OfficeConverter::new(config.office.clone());
    let heavy = Arc::new(tokio::sync::Semaphore::new(config.heavy_max_concurrency));
    let pdf = PdfService::new(
        config.pdf.clone(),
        heavy.clone(),
        config.app_name.clone(),
        config.app_url.clone(),
        config.temp_root.clone(),
    );

    AppState {
        config: config.clone(),
        jobs: JobManager::new(),
        openai,
        media,
        office,
        pdf,
        heavy,
        job_limits: ActiveLimiter::new(config.max_active_jobs, config.max_jobs_per_ip),
        request_limits: ActiveLimiter::new(config.max_active_jobs, config.max_jobs_per_ip),
    }
}

fn build_router(state: AppState) -> Router {
    // Upload route disables default 2MB limit; convert::start_job streams and enforces config.max_upload_bytes()
    let upload_route = Router::new()
        .route("/api/convert/jobs", post(routes::convert::start_job))
        .layer(DefaultBodyLimit::disable());

    let api_routes = Router::new()
        .route("/api/config", get(routes::config::public_config))
        .route("/api/convert/jobs/{id}", get(routes::convert::get_job))
        .route(
            "/api/convert/jobs/{id}/events",
            get(routes::convert::job_events),
        )
        .route(
            "/api/convert/jobs/{id}/cancel",
            post(routes::convert::cancel_job),
        )
        .route("/api/summarize/jobs/{id}", get(routes::summarize::get_job))
        .route(
            "/api/summarize/jobs/{id}/events",
            get(routes::summarize::job_events),
        )
        .route(
            "/api/summarize/jobs/{id}/cancel",
            post(routes::summarize::cancel_job),
        )
        .layer(DefaultBodyLimit::max(64 * 1024));

    // JSON escaping can grow the text (newlines, quotes), so allow twice the text limit;
    // start_job enforces the exact limit.
    let text_body_limit = state.config.text_max_input_bytes() as usize * 2 + 64 * 1024;
    let summarize_route = Router::new()
        .route("/api/summarize/jobs", post(routes::summarize::start_job))
        .layer(DefaultBodyLimit::max(text_body_limit));

    // Text-only endpoints: smaller body limit to bound memory.
    let text_routes = Router::new()
        .route("/api/pdf", post(routes::pdf::generate))
        .route("/api/generate-title", post(routes::title::generate))
        .layer(DefaultBodyLimit::max(5 * 1024 * 1024));

    let protected = upload_route
        .merge(api_routes)
        .merge(summarize_route)
        .merge(text_routes)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            routes::auth::require_token,
        ));

    let public = Router::new()
        .route("/api/health", get(routes::config::health))
        .route("/api/auth", post(routes::auth::login))
        .layer(DefaultBodyLimit::max(16 * 1024));

    let mut app = Router::new()
        .merge(protected)
        .merge(public)
        .fallback(serve_frontend)
        .layer(CompressionLayer::new());
    if let Some(cors) = build_cors(&state.config.cors_origins) {
        app = app.layer(cors);
    }
    app.layer(TraceLayer::new_for_http()).with_state(state)
}

/// `None` means same-origin only: without CORS headers browsers refuse to hand responses
/// to other sites.
fn build_cors(origins: &[String]) -> Option<CorsLayer> {
    let allow_origin = if origins.iter().any(|o| o == "*") {
        AllowOrigin::any()
    } else {
        let values: Vec<HeaderValue> = origins
            .iter()
            .filter_map(|origin| match HeaderValue::from_str(origin) {
                Ok(value) => Some(value),
                Err(_) => {
                    tracing::warn!("Ignoring invalid CORS_ORIGIN entry: {:?}", origin);
                    None
                }
            })
            .collect();
        if values.is_empty() {
            return None;
        }
        AllowOrigin::list(values)
    };
    Some(
        CorsLayer::new()
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            .allow_headers([header::CONTENT_TYPE, header::ACCEPT, header::AUTHORIZATION])
            .allow_origin(allow_origin),
    )
}

async fn serve_frontend(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');

    // Never fall back to index.html for unknown /api/* paths
    if raw_path.starts_with("api/") || raw_path == "api" {
        return routes::json_error(
            StatusCode::NOT_FOUND,
            "Endpoint not found",
            "errors.notFound",
        );
    }

    let path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(asset) = FrontendAssets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime.as_ref().to_string()),
                (header::CACHE_CONTROL, cache.to_string()),
            ],
            asset.data.into_owned(),
        )
            .into_response();
    }

    // SPA fallback to index.html
    if let Some(index) = FrontendAssets::get("index.html") {
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::CACHE_CONTROL, "no-cache".to_string()),
            ],
            index.data.into_owned(),
        )
            .into_response();
    }

    (
        StatusCode::SERVICE_UNAVAILABLE,
        "Frontend build not embedded. Run `cd web && npm run build` first.",
    )
        .into_response()
}

async fn shutdown_signal(jobs: JobManager, temp_root: std::path::PathBuf) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Shutdown signal received — cancelling active jobs and cleaning temp files");
    jobs.cancel_all().await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let _ = std::fs::remove_dir_all(&temp_root);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::time::Duration;

    /// A chat-completions endpoint that echoes the model and stops at the token limit.
    /// Model "slow" never answers, "broken" fails with a 500 and "quota" sends some text
    /// followed by an error event.
    async fn spawn_fake_ai() -> String {
        async fn completions(body: String) -> Response {
            let body: Value = serde_json::from_str(&body).unwrap();
            let model = body["model"].as_str().unwrap().to_string();
            if model == "slow" {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
            if model == "broken" {
                return (StatusCode::INTERNAL_SERVER_ERROR, "overloaded").into_response();
            }
            if model == "quota" {
                return format!(
                    "data: {}\n\ndata: {}\n\n",
                    json!({"choices":[{"delta":{"content":"partial"}}]}),
                    json!({"error":{"message":"quota exceeded"}})
                )
                .into_response();
            }
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{"content":model},"finish_reason":"length"}]})
            )
            .into_response()
        }
        serve(Router::new().route("/chat/completions", post(completions))).await
    }

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
        format!("http://{}", addr)
    }

    async fn spawn_app(customize: impl FnOnce(&mut AppConfig)) -> String {
        let mut config = AppConfig::load();
        config.temp_root = std::env::temp_dir().join("distilla-tests");
        config.cors_origins = vec![];
        config.api_token = None;
        config.client_ip_header = None;
        config.max_active_jobs = 10;
        config.max_jobs_per_ip = 3;
        config.text_max_input_mb = 1;
        config.openai.api_key = "test".into();
        config.openai.base_url = spawn_fake_ai().await;
        for models in [
            &mut config.openai.convert_models,
            &mut config.openai.summarize_models,
        ] {
            *models = ["cheap", "slow", "broken", "quota"]
                .map(|id| crate::config::ModelOption {
                    id: id.into(),
                    label: id.into(),
                })
                .to_vec();
        }
        config.openai.default_convert_model = Some("cheap".into());
        config.openai.default_summarize_model = Some("cheap".into());
        config.openai.filename_model = None;
        customize(&mut config);
        serve(build_router(build_state(Arc::new(config)))).await
    }

    async fn convert(base: &str, model: &str, text: Vec<u8>) -> (u16, Value) {
        let form = reqwest::multipart::Form::new()
            .text("model", model.to_string())
            .part(
                "file",
                reqwest::multipart::Part::bytes(text).file_name("a.txt"),
            );
        let resp = reqwest::Client::new()
            .post(format!("{}/api/convert/jobs", base))
            .multipart(form)
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    }

    async fn post_json(base: &str, path: &str, body: Value, xff: &str) -> (u16, Value) {
        let resp = reqwest::Client::new()
            .post(format!("{}{}", base, path))
            .header("x-forwarded-for", xff)
            .json(&body)
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    }

    #[tokio::test]
    async fn rejects_models_outside_the_allowlist() {
        let base = spawn_app(|_| {}).await;
        let (status, body) = convert(&base, "expensive", b"hi".to_vec()).await;
        assert_eq!(
            (status, &body["errorKey"]),
            (400, &json!("errors.modelNotAllowed"))
        );

        for path in ["/api/summarize/jobs", "/api/generate-title"] {
            let request = json!({"markdown": "hi", "model": "expensive"});
            let (status, body) = post_json(&base, path, request, "").await;
            assert_eq!(
                (status, &body["errorKey"]),
                (400, &json!("errors.modelNotAllowed"))
            );
        }
    }

    #[tokio::test]
    async fn token_limit_completes_with_a_warning() {
        let base = spawn_app(|_| {}).await;
        let (status, body) = convert(&base, "cheap", b"hi".to_vec()).await;
        assert_eq!(status, 202);
        let url = format!(
            "{}/api/convert/jobs/{}",
            base,
            body["jobId"].as_str().unwrap()
        );
        // The event stream ends when the job does.
        let events = reqwest::get(format!("{}/events", url)).await.unwrap();
        events.text().await.unwrap();
        let snapshot: Value = reqwest::get(&url).await.unwrap().json().await.unwrap();
        assert_eq!(snapshot["status"], "completed");
        assert_eq!(snapshot["markdown"], "cheap");
        assert_eq!(snapshot["warningKey"], "warnings.aiLength");
    }

    #[tokio::test]
    async fn ai_failures_have_a_translatable_key_and_keep_the_text() {
        let base = spawn_app(|_| {}).await;
        for (model, text) in [("broken", ""), ("quota", "partial")] {
            let request = json!({"markdown": "hi", "model": model});
            let (status, body) = post_json(&base, "/api/summarize/jobs", request, "").await;
            assert_eq!(status, 202);
            let url = format!(
                "{}/api/summarize/jobs/{}",
                base,
                body["jobId"].as_str().unwrap()
            );
            let events = reqwest::get(format!("{}/events", url)).await.unwrap();
            events.text().await.unwrap();
            let snapshot: Value = reqwest::get(&url).await.unwrap().json().await.unwrap();
            assert_eq!(snapshot["status"], "failed", "{model}");
            assert_eq!(snapshot["markdown"], text, "{model}");
            assert_eq!(snapshot["errorKey"], "errors.aiRequestFailed", "{model}");
        }
    }

    #[tokio::test]
    async fn oversized_text_is_rejected() {
        let base = spawn_app(|_| {}).await;
        let text = "a\n".repeat(600 * 1024);
        let (status, body) = convert(&base, "cheap", text.clone().into_bytes()).await;
        assert_eq!(
            (status, &body["errorKey"]),
            (413, &json!("errors.textTooLarge"))
        );
        // Far more than fits into socket buffers: the client must still get the response.
        let (status, _) = convert(&base, "cheap", vec![b'a'; 32 << 20]).await;
        assert_eq!(status, 413);
        // Over the exact limit, and over the request body limit.
        for text in [text.clone(), text.repeat(3)] {
            let request = json!({"markdown": text});
            let (status, body) = post_json(&base, "/api/summarize/jobs", request, "").await;
            assert_eq!(
                (status, &body["errorKey"]),
                (413, &json!("errors.textTooLarge"))
            );
        }
    }

    #[tokio::test]
    async fn limits_concurrent_jobs_and_frees_cancelled_slots() {
        let base = spawn_app(|c| {
            c.max_active_jobs = 3;
            c.max_jobs_per_ip = 2;
        })
        .await;
        let start = |ip: &'static str| {
            let request = json!({"markdown": "hi", "model": "slow"});
            post_json(&base, "/api/summarize/jobs", request, ip)
        };
        let (status, first) = start("203.0.113.1").await;
        assert_eq!(status, 202);
        assert_eq!(start("203.0.113.1").await.0, 202);
        let (status, body) = start("203.0.113.1").await;
        assert_eq!(
            (status, &body["errorKey"]),
            (429, &json!("errors.tooManyJobs"))
        );
        assert_eq!(start("203.0.113.2").await.0, 202);
        let (status, body) = start("203.0.113.2").await;
        assert_eq!(
            (status, &body["errorKey"]),
            (429, &json!("errors.serverBusy"))
        );

        let cancel = format!(
            "/api/summarize/jobs/{}/cancel",
            first["jobId"].as_str().unwrap()
        );
        assert_eq!(post_json(&base, &cancel, json!({}), "").await.0, 200);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(start("203.0.113.1").await.0, 202);
    }

    #[tokio::test]
    async fn api_token_protects_everything_but_health() {
        let base = spawn_app(|c| c.api_token = Some("s3cret".into())).await;
        let client = reqwest::Client::new();
        let get = |path: &str| client.get(format!("{}{}", base, path));

        assert_eq!(get("/api/health").send().await.unwrap().status(), 200);
        for path in [
            "/api/config",
            "/api/convert/jobs/x",
            "/api/summarize/jobs/x/events",
        ] {
            assert_eq!(get(path).send().await.unwrap().status(), 401, "{}", path);
        }
        assert_eq!(convert(&base, "cheap", b"hi".to_vec()).await.0, 401);

        let config = get("/api/config")
            .bearer_auth("s3cret")
            .send()
            .await
            .unwrap();
        assert_eq!(config.status(), 200);

        let login = |token: &str| {
            client
                .post(format!("{}/api/auth", base))
                .header("x-forwarded-proto", "https")
                .json(&json!({"token": token}))
                .send()
        };
        assert_eq!(login("wrong").await.unwrap().status(), 401);
        let resp = login("s3cret").await.unwrap();
        let cookie = resp.headers()["set-cookie"].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly; SameSite=Strict") && cookie.ends_with("; Secure"));
        let pair = cookie.split(';').next().unwrap();
        let config = get("/api/config")
            .header("cookie", pair)
            .send()
            .await
            .unwrap();
        assert_eq!(config.status(), 200);
    }

    #[tokio::test]
    async fn cors_is_closed_unless_configured() {
        let allowed = |base: String| async move {
            let resp = reqwest::Client::new()
                .get(format!("{}/api/health", base))
                .header("origin", "https://b.example")
                .send()
                .await
                .unwrap();
            resp.headers()
                .get("access-control-allow-origin")
                .map(|v| v.to_str().unwrap().to_string())
        };
        let with = |origins: &[&str]| {
            let origins = origins.iter().map(|o| o.to_string()).collect();
            spawn_app(|c| c.cors_origins = origins)
        };
        assert_eq!(allowed(with(&[]).await).await, None);
        assert_eq!(allowed(with(&["https://a.example"]).await).await, None);
        assert_eq!(
            allowed(with(&["https://a.example", "https://b.example"]).await).await,
            Some("https://b.example".into())
        );
        assert_eq!(allowed(with(&["*"]).await).await, Some("*".into()));
    }
}
