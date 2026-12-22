//! Pixiv response parsers, `next_url` origin validation, and HTTP error classification.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, RETRY_AFTER};
use serde::{Deserialize, Deserializer};
use url::{Host, Url};

use super::types::{
    AccessToken, ApiError, AuthSession, PixivAccount, RefreshToken, WebBookmarkTagEntry,
    WebBookmarkTagsPage, deserialize_i64_or_string, deserialize_null_default,
};

const API_HOST: &str = "app-api.pixiv.net";
const BOOKMARKS_PATH: &str = "/v1/user/bookmarks/illust";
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

fn deserialize_string_or_int<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Int(i64),
        Str(String),
    }

    match Raw::deserialize(deserializer)? {
        Raw::Int(value) => Ok(value.to_string()),
        Raw::Str(text) => Ok(text),
    }
}

/// Pixiv's PHP Web Ajax backend serializes an empty `bookmarkTags` map as `[]` instead of `{}`.
fn deserialize_bookmark_tags_map<'de, D>(
    deserializer: D,
) -> Result<HashMap<String, Vec<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawMap {
        Map(HashMap<String, Vec<String>>),
        EmptyList(#[allow(dead_code)] Vec<serde::de::IgnoredAny>),
    }

    match Option::<RawMap>::deserialize(deserializer)? {
        Some(RawMap::Map(map)) => Ok(map),
        Some(RawMap::EmptyList(_)) | None => Ok(HashMap::new()),
    }
}

#[derive(Debug, Deserialize)]
struct WebAjaxEnvelope {
    #[serde(default)]
    error: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    message: String,
    body: Option<WebAjaxBookmarksBody>,
}

#[derive(Debug, Default, Deserialize)]
struct WebAjaxBookmarksBody {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    works: Vec<WebAjaxWork>,
    #[serde(default)]
    total: usize,
    #[serde(
        rename = "bookmarkTags",
        default,
        deserialize_with = "deserialize_bookmark_tags_map"
    )]
    bookmark_tags: HashMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct WebAjaxWork {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    id: i64,
    #[serde(rename = "bookmarkData", default)]
    bookmark_data: Option<WebAjaxBookmarkData>,
}

#[derive(Debug, Deserialize)]
struct WebAjaxBookmarkData {
    #[serde(deserialize_with = "deserialize_string_or_int")]
    id: String,
}

pub fn parse_web_bookmark_tags_page(body: &str) -> Result<WebBookmarkTagsPage, ApiError> {
    let envelope: WebAjaxEnvelope = serde_json::from_str(body).map_err(|error| {
        eprintln!(
            "[pixiview][web-ajax] JSON decode error: {error} body={}",
            body_snippet(body)
        );
        ApiError::Decode
    })?;

    if envelope.error {
        let msg = envelope.message.trim().to_owned();
        if contains_ascii_ci(&msg, "login") || contains_ascii_ci(&msg, "auth") {
            return Err(ApiError::Unauthorized);
        }
        return Err(ApiError::HttpStatus {
            code: 400,
            detail: (!msg.is_empty()).then_some(msg),
        });
    }

    let payload = envelope.body.unwrap_or_default();
    let works_count = payload.works.len();
    let mut entries = Vec::with_capacity(works_count);
    for work in payload.works {
        let tags = work
            .bookmark_data
            .and_then(|data| payload.bookmark_tags.get(&data.id))
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|tag| tag.trim().to_owned())
            .filter(|tag| !tag.is_empty())
            .collect();
        entries.push(WebBookmarkTagEntry {
            illust_id: work.id,
            tags,
        });
    }

    Ok(WebBookmarkTagsPage {
        works_count,
        total: payload.total,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        ApiError, WebBookmarkTagEntry, classify_http_error, parse_auth_session,
        parse_web_bookmark_tags_page, validate_bookmarks_next_url,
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

    #[test]
    fn parses_web_ajax_bookmark_tags_object_and_php_empty_array() {
        let with_tags = r#"{
            "error": false,
            "message": "",
            "body": {
                "works": [
                    { "id": "101", "bookmarkData": { "id": "9001", "private": false } },
                    { "id": 102, "bookmarkData": { "id": 9002, "private": false } },
                    { "id": "103", "bookmarkData": null }
                ],
                "total": 20000,
                "bookmarkTags": {
                    "9001": ["wallpaper", "fav-2026"]
                }
            }
        }"#;
        let page = parse_web_bookmark_tags_page(with_tags);
        assert!(page.is_ok());
        let Ok(page) = page else {
            return;
        };
        assert_eq!(page.works_count, 3);
        assert_eq!(page.total, 20_000);
        assert_eq!(
            page.entries,
            vec![
                WebBookmarkTagEntry {
                    illust_id: 101,
                    tags: vec!["wallpaper".to_owned(), "fav-2026".to_owned()],
                },
                WebBookmarkTagEntry {
                    illust_id: 102,
                    tags: Vec::new(),
                },
                WebBookmarkTagEntry {
                    illust_id: 103,
                    tags: Vec::new(),
                },
            ]
        );

        // PHP empty associative array serialized as `[]`
        let empty_php_array = r#"{
            "error": false,
            "message": "",
            "body": {
                "works": [
                    { "id": "201", "bookmarkData": { "id": "9999", "private": true } }
                ],
                "total": 1,
                "bookmarkTags": []
            }
        }"#;
        let empty_page = parse_web_bookmark_tags_page(empty_php_array);
        assert!(empty_page.is_ok());
        let Ok(empty_page) = empty_page else {
            return;
        };
        assert_eq!(empty_page.works_count, 1);
        assert_eq!(
            empty_page.entries,
            vec![WebBookmarkTagEntry {
                illust_id: 201,
                tags: Vec::new(),
            }]
        );
    }
}
