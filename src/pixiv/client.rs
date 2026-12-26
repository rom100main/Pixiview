//! Low-level async Pixiv HTTP transport (`reqwest`), CSRF token cache,
//! `next_url` origin validation, and HTTP error classification.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, ORIGIN,
    REFERER, RETRY_AFTER, USER_AGENT,
};
use serde::Deserialize;
use url::{Host, Url};

use super::auth::OAuthRefreshCoordinator;
use super::runtime::{AbortOnDrop, shared_tokio_runtime};
use super::types::{
    AccessToken, ApiError, PhpSessionId, TransportErrorKind, deserialize_null_default,
};

const API_HOST: &str = "app-api.pixiv.net";
const BOOKMARKS_PATH: &str = "/v1/user/bookmarks/illust";
const PIXIV_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const PIXIV_WEB_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Validates that a `next_url` returned by Pixiv's App API points strictly to `https://app-api.pixiv.net`.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if the URL fails scheme, host, or origin checks.
pub fn validate_app_api_next_url(raw: &str) -> Result<Url, ApiError> {
    let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid next_url"))?;
    let valid_host =
        matches!(url.host(), Some(Host::Domain(host)) if host.eq_ignore_ascii_case(API_HOST));
    if url.scheme() != "https"
        || !valid_host
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !url.path().starts_with('/')
    {
        return Err(ApiError::ProtocolViolation("unexpected next_url origin"));
    }
    Ok(url)
}

/// Validates that a `next_url` returned by Pixiv's bookmark API points
/// strictly to `https://app-api.pixiv.net/v1/user/bookmarks/illust`.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if the URL fails scheme, host, or path checks.
pub fn validate_bookmarks_next_url(raw: &str) -> Result<Url, ApiError> {
    let url = validate_app_api_next_url(raw)?;
    if url.path() != BOOKMARKS_PATH {
        return Err(ApiError::ProtocolViolation("unexpected next_url origin"));
    }
    Ok(url)
}

pub fn body_snippet(body: &str) -> String {
    let trimmed = body.trim();
    let mut snippet: String = trimmed.chars().take(500).collect();
    if trimmed.chars().count() > 500 {
        snippet.push('…');
    }
    snippet
}

pub fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    let seconds = raw.parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

#[derive(Debug, Deserialize)]
struct PixivErrorEnvelope {
    error: Option<PixivErrorBody>,
}

#[derive(Debug, Default, Deserialize)]
struct PixivErrorBody {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    user_message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    message: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    reason: String,
}

