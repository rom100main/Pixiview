//! Async Pixiv OAuth and App API client backed by `reqwest` and a shared Tokio
//! runtime with abort-on-drop cancellation from GPUI tasks.
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT_LANGUAGE, AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT,
};
use serde::Deserialize;
use url::{Host, Url};

use super::types::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, BookmarkTagsPage,
    PixivAccount, RefreshToken, TransportErrorKind, deserialize_i64_or_string,
    deserialize_null_default,
};

const OAUTH_TOKEN_URL: &str = "https://oauth.secure.pixiv.net/auth/token";
const API_HOST: &str = "app-api.pixiv.net";
const BOOKMARKS_PATH: &str = "/v1/user/bookmarks/illust";
const BOOKMARKS_URL: &str = "https://app-api.pixiv.net/v1/user/bookmarks/illust";
const BOOKMARK_TAGS_PATH: &str = "/v1/user/bookmark-tags/illust";
const BOOKMARK_TAGS_URL: &str = "https://app-api.pixiv.net/v1/user/bookmark-tags/illust";
const PIXIV_REDIRECT_URI: &str = "https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback";
// Official Pixiv Android mobile client credentials used by standard PKCE clients (pixiv.ts / gppt).
const PIXIV_CLIENT_ID: &str = "MOBrBDS8blbauoSck0ZfDbtuzpyT";
const PIXIV_CLIENT_SECRET: &str = "lsACyCD94FhDUtGTXi3QzcFE2uU1hqtDaKeqrdwj";
const PIXIV_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn shared_tokio_runtime() -> Result<&'static tokio::runtime::Runtime, ApiError> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, ()>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("pixiview-api")
                .enable_all()
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|()| ApiError::Network(TransportErrorKind::Other))
}

/// Spawns a future onto the shared Tokio runtime and aborts it automatically on drop.
///
/// # Errors
/// Returns an error string if the runtime cannot be initialized or the task was aborted.
pub async fn run_on_tokio<T, F>(future: F) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let runtime = shared_tokio_runtime().map_err(|error| error.to_string())?;
    AbortOnDrop(runtime.handle().spawn(future))
        .await
        .map_err(|error| error.to_string())
}

/// Runs a one-shot startup future on the shared Tokio runtime.
///
/// # Errors
/// Returns an error message if runtime startup or the future fails.
pub fn run_blocking_init<T, E, F>(future: F) -> Result<T, String>
where
    F: Future<Output = Result<T, E>>,
    E: std::fmt::Display,
{
    let runtime = shared_tokio_runtime().map_err(|error| error.to_string())?;
    runtime.block_on(future).map_err(|error| error.to_string())
}

/// Sleeps on the shared Tokio runtime, aborting immediately if dropped.
pub async fn sleep_abortable(duration: Duration) {
    if !duration.is_zero()
        && let Ok(runtime) = shared_tokio_runtime()
    {
        let _ = AbortOnDrop(runtime.handle().spawn(tokio::time::sleep(duration))).await;
    }
}

fn validate_api_next_url(raw: &str, expected_path: &str) -> Result<Url, ApiError> {
    let url = Url::parse(raw).map_err(|_| ApiError::ProtocolViolation("invalid next_url"))?;
    let valid_host =
        matches!(url.host(), Some(Host::Domain(host)) if host.eq_ignore_ascii_case(API_HOST));
    if url.scheme() != "https"
        || !valid_host
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.path() != expected_path
    {
        return Err(ApiError::ProtocolViolation("unexpected next_url origin"));
    }
    Ok(url)
}

/// Validates that a `next_url` returned by Pixiv's bookmark API points strictly to
/// `https://app-api.pixiv.net/v1/user/bookmarks/illust`.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if the URL fails scheme, host, or path checks.
pub fn validate_bookmarks_next_url(raw: &str) -> Result<Url, ApiError> {
    validate_api_next_url(raw, BOOKMARKS_PATH)
}

/// Validates that a `next_url` returned by Pixiv's user bookmark tags API points strictly to
/// `https://app-api.pixiv.net/v1/user/bookmark-tags/illust`.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if the URL fails scheme, host, or path checks.
pub fn validate_bookmark_tags_next_url(raw: &str) -> Result<Url, ApiError> {
    validate_api_next_url(raw, BOOKMARK_TAGS_PATH)
}

