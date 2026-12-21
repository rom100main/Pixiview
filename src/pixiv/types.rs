//! Domain types, redacted OAuth tokens, and structured API errors for Pixiv.
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

macro_rules! redacted_token {
    ($name:ident) => {
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(Arc<str>);

        impl $name {
            #[allow(dead_code)]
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

/// Authenticated Pixiv user summary returned by OAuth token responses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixivAccount {
    pub id: i64,
    pub name: String,
    pub account: String,
    pub avatar_url: Option<String>,
}

/// Active OAuth session holding short-lived access token and long-lived refresh token.
#[derive(Clone, Debug)]
pub struct AuthSession {
    #[allow(dead_code)]
    pub access_token: AccessToken,
    pub refresh_token: RefreshToken,
    #[allow(dead_code)]
    pub expires_at: Instant,
    pub user: PixivAccount,
}

impl AuthSession {
    /// Returns `true` when the access token is expired or within 60 seconds of expiry.
    #[allow(dead_code)]
    #[must_use]
    pub fn needs_refresh(&self) -> bool {
        self.expires_at
            .checked_duration_since(Instant::now())
            .is_none_or(|remaining| remaining < Duration::from_secs(60))
    }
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
    HttpStatus(u16),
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
                f.write_str("Pixiv rate-limited the request. Retrying shortly.")
            }
            Self::HttpStatus(code) => write!(f, "Pixiv returned HTTP {code}."),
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
    use super::{AccessToken, RefreshToken};

    #[test]
    fn tokens_redact_debug_output() {
        let access = AccessToken::from("super-secret-access");
        let refresh = RefreshToken::from("super-secret-refresh");
        assert_eq!(format!("{access:?}"), "AccessToken([REDACTED])");
        assert_eq!(format!("{refresh:?}"), "RefreshToken([REDACTED])");
        assert!(!format!("{access:?}").contains("super-secret"));
        assert!(!format!("{refresh:?}").contains("super-secret"));
    }
}
