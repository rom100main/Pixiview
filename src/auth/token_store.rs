//! App-private local Pixiv session persistence (`0o600` on Unix).
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::LoginError;
use crate::pixiv::{PhpSessionId, PixivAccount, RefreshToken};

/// Persisted session metadata stored on disk between launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSession {
    pub refresh_token: RefreshToken,
    pub php_session_id: Option<PhpSessionId>,
    pub user: PixivAccount,
}

#[derive(Serialize, Deserialize)]
struct StoredSessionDisk {
    refresh_token: String,
    #[serde(default)]
    php_session_id: Option<String>,
    user: PixivAccount,
}

fn session_path() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("Pixiview")
            .join("session.json"),
    )
}

#[cfg(unix)]
fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)
}

fn load_from(path: &Path) -> Result<Option<StoredSession>, LoginError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(LoginError::TokenStore(err.to_string())),
    };
    let parsed: StoredSessionDisk =
        serde_json::from_str(&raw).map_err(|err| LoginError::TokenStore(err.to_string()))?;
    let trimmed = parsed.refresh_token.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let php_session_id = parsed
        .php_session_id
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PhpSessionId::from);
    Ok(Some(StoredSession {
        refresh_token: RefreshToken::from(trimmed.to_owned()),
        php_session_id,
        user: parsed.user,
    }))
}

fn save_to(path: &Path, session: &StoredSession) -> Result<(), LoginError> {
    let payload = StoredSessionDisk {
        refresh_token: session.refresh_token.as_str().to_owned(),
        php_session_id: session
            .php_session_id
            .as_ref()
            .map(|cookie| cookie.as_str().to_owned()),
        user: session.user.clone(),
    };
    let bytes =
        serde_json::to_vec(&payload).map_err(|err| LoginError::TokenStore(err.to_string()))?;
    write_private_file(path, &bytes).map_err(|err| LoginError::TokenStore(err.to_string()))
}

fn clear_at(path: &Path) -> Result<(), LoginError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(LoginError::TokenStore(err.to_string())),
    }
}

/// Loads the persisted Pixiv refresh token and cached user metadata, if present.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if reading or parsing fails.
pub fn load_session() -> Result<Option<StoredSession>, LoginError> {
    let Some(path) = session_path() else {
        return Ok(None);
    };
    load_from(&path)
}

/// Persists the Pixiv refresh token and account metadata with private permissions.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if serialization or writing fails.
pub fn save_session(session: &StoredSession) -> Result<(), LoginError> {
    let Some(path) = session_path() else {
        return Ok(());
    };
    save_to(&path, session)
}

/// Deterministically removes any persisted Pixiv session file.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if deleting the file fails.
pub fn clear_session() -> Result<(), LoginError> {
    let Some(path) = session_path() else {
        return Ok(());
    };
    clear_at(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_round_trips_and_sets_private_permissions() {
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(dir) = dir else {
            return;
        };
        let path = dir.path().join("private").join("session.json");
        assert_eq!(load_from(&path), Ok(None));

        let session = StoredSession {
            refresh_token: RefreshToken::from("pixiv-refresh-secret"),
            php_session_id: Some(PhpSessionId::from("12345_secret_phpsessid")),
            user: PixivAccount {
                id: 42_000,
                name: "Pixiv User".to_owned(),
                account: "pixiv_user".to_owned(),
                avatar_url: Some("https://i.pximg.net/user-profile/img/avatar.png".to_owned()),
                is_premium: false,
            },
        };
        assert_eq!(save_to(&path, &session), Ok(()));
        assert_eq!(load_from(&path), Ok(Some(session)));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file_mode = std::fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o777)
                .ok();
            assert_eq!(file_mode, Some(0o600));
            let dir_mode = path
                .parent()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.permissions().mode() & 0o777);
            assert_eq!(dir_mode, Some(0o700));
        }

        assert_eq!(clear_at(&path), Ok(()));
        assert_eq!(load_from(&path), Ok(None));
        assert_eq!(clear_at(&path), Ok(()));
    }
}