fn extract_error_detail(body: &str) -> Option<String> {
    let envelope: PixivErrorEnvelope = serde_json::from_str(body).ok()?;
    let err = envelope.error?;
    for candidate in [&err.message, &err.user_message, &err.reason] {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

pub(super) fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn is_pixiv_oauth_error(text: &str) -> bool {
    contains_ascii_ci(text, "oauth")
        || contains_ascii_ci(text, "invalid_grant")
        || contains_ascii_ci(text, "invalid_token")
        || contains_ascii_ci(text, "access token")
}

fn is_pixiv_rate_limit_error(text: &str) -> bool {
    contains_ascii_ci(text, "rate limit") || contains_ascii_ci(text, "too many requests")
}

/// Classifies a non-2xx Pixiv HTTP response, handling Pixiv App API quirks
/// where expired OAuth tokens and rate limits are frequently returned as HTTP `400`/`403`.
#[must_use]
pub fn classify_http_error(status: u16, retry_after: Option<Duration>, body: &str) -> ApiError {
    let detail = extract_error_detail(body);
    let inspect = detail.as_deref().unwrap_or(body);

    if status == 401 || (status == 400 && is_pixiv_oauth_error(inspect)) {
        return ApiError::Unauthorized;
    }
    if status == 429 || (matches!(status, 400 | 403) && is_pixiv_rate_limit_error(inspect)) {
        return ApiError::RateLimited { retry_after };
    }
    match status {
        403 => ApiError::Forbidden,
        404 => ApiError::NotFound,
        code => ApiError::HttpStatus { code, detail },
    }
}

/// Async Pixiv HTTP client for OAuth, App API, and Web Ajax operations.
#[derive(Clone)]
pub struct PixivClient {
    pub(super) http: reqwest::Client,
    web_http: reqwest::Client,
    csrf_token: Arc<Mutex<Option<String>>>,
    pub(super) refresh_coordinator: Arc<OAuthRefreshCoordinator>,
}

impl PixivClient {
    /// Initializes the underlying `reqwest` clients.
    ///
    /// # Errors
    /// Returns [`ApiError::Network`] if TLS or client initialization fails.
    pub fn new() -> Result<Self, ApiError> {
        let mut default_headers = HeaderMap::new();
        default_headers.insert(USER_AGENT, HeaderValue::from_static(PIXIV_USER_AGENT));
        default_headers.insert("app-os", HeaderValue::from_static("android"));
        default_headers.insert("app-os-version", HeaderValue::from_static("11"));
        default_headers.insert("app-version", HeaderValue::from_static("5.0.234"));

        let http = reqwest::Client::builder()
            .default_headers(default_headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| ApiError::from_reqwest(&error))?;

        let mut web_headers = HeaderMap::new();
        web_headers.insert(USER_AGENT, HeaderValue::from_static(PIXIV_WEB_USER_AGENT));
        web_headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        web_headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));

        let web_http = reqwest::Client::builder()
            .default_headers(web_headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| ApiError::from_reqwest(&error))?;

        Ok(Self {
            http,
            web_http,
            csrf_token: Arc::new(Mutex::new(None)),
            refresh_coordinator: Arc::new(OAuthRefreshCoordinator::default()),
        })
    }

    /// Clears in-memory CSRF and singleflight OAuth refresh caches (called on sign-out).
    pub fn clear_auth_caches(&self) {
        self.clear_csrf_token();
        self.refresh_coordinator.invalidate();
    }

    pub(super) fn cached_csrf_token(&self) -> Option<String> {
        self.csrf_token.lock().ok().and_then(|guard| guard.clone())
    }

    pub(super) fn store_csrf_token(&self, token: String) {
        if let Ok(mut guard) = self.csrf_token.lock() {
            *guard = Some(token);
        }
    }

    pub(super) fn clear_csrf_token(&self) {
        if let Ok(mut guard) = self.csrf_token.lock() {
            *guard = None;
        }
    }

    pub(super) async fn get_app_api_json<T: serde::de::DeserializeOwned>(
        &self,
        access_token: &AccessToken,
        url: Url,
    ) -> Result<T, ApiError> {
        let auth_header = HeaderValue::from_str(&format!("Bearer {}", access_token.as_str()))
            .map_err(|_| ApiError::ProtocolViolation("invalid bearer token header"))?;
        let runtime = shared_tokio_runtime()?;
        let client = self.http.clone();
        let url_display = url.to_string();
        let url_for_err = url_display.clone();

        let (status, retry_after, body) = AbortOnDrop(runtime.handle().spawn(async move {
            let response = client
                .get(url)
                .header(AUTHORIZATION, auth_header)
                .header(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US"))
                .send()
                .await
                .map_err(|error| {
                    eprintln!("[pixiview][api] GET {url_for_err} transport error: {error}");
                    ApiError::from_reqwest(&error)
                })?;
            let status = response.status().as_u16();
            let retry_after = parse_retry_after(response.headers());
            let body = response
                .bytes()
                .await
                .map_err(|error| ApiError::from_reqwest(&error))?;
            Ok::<_, ApiError>((status, retry_after, body))
        }))
        .await
        .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

        if !(200..300).contains(&status) {
            let body_text = String::from_utf8_lossy(&body);
            eprintln!(
                "[pixiview][api] GET {url_display} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body_text)
            );
            return Err(classify_http_error(status, retry_after, &body_text));
        }

        serde_json::from_slice(&body).map_err(|error| {
            let body_text = String::from_utf8_lossy(&body);
            eprintln!(
                "[pixiview][api] GET {url_display} -> JSON decode error: {error} body={}",
                body_snippet(&body_text)
            );
            ApiError::Decode
        })
    }

    pub(super) async fn post_app_api_form(
        &self,
        access_token: &AccessToken,
        url: &str,
        params: Vec<(&'static str, String)>,
    ) -> Result<(), ApiError> {
        let auth_header = HeaderValue::from_str(&format!("Bearer {}", access_token.as_str()))
            .map_err(|_| ApiError::ProtocolViolation("invalid bearer token header"))?;
        let runtime = shared_tokio_runtime()?;
        let client = self.http.clone();
        let url_owned = url.to_owned();
        let url_for_err = url_owned.clone();

        let (status, retry_after, body) = AbortOnDrop(runtime.handle().spawn(async move {
            let response = client
                .post(&url_owned)
                .header(AUTHORIZATION, auth_header)
                .header(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US"))
                .form(&params)
                .send()
                .await
                .map_err(|error| {
                    eprintln!("[pixiview][api] POST {url_for_err} transport error: {error}");
                    ApiError::from_reqwest(&error)
                })?;
            let status = response.status().as_u16();
            let retry_after = parse_retry_after(response.headers());
            let body = response
                .text()
                .await
                .map_err(|error| ApiError::from_reqwest(&error))?;
            Ok::<_, ApiError>((status, retry_after, body))
        }))
        .await
        .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

        if !(200..300).contains(&status) {
            eprintln!(
                "[pixiview][api] POST {url} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body)
            );
            return Err(classify_http_error(status, retry_after, &body));
        }

        Ok(())
    }

    pub(super) async fn get_web_ajax_text(
        &self,
        php_session_id: Option<&PhpSessionId>,
        url: Url,
        referer: &str,
    ) -> Result<String, ApiError> {
        let cookie_header = match php_session_id {
            Some(session_id) => Some(
                HeaderValue::from_str(&format!("PHPSESSID={}", session_id.as_str()))
                    .map_err(|_| ApiError::ProtocolViolation("invalid PHPSESSID header"))?,
            ),
            None => None,
        };
        let referer_header = HeaderValue::from_str(referer)
            .map_err(|_| ApiError::ProtocolViolation("invalid referer header"))?;

        let runtime = shared_tokio_runtime()?;
        let client = self.web_http.clone();
        let url_display = url.to_string();
        let url_for_err = url_display.clone();

        let (status, retry_after, body) = AbortOnDrop(runtime.handle().spawn(async move {
            let mut req = client.get(url).header(REFERER, referer_header);
            if let Some(cookie) = cookie_header {
                req = req.header(COOKIE, cookie);
            }
            let response = req.send().await.map_err(|error| {
                eprintln!("[pixiview][web-ajax] GET {url_for_err} transport error: {error}");
                ApiError::from_reqwest(&error)
            })?;
            let status = response.status().as_u16();
            let retry_after = parse_retry_after(response.headers());
            let body = response
                .text()
                .await
                .map_err(|error| ApiError::from_reqwest(&error))?;
            Ok::<_, ApiError>((status, retry_after, body))
        }))
        .await
        .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

        if !(200..300).contains(&status) {
            eprintln!(
                "[pixiview][web-ajax] GET {url_display} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body)
            );
            return Err(classify_http_error(status, retry_after, &body));
        }

        Ok(body)
    }

    pub(super) async fn get_web_html_text(
        &self,
        php_session_id: &PhpSessionId,
        mut url: Url,
        referer: &str,
    ) -> Result<String, ApiError> {
        let cookie_header =
            HeaderValue::from_str(&format!("PHPSESSID={}", php_session_id.as_str()))
                .map_err(|_| ApiError::ProtocolViolation("invalid PHPSESSID header"))?;
        let referer_header = HeaderValue::from_str(referer)
            .map_err(|_| ApiError::ProtocolViolation("invalid referer header"))?;

        let runtime = shared_tokio_runtime()?;
        let client = self.web_http.clone();

        for _ in 0..4 {
            let url_display = url.to_string();
            let req_url = url.clone();
            let client_step = client.clone();
            let cookie_step = cookie_header.clone();
            let referer_step = referer_header.clone();

            let (status, location, retry_after, body) =
                AbortOnDrop(runtime.handle().spawn(async move {
                    let response = client_step
                        .get(req_url)
                        .header(
                            ACCEPT,
                            HeaderValue::from_static("text/html,application/xhtml+xml"),
                        )
                        .header(COOKIE, cookie_step)
                        .header(REFERER, referer_step)
                        .send()
                        .await
                        .map_err(|error| {
                            eprintln!(
                                "[pixiview][web-html] GET {url_display} transport error: {error}"
                            );
                            ApiError::from_reqwest(&error)
                        })?;
                    let status = response.status().as_u16();
                    let location = response
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    let retry_after = parse_retry_after(response.headers());
                    let body = response
                        .text()
                        .await
                        .map_err(|error| ApiError::from_reqwest(&error))?;
                    Ok::<_, ApiError>((status, location, retry_after, body))
                }))
                .await
                .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(loc) = location
                && let Ok(next) = url.join(&loc)
                && next.scheme() == "https"
                && next
                    .host_str()
                    .is_some_and(|h| h.eq_ignore_ascii_case("www.pixiv.net"))
            {
                url = next;
                continue;
            }

            if !(200..300).contains(&status) {
                eprintln!(
                    "[pixiview][web-html] GET {url} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                    body_snippet(&body)
                );
                return Err(classify_http_error(status, retry_after, &body));
            }
            return Ok(body);
        }

        Err(ApiError::ProtocolViolation(
            "too many redirects fetching Pixiv web page",
        ))
    }

    pub(super) async fn post_web_ajax_json(
        &self,
        php_session_id: &PhpSessionId,
        csrf_token: &str,
        url: &str,
        referer: &str,
        json_body: String,
    ) -> Result<String, ApiError> {
        let cookie_header =
            HeaderValue::from_str(&format!("PHPSESSID={}", php_session_id.as_str()))
                .map_err(|_| ApiError::ProtocolViolation("invalid PHPSESSID header"))?;
        let referer_header = HeaderValue::from_str(referer)
            .map_err(|_| ApiError::ProtocolViolation("invalid referer header"))?;
        let csrf_header = HeaderValue::from_str(csrf_token)
            .map_err(|_| ApiError::ProtocolViolation("invalid csrf token header"))?;

        let runtime = shared_tokio_runtime()?;
        let client = self.web_http.clone();
        let url_owned = url.to_owned();
        let url_for_err = url_owned.clone();

        let (status, retry_after, body) = AbortOnDrop(runtime.handle().spawn(async move {
            let response = client
                .post(&url_owned)
                .header(COOKIE, cookie_header)
                .header(ORIGIN, HeaderValue::from_static("https://www.pixiv.net"))
                .header(REFERER, referer_header)
                .header("x-csrf-token", csrf_header)
                .header(
                    "x-requested-with",
                    HeaderValue::from_static("XMLHttpRequest"),
                )
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .body(json_body)
                .send()
                .await
                .map_err(|error| {
                    eprintln!("[pixiview][web-ajax] POST {url_for_err} transport error: {error}");
                    ApiError::from_reqwest(&error)
                })?;
            let status = response.status().as_u16();
            let retry_after = parse_retry_after(response.headers());
            let body = response
                .text()
                .await
                .map_err(|error| ApiError::from_reqwest(&error))?;
            Ok::<_, ApiError>((status, retry_after, body))
        }))
        .await
        .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

        if !(200..300).contains(&status) {
            eprintln!(
                "[pixiview][web-ajax] POST {url} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body)
            );
            return Err(classify_http_error(status, retry_after, &body));
        }

        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiError, classify_http_error, validate_bookmarks_next_url};

    #[test]
    fn validates_bookmarks_next_url_origin_and_path() {
        assert!(
            validate_bookmarks_next_url(
                "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1&restrict=public&max_bookmark_id=42"
            )
            .is_ok()
        );
        assert!(
            validate_bookmarks_next_url(
                "http://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=42"
            )
            .is_err()
        );
        assert!(
            validate_bookmarks_next_url(
                "https://evil.example/v1/user/bookmarks/illust?max_bookmark_id=42"
            )
            .is_err()
        );
        assert!(
            validate_bookmarks_next_url("https://app-api.pixiv.net/v1/user/detail?user_id=1")
                .is_err()
        );
        assert!(
            validate_bookmarks_next_url(
                "https://app-api.pixiv.net:8443/v1/user/bookmarks/illust?user_id=1"
            )
            .is_err()
        );
    }

    #[test]
    fn classifies_pixiv_400_oauth_and_rate_limit_responses() {
        let oauth_400 = r#"{"error":{"user_message":"","message":"Error occurred at the OAuth process. Please check your Access Token to fix this. Error Message: invalid_grant"}}"#;
        assert_eq!(
            classify_http_error(400, None, oauth_400),
            ApiError::Unauthorized
        );

        let rate_limit_400 = r#"{"error":{"user_message":"","message":"Rate Limit"}}"#;
        assert_eq!(
            classify_http_error(400, None, rate_limit_400),
            ApiError::RateLimited { retry_after: None }
        );
        assert_eq!(
            classify_http_error(403, None, rate_limit_400),
            ApiError::RateLimited { retry_after: None }
        );

        let generic_400 = r#"{"error":{"user_message":"","message":"invalid parameter"}}"#;
        assert_eq!(
            classify_http_error(400, None, generic_400),
            ApiError::HttpStatus {
                code: 400,
                detail: Some("invalid parameter".to_owned()),
            }
        );
    }
}