fn body_snippet(body: &str) -> String {
    let trimmed = body.trim();
    let mut snippet: String = trimmed.chars().take(500).collect();
    if trimmed.chars().count() > 500 {
        snippet.push('…');
    }
    snippet
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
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

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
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

/// Classifies a non-2xx Pixiv HTTP response, handling Pixiv App API quirks where
/// expired OAuth tokens and rate limits are frequently returned as HTTP `400`/`403`.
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

#[derive(Debug, Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    refresh_token: String,
    #[serde(default = "default_expires_in")]
    expires_in: u64,
    user: OAuthUser,
}

const fn default_expires_in() -> u64 {
    3600
}

#[derive(Debug, Deserialize)]
struct OAuthUser {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    account: String,
    #[serde(default)]
    profile_image_urls: OAuthProfileImageUrls,
}

#[derive(Debug, Default, Deserialize)]
struct OAuthProfileImageUrls {
    #[serde(rename = "px_170x170")]
    large: Option<String>,
    #[serde(rename = "px_50x50")]
    medium: Option<String>,
    #[serde(rename = "px_16x16")]
    small: Option<String>,
}

fn parse_auth_session(body: &str) -> Result<AuthSession, ApiError> {
    let parsed: OAuthTokenResponse = serde_json::from_str(body).map_err(|_| ApiError::Decode)?;
    let access = parsed.access_token.trim();
    let refresh = parsed.refresh_token.trim();
    if access.is_empty() || refresh.is_empty() {
        return Err(ApiError::ProtocolViolation("empty OAuth token"));
    }
    let avatar_url = parsed
        .user
        .profile_image_urls
        .large
        .or(parsed.user.profile_image_urls.medium)
        .or(parsed.user.profile_image_urls.small)
        .filter(|value| !value.trim().is_empty());

    let ttl = Duration::from_secs(parsed.expires_in.max(60));
    let expires_at = Instant::now().checked_add(ttl).unwrap_or_else(Instant::now);

    Ok(AuthSession {
        access_token: AccessToken::from(access.to_owned()),
        refresh_token: RefreshToken::from(refresh.to_owned()),
        expires_at,
        user: PixivAccount {
            id: parsed.user.id,
            name: parsed.user.name,
            account: parsed.user.account,
            avatar_url,
        },
    })
}

/// Async Pixiv HTTP client for OAuth and App API operations.
#[derive(Clone)]
pub struct PixivClient {
    http: reqwest::Client,
}

impl PixivClient {
    /// Initializes the underlying `reqwest` client.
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

