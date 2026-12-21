//! Embedded Pixiv `OAuth2` PKCE sign-in and private local session persistence.
mod login;
mod pkce;
mod token_store;

use std::fmt;

pub use login::LoginView;
pub use token_store::{StoredSession, clear_session, load_session, save_session};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    PkceInit(String),
    WebViewInit(String),
    TokenStore(String),
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PkceInit(detail) => write!(f, "Couldn’t prepare Pixiv sign-in: {detail}"),
            Self::WebViewInit(detail) => write!(f, "Couldn’t open Pixiv sign-in: {detail}"),
            Self::TokenStore(detail) => write!(f, "Couldn’t access saved Pixiv session: {detail}"),
        }
    }
}
