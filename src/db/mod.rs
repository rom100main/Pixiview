//! Local embedded Turso `SQLite` bookmark store, lifecycle, and public re-exports.
mod filter;
mod index;
mod models;
mod queries;
mod schema;
#[cfg(test)]
#[allow(clippy::significant_drop_tightening)]
mod tests;
mod writes;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use turso::{Builder, Connection, Database};

pub use filter::{FilterState, SortOrder, TagFilterState};
pub use index::{
    BookmarkIndex, IndexedArtistEntry, IndexedArtistMeta, IndexedTagEntry, IndexedTagMeta,
    IndexedWorkspaceResult,
};
use models::DbError;
pub use models::{
    FollowedArtistRow, IllustCard, TagRow, UpsertBookmark, UpsertFollowedArtist, UpsertTag,
    UpsertUser,
};
use schema::{SCHEMA_STATEMENTS, SCHEMA_VERIFY_QUERIES};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const OPEN_BUSY_RETRY_DELAY: Duration = Duration::from_millis(200);
const OPEN_BUSY_MAX_ATTEMPTS: u8 = 3;

fn is_transient_lock_error(error: &DbError) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("busy") || message.contains("locked")
}

fn default_db_path() -> Result<PathBuf, DbError> {
    let base = dirs::data_local_dir()
        .ok_or_else(|| DbError::Init("could not locate local app data directory".to_owned()))?;
    Ok(base.join("Pixiview").join("pixiview.db"))
}

pub(crate) fn remove_db_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    let base = path.as_os_str();
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = base.to_os_string();
        sidecar.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(sidecar));
    }
}

/// Cloneable handle to the local embedded Turso `SQLite` database.
#[derive(Clone)]
pub struct BookmarkStore {
    db: Arc<Database>,
}

impl BookmarkStore {
    /// Opens (or creates) the default local database file in the user's app data directory.
    ///
    /// # Errors
    /// Returns [`DbError::Init`] if the directory or database cannot be initialized.
    pub async fn open_default() -> Result<Self, DbError> {
        let path = default_db_path()?;
        Self::open(&path).await
    }

    /// Opens (or creates) a local embedded Turso database at `path`.
    ///
    /// If the existing file is unreadable, corrupted, or incompatible with the current schema,
    /// it is removed and rebuilt cleanly from scratch.
    ///
    /// # Errors
    /// Returns [`DbError::Init`] if creating parent folders or initializing a fresh database fails.
    pub async fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| DbError::Init(error.to_string()))?;
        }
        let mut last_error = None;
        for attempt in 0..OPEN_BUSY_MAX_ATTEMPTS {
            match Self::open_once(path).await {
                Ok(store) => return Ok(store),
                Err(error)
                    if is_transient_lock_error(&error)
                        && attempt.saturating_add(1) < OPEN_BUSY_MAX_ATTEMPTS =>
                {
                    eprintln!(
                        "[pixiview][db] database busy opening {} (attempt {}/{OPEN_BUSY_MAX_ATTEMPTS}): {error}",
                        path.display(),
                        attempt.saturating_add(1)
                    );
                    tokio::time::sleep(OPEN_BUSY_RETRY_DELAY).await;
                    last_error = Some(error);
                }
                Err(error) => {
                    last_error = Some(error);
                    break;
                }
            }
        }
        if let Some(error) = last_error {
            if is_transient_lock_error(&error) {
                eprintln!(
                    "[pixiview][db] refusing to wipe locked database {}: {error}",
                    path.display()
                );
                return Err(error);
            }
            eprintln!(
                "[pixiview][db] rebuilding unreadable/incompatible database {}: {error}",
                path.display()
            );
        }
        remove_db_files(path);
        Self::open_once(path).await
    }

    async fn open_once(path: &Path) -> Result<Self, DbError> {
        let path_str = path.to_string_lossy().into_owned();
        let db = Builder::new_local(&path_str)
            .build()
            .await
            .map_err(|error| DbError::Init(error.to_string()))?;
        let store = Self { db: Arc::new(db) };
        if store.verify_schema().await.is_ok() {
            return Ok(store);
        }
        store.init_schema().await?;
        store.verify_schema().await?;
        Ok(store)
    }

    /// Opens an ephemeral in-memory Turso database for isolated testing.
    ///
    /// # Errors
    /// Returns [`DbError::Init`] if initialization fails.
    pub async fn open_in_memory() -> Result<Self, DbError> {
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .map_err(|error| DbError::Init(error.to_string()))?;
        let store = Self { db: Arc::new(db) };
        store.init_schema().await?;
        store.verify_schema().await?;
        Ok(store)
    }

    pub(super) fn connect(&self) -> Result<Connection, DbError> {
        let conn = self
            .db
            .connect()
            .map_err(|error| DbError::Init(error.to_string()))?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|error| DbError::Init(error.to_string()))?;
        Ok(conn)
    }

    async fn init_schema(&self) -> Result<(), DbError> {
        let conn = self.connect()?;
        for statement in SCHEMA_STATEMENTS {
            conn.execute(statement, ())
                .await
                .map_err(|error| DbError::Init(error.to_string()))?;
        }
        Ok(())
    }

    async fn verify_schema(&self) -> Result<(), DbError> {
        let conn = self.connect()?;
        for statement in SCHEMA_VERIFY_QUERIES {
            let mut rows = conn
                .query(statement, ())
                .await
                .map_err(|error| DbError::Init(error.to_string()))?;
            let _ = rows
                .next()
                .await
                .map_err(|error| DbError::Init(error.to_string()))?;
        }
        Ok(())
    }
}
