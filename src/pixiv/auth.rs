//! Pixiv `OAuth2` PKCE token exchange, refresh, and token response parser.
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;

use super::client::{PixivClient, body_snippet, classify_http_error, parse_retry_after};
use super::runtime::{AbortOnDrop, shared_tokio_runtime};
use super::types::{
    AccessToken, ApiError, AuthSession, PixivAccount, RefreshToken, TransportErrorKind,
    deserialize_i64_or_string, deserialize_null_default,
};

/// Singleflight coordinator that coalesces concurrent OAuth refreshes for the same expired token.
#[derive(Default)]
pub(super) struct OAuthRefreshCoordinator {
    generation: AtomicU64,
    latest: AsyncMutex<Option<(u64, AuthSession)>>,
}

impl OAuthRefreshCoordinator {
    pub(super) async fn refresh_once<F, Fut>(
        &self,
        stale_access_token: &AccessToken,
        do_refresh: F,
    ) -> Result<AuthSession, ApiError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<AuthSession, ApiError>>,
    {
        let generation = self.generation.load(Ordering::Acquire);
        let mut guard = self.latest.lock().await;
        if let Some((cached_gen, cached)) = guard.as_ref()
            && *cached_gen == generation
            && cached.access_token.as_str() != stale_access_token.as_str()
            && !cached.needs_refresh()
        {
            return Ok(cached.clone());
        }
        let fresh = do_refresh().await?;
        if self.generation.load(Ordering::Acquire) == generation {
            *guard = Some((generation, fresh.clone()));
        }
        drop(guard);
        Ok(fresh)
    }

    pub(super) fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.latest.try_lock() {
            *guard = None;
        }
    }
}

const OAUTH_TOKEN_URL: &str = "https://oauth.secure.pixiv.net/auth/token";
const PIXIV_REDIRECT_URI: &str = "https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback";
// Official Pixiv Android mobile client credentials used by standard PKCE clients (pixiv.ts / gppt).
const PIXIV_CLIENT_ID: &str = "MOBrBDS8blbauoSck0ZfDbtuzpyT";
const PIXIV_CLIENT_SECRET: &str = "lsACyCD94FhDUtGTXi3QzcFE2uU1hqtDaKeqrdwj";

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
    #[serde(default)]
    is_premium: bool,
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

pub fn parse_auth_session(body: &str) -> Result<AuthSession, ApiError> {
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
        php_session_id: None,
        expires_at,
        user: PixivAccount {
            id: parsed.user.id,
            name: parsed.user.name,
            account: parsed.user.account,
            avatar_url,
            is_premium: parsed.user.is_premium,
        },
    })
}

impl PixivClient {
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

    /// Coalesces concurrent OAuth refreshes so parallel callers sharing an expired
    /// `stale_access_token` issue only a single `/auth/token` network request.
    ///
    /// # Errors
    /// Returns [`ApiError`] if the underlying refresh request fails.
    pub async fn refresh_session_singleflight(
        &self,
        stale_access_token: &AccessToken,
        refresh_token: &RefreshToken,
    ) -> Result<AuthSession, ApiError> {
        self.refresh_coordinator
            .refresh_once(stale_access_token, || self.refresh_session(refresh_token))
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{OAuthRefreshCoordinator, parse_auth_session};
    use crate::pixiv::{AccessToken, ApiError, AuthSession, PixivAccount, RefreshToken};

    #[tokio::test]
    async fn singleflight_coalesces_concurrent_oauth_refreshes() {
        let coordinator = Arc::new(OAuthRefreshCoordinator::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let stale = AccessToken::from("expired_tok");

        let make_task = |coord: Arc<OAuthRefreshCoordinator>,
                         calls: Arc<AtomicUsize>,
                         stale: AccessToken| async move {
            coord
                .refresh_once(&stale, || async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok::<_, ApiError>(AuthSession {
                        access_token: AccessToken::from("fresh_tok"),
                        refresh_token: RefreshToken::from("fresh_ref"),
                        expires_at: Instant::now() + Duration::from_secs(3600),
                        php_session_id: None,
                        user: PixivAccount {
                            id: 1,
                            name: "A".to_owned(),
                            account: "a".to_owned(),
                            avatar_url: None,
                            is_premium: false,
                        },
                    })
                })
                .await
        };

        let (a, b, c) = tokio::join!(
            make_task(coordinator.clone(), calls.clone(), stale.clone()),
            make_task(coordinator.clone(), calls.clone(), stale.clone()),
            make_task(coordinator, calls.clone(), stale),
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            a.ok().map(|s| s.access_token.as_str().to_owned()),
            Some("fresh_tok".to_owned())
        );
        assert_eq!(
            b.ok().map(|s| s.access_token.as_str().to_owned()),
            Some("fresh_tok".to_owned())
        );
        assert_eq!(
            c.ok().map(|s| s.access_token.as_str().to_owned()),
            Some("fresh_tok".to_owned())
        );
    }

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
}
