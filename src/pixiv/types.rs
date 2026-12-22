//! Domain types, redacted OAuth tokens, Pixiv bookmark payloads, and structured API errors.
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

macro_rules! redacted_token {
    ($name:ident) => {
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(Arc<str>);

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}([REDACTED])", stringify!($name))
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(Arc::from(value))
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(Arc::from(value))
            }
        }
    };
}

redacted_token!(AccessToken);
redacted_token!(RefreshToken);
redacted_token!(PhpSessionId);

/// Authenticated Pixiv user summary returned by OAuth token responses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixivAccount {
    pub id: i64,
    pub name: String,
    pub account: String,
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub is_premium: bool,
}

/// Active OAuth + optional web session holding short-lived access token, long-lived refresh token,
/// and `PHPSESSID` web cookie used for bulk `bookmarkTags` sync.
#[derive(Clone, Debug)]
pub struct AuthSession {
    pub access_token: AccessToken,
    pub refresh_token: RefreshToken,
    pub php_session_id: Option<PhpSessionId>,
    pub expires_at: Instant,
    pub user: PixivAccount,
}

impl AuthSession {
    /// Returns `true` when the access token is expired or within 60 seconds of expiry.
    #[must_use]
    pub fn needs_refresh(&self) -> bool {
        self.expires_at
            .checked_duration_since(Instant::now())
            .is_none_or(|remaining| remaining < Duration::from_secs(60))
    }
}

/// Pixiv bookmark visibility stream requested from `/v1/user/bookmarks/illust`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookmarkRestrict {
    Public,
    Private,
}

