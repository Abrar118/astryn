//! Security middleware for the phone web server.
//! Runs around every route (including 404/405 responses) in strict order:
//! Funnel header -> Host -> Origin & Content-Type (non-GET) -> session cookie.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;
use time::OffsetDateTime;

use super::routes::PhoneCtx;
use super::store;

pub const SESSION_COOKIE_NAME: &str = "__Host-astryn";
pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(15);

pub const CSP_HEADER_VALUE: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const FUNNEL_HEADER: &str = "tailscale-funnel-request";

/// Authenticated phone session ID stored in request extensions by `middleware`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(pub i64);

/// Lowercase DNS host with 3 or more labels, ending in `.ts.net`, at most 253 bytes,
/// with no port and no path.
pub fn valid_host(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 || !s.ends_with(".ts.net") {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 3 {
        return false;
    }
    labels.iter().all(|label| valid_label(label))
}

fn valid_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) || !is_alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_alnum(b) || b == b'-')
}

pub fn json_error(status: StatusCode, msg: &'static str) -> Response {
    let body = json!({ "error": msg }).to_string();
    Response::builder()
        .status(status)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(Body::from(body))
        .expect("static error response is valid")
}

fn is_json_content_type(raw: &str) -> bool {
    let media = raw.split(';').next().unwrap_or("").trim();
    media.eq_ignore_ascii_case("application/json")
}

fn single_header_eq(headers: &HeaderMap, name: header::HeaderName, expected: &str) -> bool {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (Some(val), None) => val.to_str().ok() == Some(expected),
        _ => false,
    }
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    let mut found: Option<&str> = None;
    for val in headers.get_all(header::COOKIE).iter() {
        let raw = val.to_str().ok()?;
        for part in raw.split(';') {
            let Some((name, value)) = part.trim().split_once('=') else {
                continue;
            };
            if name == SESSION_COOKIE_NAME {
                if found.is_some() || value.is_empty() {
                    return None;
                }
                found = Some(value);
            }
        }
    }
    found
}

fn finish(mut resp: Response, is_api: bool, is_news_image: bool) -> Response {
    let cacheable = is_news_image && resp.status() == StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP_HEADER_VALUE),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if is_api && !cacheable {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

pub async fn middleware(
    State(ctx): State<Arc<PhoneCtx>>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let is_api = path == "/api" || path.starts_with("/api/");
    let is_pair = req.method() == Method::POST && path == "/api/pair";
    let is_news_image = req.method() == Method::GET && path.starts_with("/api/news/image/");

    // 1. Refuse Tailscale Funnel requests outright.
    if req.headers().contains_key(FUNNEL_HEADER) {
        return finish(
            json_error(StatusCode::FORBIDDEN, "Funnel requests are not allowed."),
            is_api,
            is_news_image,
        );
    }

    // 2. Require exactly one Host header matching the configured phone host.
    if !single_header_eq(req.headers(), header::HOST, &ctx.host) {
        return finish(
            json_error(StatusCode::MISDIRECTED_REQUEST, "Wrong host."),
            is_api,
            is_news_image,
        );
    }

    // 3. Non-GET requests require exact Origin and application/json Content-Type.
    if req.method() != Method::GET {
        if !single_header_eq(req.headers(), header::ORIGIN, &ctx.expected_origin) {
            return finish(
                json_error(StatusCode::FORBIDDEN, "Wrong origin."),
                is_api,
                is_news_image,
            );
        }
        let mut cts = req.headers().get_all(header::CONTENT_TYPE).iter();
        let ct_ok = match (cts.next(), cts.next()) {
            (Some(val), None) => val.to_str().ok().is_some_and(is_json_content_type),
            _ => false,
        };
        if !ct_ok {
            return finish(
                json_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Expected JSON."),
                is_api,
                is_news_image,
            );
        }
    }

    // 4. Every /api/* route except POST /api/pair requires a valid session cookie.
    if is_api && !is_pair {
        let Some(token) = session_cookie(req.headers()) else {
            return finish(
                json_error(StatusCode::UNAUTHORIZED, "Sign in required."),
                is_api,
                is_news_image,
            );
        };
        let session_id =
            match store::authenticate(&ctx.pool, token, OffsetDateTime::now_utc()).await {
                Ok(Some(id)) => id,
                Ok(None) => {
                    return finish(
                        json_error(StatusCode::UNAUTHORIZED, "Sign in required."),
                        is_api,
                        is_news_image,
                    );
                }
                Err(_) => {
                    return finish(
                        json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
                        is_api,
                        is_news_image,
                    );
                }
            };
        req.extensions_mut().insert(SessionId(session_id));
    }

    finish(next.run(req).await, is_api, is_news_image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_host_checks_format_case_port_and_suffix() {
        for bad in [
            "a.ts.net.evil.com",
            "A.b.ts.net",
            "a.b.ts.net:443",
            "ts.net",
            ".ts.net",
            "a..ts.net",
            "-a.ts.net",
            "a-.ts.net",
            "a.ts.net/",
            "a.ts.net.",
            "a.b.ts.net/path",
            "",
        ] {
            assert!(!valid_host(bad), "expected false for {bad:?}");
        }

        let too_long = format!(
            "{}.{}.{}.{}.ts.net",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(56)
        );
        assert!(too_long.len() > 253);
        assert!(!valid_host(&too_long));

        let label_too_long = format!("{}.ts.net", "a".repeat(64));
        assert!(!valid_host(&label_too_long));

        assert!(valid_host("a.ts.net"));
        assert!(valid_host("my-pc.tail1234.ts.net"));
        assert!(valid_host("0.1.ts.net"));
    }

    #[test]
    fn is_json_content_type_allows_parameters_only() {
        assert!(is_json_content_type("application/json"));
        assert!(is_json_content_type("application/json; charset=utf-8"));
        assert!(is_json_content_type("Application/JSON;charset=UTF-8"));
        assert!(!is_json_content_type("application/json-patch+json"));
        assert!(!is_json_content_type("text/plain"));
        assert!(!is_json_content_type(""));
    }

    #[test]
    fn session_cookie_rejects_duplicates_and_empty_values() {
        let mut h = HeaderMap::new();
        assert_eq!(session_cookie(&h), None);

        h.insert(
            header::COOKIE,
            "other=1; __Host-astryn=tok123".parse().unwrap(),
        );
        assert_eq!(session_cookie(&h), Some("tok123"));

        h.append(header::COOKIE, "__Host-astryn=other".parse().unwrap());
        assert_eq!(session_cookie(&h), None);

        let mut empty = HeaderMap::new();
        empty.insert(header::COOKIE, "__Host-astryn=".parse().unwrap());
        assert_eq!(session_cookie(&empty), None);
    }
}
