//! `OAuth2` PKCE (S256) challenge generation and Pixiv callback URL parsing.
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use url::Url;

use super::LoginError;

const PIXIV_LOGIN_URL: &str = "https://app-api.pixiv.net/web/v1/login";
const PIXIV_CLIENT_PARAM: &str = "pixiv-android";
const PIXIV_CALLBACK_HOST: &str = "app-api.pixiv.net";
const PIXIV_CALLBACK_PATH: &str = "/web/v1/users/auth/pixiv/callback";

/// PKCE verifier and its matching SHA-256 base64url challenge.
#[derive(Clone, PartialEq, Eq)]
pub struct PkceChallenge {
    verifier: String,
    challenge: String,
}

impl PkceChallenge {
    /// Generates a cryptographically random PKCE verifier and S256 challenge.
    ///
    /// # Errors
    /// Returns [`LoginError::PkceInit`] if the OS RNG fails.
    pub fn generate() -> Result<Self, LoginError> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| LoginError::PkceInit(error.to_string()))?;
        Ok(Self::from_verifier(URL_SAFE_NO_PAD.encode(bytes)))
    }

    #[must_use]
    pub fn from_verifier(verifier: String) -> Self {
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest);
        Self {
            verifier,
            challenge,
        }
    }

    #[must_use]
    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    #[cfg(test)]
    #[must_use]
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// Constructs the Pixiv OAuth login URL for the embedded `WebView`.
    ///
    /// # Errors
    /// Returns [`LoginError::PkceInit`] if the URL cannot be built.
    pub fn build_login_url(&self) -> Result<Url, LoginError> {
        Url::parse_with_params(
            PIXIV_LOGIN_URL,
            [
                ("code_challenge", self.challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("client", PIXIV_CLIENT_PARAM),
            ],
        )
        .map_err(|error| LoginError::PkceInit(error.to_string()))
    }
}

/// Extracts the OAuth authorization `code` from Pixiv's login redirect URL.
///
/// Recognizes both `pixiv://account/login?code=...` and
/// `https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback?code=...`.
#[must_use]
pub fn extract_auth_code(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    let is_app_scheme = url.scheme().eq_ignore_ascii_case("pixiv")
        && url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("account"))
        && url.path() == "/login";
    let is_https_callback = url.scheme().eq_ignore_ascii_case("https")
        && url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(PIXIV_CALLBACK_HOST))
        && url.path() == PIXIV_CALLBACK_PATH;

    if !is_app_scheme && !is_https_callback {
        return None;
    }

    url.query_pairs().find_map(|(key, value)| {
        let trimmed = value.trim();
        (key == "code" && !trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::{PkceChallenge, extract_auth_code};

    #[test]
    fn rfc7636_s256_vector_matches_expected_challenge() {
        let pkce =
            PkceChallenge::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned());
        assert_eq!(
            pkce.challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn builds_valid_pixiv_login_url() {
        let pkce = PkceChallenge::generate();
        assert!(pkce.is_ok());
        let Ok(pkce) = pkce else {
            return;
        };
        assert_ne!(pkce.verifier(), "");
        assert_ne!(pkce.challenge(), "");
        assert!(!pkce.challenge().contains('='));

        let url = pkce.build_login_url();
        assert!(url.is_ok());
        let Ok(url) = url else {
            return;
        };
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("app-api.pixiv.net"));
        assert_eq!(url.path(), "/web/v1/login");
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(pairs.contains(&("code_challenge".to_owned(), pkce.challenge().to_owned())));
        assert!(pairs.contains(&("code_challenge_method".to_owned(), "S256".to_owned())));
        assert!(pairs.contains(&("client".to_owned(), "pixiv-android".to_owned())));
    }

    #[test]
    fn extracts_auth_code_only_from_pixiv_callbacks() {
        assert_eq!(
            extract_auth_code("pixiv://account/login?code=abc123&via=login"),
            Some("abc123".to_owned())
        );
        assert_eq!(
            extract_auth_code(
                "https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback?code=xyz789"
            ),
            Some("xyz789".to_owned())
        );

        assert_eq!(extract_auth_code("pixiv://account/login?code="), None);
        assert_eq!(extract_auth_code("pixiv://account/other?code=abc"), None);
        assert_eq!(
            extract_auth_code("https://evil.example/web/v1/users/auth/pixiv/callback?code=abc"),
            None
        );
        assert_eq!(
            extract_auth_code("http://app-api.pixiv.net/web/v1/users/auth/pixiv/callback?code=abc"),
            None
        );
        assert_eq!(
            extract_auth_code("https://accounts.pixiv.net/login?code=abc"),
            None
        );
    }
}