        Ok(Self { http })
    }

    async fn post_oauth_form(
        &self,
        params: Vec<(&'static str, String)>,
    ) -> Result<AuthSession, ApiError> {
        let runtime = shared_tokio_runtime()?;
        let client = self.http.clone();

        let (status, retry_after, body) = AbortOnDrop(runtime.handle().spawn(async move {
            let response = client
                .post(OAUTH_TOKEN_URL)
                .form(&params)
                .send()
                .await
                .map_err(|error| {
                    eprintln!("[pixiview][oauth] POST {OAUTH_TOKEN_URL} transport error: {error}");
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
                "[pixiview][oauth] POST {OAUTH_TOKEN_URL} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body)
            );
        }
        if status == 400 || status == 401 {
            return Err(ApiError::Unauthorized);
        }
        if !(200..300).contains(&status) {
            return Err(classify_http_error(status, retry_after, &body));
        }

        parse_auth_session(&body)
    }

    /// Exchanges an `OAuth2` PKCE authorization `code` and `code_verifier` for tokens.
    ///
    /// # Errors
    /// Returns [`ApiError`] if the network call, HTTP status, or JSON decoding fails.
    pub async fn exchange_authorization_code(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<AuthSession, ApiError> {
        let params = vec![
            ("client_id", PIXIV_CLIENT_ID.to_owned()),
            ("client_secret", PIXIV_CLIENT_SECRET.to_owned()),
            ("grant_type", "authorization_code".to_owned()),
            ("code", code.to_owned()),
            ("code_verifier", code_verifier.to_owned()),
            ("redirect_uri", PIXIV_REDIRECT_URI.to_owned()),
            ("include_policy", "true".to_owned()),
        ];
        self.post_oauth_form(params).await
    }

    /// Refreshes an expired or startup Pixiv session using a saved refresh token.
    ///
    /// # Errors
    /// Returns [`ApiError::Unauthorized`] if the refresh token was revoked, or another [`ApiError`].
    pub async fn refresh_session(
        &self,
        refresh_token: &RefreshToken,
    ) -> Result<AuthSession, ApiError> {
        let params = vec![
            ("client_id", PIXIV_CLIENT_ID.to_owned()),
            ("client_secret", PIXIV_CLIENT_SECRET.to_owned()),
            ("grant_type", "refresh_token".to_owned()),
            ("refresh_token", refresh_token.as_str().to_owned()),
            ("include_policy", "true".to_owned()),
        ];
        self.post_oauth_form(params).await
    }

    async fn get_authenticated_json<T: serde::de::DeserializeOwned>(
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
                .text()
                .await
                .map_err(|error| ApiError::from_reqwest(&error))?;
            Ok::<_, ApiError>((status, retry_after, body))
        }))
        .await
        .map_err(|_| ApiError::Network(TransportErrorKind::Other))??;

        if !(200..300).contains(&status) {
            eprintln!(
                "[pixiview][api] GET {url_display} -> HTTP {status} (retry_after={retry_after:?}) body={}",
                body_snippet(&body)
            );
            return Err(classify_http_error(status, retry_after, &body));
        }

        serde_json::from_str(&body).map_err(|error| {
            eprintln!(
                "[pixiview][api] GET {url_display} -> JSON decode error: {error} body={}",
                body_snippet(&body)
            );
            ApiError::Decode
        })
    }

    /// Fetches a single page of bookmarked illustrations for `user_id`, `restrict`, and optional
    /// user bookmark `tag`, or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn bookmarks_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        tag: Option<&str>,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_bookmarks_next_url(raw)?
        } else {
            let mut params = vec![
                ("user_id", user_id.to_string()),
                ("restrict", restrict.as_api_str().to_owned()),
            ];
            if let Some(tag_name) = tag {
                params.push(("tag", tag_name.to_owned()));
            }
            Url::parse_with_params(BOOKMARKS_URL, params)
                .map_err(|_| ApiError::ProtocolViolation("failed to build bookmarks URL"))?
        };

        self.get_authenticated_json(access_token, url).await
    }

    /// Fetches a single page of user-added bookmark tags for `user_id` and `restrict`,
    /// or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn bookmark_tags_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> Result<BookmarkTagsPage, ApiError> {
        let url = match next_url {
            Some(raw) => validate_bookmark_tags_next_url(raw)?,
            None => Url::parse_with_params(
                BOOKMARK_TAGS_URL,
                [
                    ("user_id", user_id.to_string()),
                    ("restrict", restrict.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build bookmark tags URL"))?,
        };

        self.get_authenticated_json(access_token, url).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ApiError, classify_http_error, parse_auth_session, validate_bookmark_tags_next_url,
        validate_bookmarks_next_url,
    };

    #[test]
    fn parses_oauth_token_response_with_string_user_id() {
        let payload = r#"{
            "access_token": "acc_123",
            "expires_in": 3600,
            "refresh_token": "ref_456",
            "user": {
                "id": "987654",
                "name": "Rin",
                "account": "rin_art",
                "profile_image_urls": {
                    "px_170x170": "https://i.pximg.net/user-profile/img/rin.jpg"
                }
            }
        }"#;
        let session = parse_auth_session(payload);
        assert!(session.is_ok());
        let Ok(session) = session else {
            return;
        };
        assert_eq!(session.access_token.as_str(), "acc_123");
        assert_eq!(session.refresh_token.as_str(), "ref_456");
        assert_eq!(session.user.id, 987_654);
        assert_eq!(session.user.name, "Rin");
        assert_eq!(session.user.account, "rin_art");
        assert_eq!(
            session.user.avatar_url.as_deref(),
            Some("https://i.pximg.net/user-profile/img/rin.jpg")
        );
        assert!(!session.needs_refresh());
    }

    #[test]
    fn rejects_empty_oauth_tokens() {
        let payload = r#"{
            "access_token": "",
            "expires_in": 3600,
            "refresh_token": "ref_456",
            "user": { "id": 1, "name": "A", "account": "a" }
        }"#;
        assert!(parse_auth_session(payload).is_err());
    }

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
        assert!(
            validate_bookmark_tags_next_url(
                "https://app-api.pixiv.net/v1/user/bookmark-tags/illust?user_id=1&restrict=public&offset=30"
            )
            .is_ok()
        );
        assert!(
            validate_bookmark_tags_next_url(
                "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1"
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
