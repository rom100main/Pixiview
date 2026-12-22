//! Async Pixiv OAuth, App API, and Web Ajax client backed by `reqwest`.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, REFERER,
    USER_AGENT,
};
use url::Url;

use super::parse::{
    body_snippet, classify_http_error, parse_auth_session, parse_retry_after,
    parse_web_bookmark_tags_page, validate_app_api_next_url, validate_bookmarks_next_url,
};
use super::runtime::{AbortOnDrop, shared_tokio_runtime};
use super::types::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, RefreshToken,
    TransportErrorKind, UserPreviewsPage, WebBookmarkTagsPage,
};

const OAUTH_TOKEN_URL: &str = "https://oauth.secure.pixiv.net/auth/token";
const BOOKMARKS_URL: &str = "https://app-api.pixiv.net/v1/user/bookmarks/illust";
const USER_FOLLOWING_URL: &str = "https://app-api.pixiv.net/v1/user/following";
const PIXIV_REDIRECT_URI: &str = "https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback";
// Official Pixiv Android mobile client credentials used by standard PKCE clients (pixiv.ts / gppt).
const PIXIV_CLIENT_ID: &str = "MOBrBDS8blbauoSck0ZfDbtuzpyT";
const PIXIV_CLIENT_SECRET: &str = "lsACyCD94FhDUtGTXi3QzcFE2uU1hqtDaKeqrdwj";
const PIXIV_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const PIXIV_WEB_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Async Pixiv HTTP client for OAuth, App API, and Web Ajax operations.
#[derive(Clone)]
pub struct PixivClient {
    http: reqwest::Client,
    web_http: reqwest::Client,
    csrf_token: Arc<Mutex<Option<String>>>,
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
        })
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

    /// Fetches a single page of bookmarked illustrations for `user_id` and `restrict`,
    /// or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn bookmarks_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_bookmarks_next_url(raw)?
        } else {
            Url::parse_with_params(
                BOOKMARKS_URL,
                [
                    ("user_id", user_id.to_string()),
                    ("restrict", restrict.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build bookmarks URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a single page of users followed by `user_id` (`public` or `private`),
    /// or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn user_following_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> Result<UserPreviewsPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                USER_FOLLOWING_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("user_id", user_id.to_string()),
                    ("restrict", restrict.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build following URL"))?
        };
        self.get_app_api_json(access_token, url).await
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

    /// Fetches up to `limit` (100) bookmarked illustrations and their inline user-added `bookmarkTags`
    /// from Pixiv's Web Ajax endpoint using the `PHPSESSID` web cookie.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport failure, expired cookie (`Unauthorized`), rate limit,
    /// HTTP status error, or JSON decode failure.
    pub async fn web_bookmark_tags_page(
        &self,
        php_session_id: &PhpSessionId,
        user_id: i64,
        restrict: BookmarkRestrict,
        offset: usize,
        limit: usize,
    ) -> Result<WebBookmarkTagsPage, ApiError> {
        let rest = match restrict {
            BookmarkRestrict::Public => "show",
            BookmarkRestrict::Private => "hide",
        };
        let base = format!("https://www.pixiv.net/ajax/user/{user_id}/illusts/bookmarks");
        let url = Url::parse_with_params(
            &base,
            [
                ("tag", String::new()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
                ("rest", rest.to_owned()),
                ("lang", "en".to_owned()),
            ],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build web bookmarks URL"))?;

        let referer = format!("https://www.pixiv.net/users/{user_id}/bookmarks/artworks");
        let body = self
            .get_web_ajax_text(Some(php_session_id), url, &referer)
            .await?;
        parse_web_bookmark_tags_page(&body)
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
                .header(REFERER, referer_header)
                .header("x-csrf-token", csrf_header)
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
