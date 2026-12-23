//! Optional shared-token protection (`API_TOKEN`). API clients send
//! `Authorization: Bearer <token>`; the web UI exchanges the token for an HttpOnly
//! cookie because `EventSource` cannot send headers.

use crate::routes::{json_error, AppState};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

const COOKIE_NAME: &str = "distilla_token";
const COOKIE_MAX_AGE_SECS: u32 = 30 * 24 * 60 * 60;

#[derive(Deserialize)]
pub struct LoginRequest {
    pub token: String,
}

pub async fn require_token(State(state): State<AppState>, req: Request, next: Next) -> Response {
    match state.config.api_token.as_deref() {
        Some(expected) if !is_authorized(req.headers(), expected) => unauthorized(),
        _ => next.run(req).await,
    }
}

/// POST /api/auth - checks the token and stores it as an HttpOnly cookie
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Response {
    let Some(expected) = state.config.api_token.as_deref() else {
        return Json(json!({ "success": true })).into_response();
    };
    let token = payload.token.trim();
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        return unauthorized();
    }

    let https = headers
        .get("x-forwarded-proto")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"https"));
    let cookie = format!(
        "{}={}; Path=/api; HttpOnly; SameSite=Strict; Max-Age={}{}",
        COOKIE_NAME,
        URL_SAFE_NO_PAD.encode(token),
        COOKIE_MAX_AGE_SECS,
        if https { "; Secure" } else { "" }
    );
    let mut resp = Json(json!({ "success": true })).into_response();
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, value);
    }
    resp
}

fn unauthorized() -> Response {
    json_error(
        StatusCode::UNAUTHORIZED,
        "Missing or invalid API token",
        "errors.unauthorized",
    )
}

fn is_authorized(headers: &HeaderMap, expected: &str) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .is_some_and(|(_, token)| constant_time_eq(token.trim().as_bytes(), expected.as_bytes()));

    bearer
        || headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter(|(name, _)| *name == COOKIE_NAME)
            .filter_map(|(_, value)| URL_SAFE_NO_PAD.decode(value).ok())
            .any(|token| constant_time_eq(&token, expected.as_bytes()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(name, value.parse().unwrap());
        headers
    }

    #[test]
    fn accepts_bearer_and_cookie() {
        let token = "s3cret; ğ";
        assert!(is_authorized(
            &with(header::AUTHORIZATION, "Bearer plain"),
            "plain"
        ));
        let cookie = format!("a=b; {}={}", COOKIE_NAME, URL_SAFE_NO_PAD.encode(token));
        assert!(is_authorized(&with(header::COOKIE, &cookie), token));
    }

    #[test]
    fn rejects_wrong_or_missing_token() {
        assert!(!is_authorized(&HeaderMap::new(), "plain"));
        for value in ["Bearer plai", "Bearer plainx", "Basic plain", "plain"] {
            assert!(!is_authorized(&with(header::AUTHORIZATION, value), "plain"));
        }
        assert!(!is_authorized(
            &with(header::COOKIE, "distilla_token=plain"),
            "plain"
        ));
    }
}