impl BookmarkRestrict {
    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }

    #[must_use]
    pub const fn is_private(self) -> bool {
        matches!(self, Self::Private)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixivImageUrls {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub square_medium: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub medium: String,
    #[serde(default)]
    pub large: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PixivTag {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default)]
    pub translated_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PixivUserProfileImages {
    #[serde(default)]
    pub medium: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PixivUser {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    pub id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub account: String,
    #[serde(default)]
    pub profile_image_urls: PixivUserProfileImages,
    #[serde(default)]
    pub is_followed: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixivMetaSinglePage {
    #[serde(default)]
    pub original_image_url: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub struct PixivIllust {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    pub id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub title: String,
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_null_default"
    )]
    pub illust_type: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub caption: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub create_date: String,
    #[serde(default)]
    pub page_count: i64,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub sanity_level: i64,
    #[serde(default)]
    pub total_view: i64,
    #[serde(default)]
    pub total_bookmarks: i64,
    #[serde(default)]
    pub is_bookmarked: bool,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub x_restrict: i64,
    #[serde(default)]
    pub illust_ai_type: i64,
    #[serde(default)]
    pub image_urls: PixivImageUrls,
    #[serde(default)]
    pub meta_single_page: PixivMetaSinglePage,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub meta_pages: Vec<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub tools: Vec<String>,
    pub user: PixivUser,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub tags: Vec<PixivTag>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BookmarkPage {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub illusts: Vec<PixivIllust>,
    #[serde(default)]
    pub next_url: Option<String>,
}

/// Artist preview row returned by `/v1/user/following`, `/v1/search/user`, and `/v1/user/related`.
#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize)]
pub struct UserPreview {
    pub user: PixivUser,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub illusts: Vec<PixivIllust>,
    #[serde(default)]
    pub is_muted: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserPreviewsPage {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub user_previews: Vec<UserPreview>,
    #[serde(default)]
    pub next_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebBookmarkTagEntry {
    pub illust_id: i64,
    pub tags: Vec<String>,
}

/// Single page from `www.pixiv.net/ajax/user/{id}/illusts/bookmarks` (`limit=100`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebBookmarkTagsPage {
    pub works_count: usize,
    pub total: usize,
    pub entries: Vec<WebBookmarkTagEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportErrorKind {
    Offline,
    Timeout,
    RedirectBlocked,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited { retry_after: Option<Duration> },
    HttpStatus { code: u16, detail: Option<String> },
    Network(TransportErrorKind),
    ProtocolViolation(&'static str),
    Decode,
}

impl ApiError {
    #[must_use]
    pub const fn requires_reauth(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }

    #[must_use]
    pub const fn is_bad_request(&self) -> bool {
        matches!(self, Self::HttpStatus { code: 400, .. })
    }

    #[must_use]
    pub fn from_reqwest(error: &reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            TransportErrorKind::Timeout
        } else if error.is_connect() {
            TransportErrorKind::Offline
        } else if error.is_redirect() {
            TransportErrorKind::RedirectBlocked
        } else {
            TransportErrorKind::Other
        };
        Self::Network(kind)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => {
                f.write_str("Your Pixiv session expired. Sign in again to continue.")
            }
            Self::Forbidden => f.write_str("Pixiv denied access to this resource (403)."),
            Self::NotFound => f.write_str("Pixiv couldn’t find this resource (404)."),
            Self::RateLimited { .. } => {
                f.write_str("Pixiv rate-limited the request. Try again in a moment.")
            }
            Self::HttpStatus {
                code,
                detail: Some(detail),
            } => write!(f, "Pixiv returned HTTP {code}: {detail}"),
            Self::HttpStatus { code, detail: None } => write!(f, "Pixiv returned HTTP {code}."),
            Self::Network(TransportErrorKind::Timeout) => {
                f.write_str("Pixiv timed out. Check your connection and try again.")
            }
            Self::Network(_) => {
                f.write_str("Couldn’t reach Pixiv. Check your internet connection.")
            }
            Self::ProtocolViolation(reason) => {
                write!(f, "Unexpected Pixiv response: {reason}")
            }
            Self::Decode => f.write_str("Couldn’t read the Pixiv response."),
        }
    }
}

pub fn deserialize_i64_or_string<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawId {
        Int(i64),
        Str(String),
    }

    match RawId::deserialize(deserializer)? {
        RawId::Int(value) => Ok(value),
        RawId::Str(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom("invalid numeric id")),
    }
}

pub fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{AccessToken, BookmarkPage, PhpSessionId, RefreshToken};

    #[test]
    fn tokens_redact_debug_output() {
        let access = AccessToken::from("super-secret-access");
        let refresh = RefreshToken::from("super-secret-refresh");
        let phpsessid = PhpSessionId::from("super-secret-cookie");
        assert_eq!(format!("{access:?}"), "AccessToken([REDACTED])");
        assert_eq!(format!("{refresh:?}"), "RefreshToken([REDACTED])");
        assert_eq!(format!("{phpsessid:?}"), "PhpSessionId([REDACTED])");
        assert!(!format!("{access:?}").contains("super-secret"));
        assert!(!format!("{refresh:?}").contains("super-secret"));
        assert!(!format!("{phpsessid:?}").contains("super-secret"));
    }

    #[test]
    fn deserializes_pixiv_bookmark_page_payload() {
        let raw = r#"{
            "illusts": [
                {
                    "id": 123456,
                    "title": "Evening Sky",
                    "type": "illust",
                    "caption": "Clouds",
                    "create_date": "2025-04-01T12:00:00+09:00",
                    "page_count": 2,
                    "width": 1600,
                    "height": 1200,
                    "sanity_level": 2,
                    "total_view": 1000,
                    "total_bookmarks": 250,
                    "visible": true,
                    "x_restrict": 0,
                    "illust_ai_type": 1,
                    "image_urls": {
                        "square_medium": "https://i.pximg.net/c/360x360_70/123456_square1200.jpg",
                        "medium": "https://i.pximg.net/c/540x540_70/123456_master1200.jpg",
                        "large": "https://i.pximg.net/img-master/123456_master1200.jpg"
                    },
                    "meta_pages": [],
                    "tools": ["CLIP STUDIO PAINT"],
                    "user": {
                        "id": 77,
                        "name": "Sora",
                        "account": "sora_draw",
                        "profile_image_urls": { "medium": "https://i.pximg.net/user/77.jpg" },
                        "is_followed": true
                    },
                    "tags": [
                        { "name": "空", "translated_name": "sky" },
                        { "name": "オリジナル", "translated_name": null }
                    ]
                }
            ],
            "next_url": "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1&restrict=public&max_bookmark_id=999888"
        }"#;
        let page: Result<BookmarkPage, _> = serde_json::from_str(raw);
        assert!(page.is_ok());
        let Ok(page) = page else {
            return;
        };
        assert_eq!(page.illusts.len(), 1);
        assert_eq!(page.illusts.first().map(|i| i.id), Some(123_456));
        assert_eq!(page.illusts.first().map(|i| i.tags.len()), Some(2));
        assert!(page.next_url.is_some());
    }
}
