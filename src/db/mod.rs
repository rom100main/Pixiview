//! Local embedded Turso `SQLite` bookmark store, schema initialization, and upserts.
mod index;
mod index_load;
mod queries;
#[cfg(test)]
#[allow(clippy::significant_drop_tightening)]
mod tests;
mod types;
mod writes;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use turso::{Builder, Connection, Database};

pub use index::{BookmarkIndex, IndexedTagEntry, IndexedTagMeta, IndexedWorkspaceResult};
use types::{DbError, WorkspaceQueryResult};
pub use types::{
    FilterState, FollowedArtistRow, IllustCard, SortOrder, TagFilterState, TagRow, UpsertBookmark,
    UpsertFollowedArtist, UpsertTag, UpsertUser,
};

const SCHEMA_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS users (
        id                INTEGER PRIMARY KEY NOT NULL,
        name              TEXT NOT NULL,
        account           TEXT NOT NULL,
        profile_image_url TEXT,
        is_followed       INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE INDEX IF NOT EXISTS idx_users_name ON users (name)",
    "CREATE INDEX IF NOT EXISTS idx_users_account ON users (account)",
    "CREATE TABLE IF NOT EXISTS illusts (
        id                  INTEGER PRIMARY KEY NOT NULL,
        user_id             INTEGER NOT NULL REFERENCES users(id),
        title               TEXT NOT NULL,
        illust_type         TEXT NOT NULL,
        caption             TEXT NOT NULL,
        create_date         TEXT NOT NULL,
        page_count          INTEGER NOT NULL,
        width               INTEGER NOT NULL,
        height              INTEGER NOT NULL,
        sanity_level        INTEGER NOT NULL,
        total_view          INTEGER NOT NULL,
        total_bookmarks     INTEGER NOT NULL,
        visible             INTEGER NOT NULL,
        x_restrict          INTEGER NOT NULL,
        illust_ai_type      INTEGER NOT NULL,
        bookmark_private    INTEGER NOT NULL,
        bookmark_order      INTEGER NOT NULL,
        square_medium_url   TEXT NOT NULL,
        medium_url          TEXT NOT NULL,
        large_url           TEXT,
        image_urls_json     TEXT NOT NULL,
        meta_pages_json     TEXT NOT NULL,
        tools_json          TEXT NOT NULL,
        search_text         TEXT NOT NULL DEFAULT ''
    )",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_order ON illusts (bookmark_private, x_restrict, illust_ai_type, bookmark_order DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_popular ON illusts (bookmark_private, x_restrict, illust_ai_type, total_bookmarks DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_date ON illusts (bookmark_private, x_restrict, illust_ai_type, create_date DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_user_id ON illusts (user_id)",
    "CREATE TABLE IF NOT EXISTS tags (
        id                    INTEGER PRIMARY KEY AUTOINCREMENT,
        name                  TEXT NOT NULL UNIQUE,
        translated_name       TEXT,
        name_lower            TEXT NOT NULL DEFAULT '',
        translated_name_lower TEXT
    )",
    "CREATE INDEX IF NOT EXISTS idx_tags_name_lower ON tags (name_lower)",
    "CREATE INDEX IF NOT EXISTS idx_tags_translated_name_lower ON tags (translated_name_lower)",
    "CREATE TABLE IF NOT EXISTS illust_tags (
        illust_id     INTEGER NOT NULL REFERENCES illusts(id) ON DELETE CASCADE,
        tag_id        INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        from_illust   INTEGER NOT NULL DEFAULT 0,
        from_bookmark INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (illust_id, tag_id)
    )",
    "CREATE INDEX IF NOT EXISTS idx_illust_tags_tag_id ON illust_tags (tag_id, illust_id)",
    "CREATE TABLE IF NOT EXISTS sync_state (
        key   TEXT PRIMARY KEY NOT NULL,
        value TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS followed_artists (
        user_id           INTEGER PRIMARY KEY NOT NULL,
        name              TEXT NOT NULL,
        account           TEXT NOT NULL,
        profile_image_url TEXT,
        restrict          TEXT NOT NULL DEFAULT 'public',
        follow_order      INTEGER NOT NULL DEFAULT 0
    )",
];

const SCHEMA_VERIFY_QUERIES: &[&str] = &[
    "SELECT id, name, account, profile_image_url, is_followed FROM users LIMIT 0",
    "SELECT id, user_id, title, illust_type, caption, create_date, page_count, width, height, \
            sanity_level, total_view, total_bookmarks, visible, x_restrict, illust_ai_type, \
            bookmark_private, bookmark_order, square_medium_url, medium_url, large_url, \
            image_urls_json, meta_pages_json, tools_json, search_text \
     FROM illusts LIMIT 0",
    "SELECT id, name, translated_name, name_lower, translated_name_lower FROM tags LIMIT 0",
    "SELECT illust_id, tag_id, from_illust, from_bookmark FROM illust_tags LIMIT 0",
    "SELECT key, value FROM sync_state LIMIT 0",
    "SELECT user_id, name, account, profile_image_url, restrict, follow_order \
     FROM followed_artists LIMIT 0",
];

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

fn remove_db_files(path: &Path) {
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

    fn connect(&self) -> Result<Connection, DbError> {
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

    /// Transactionally upserts a batch of bookmarked illustrations, their artists, and tags.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if any SQL statement fails (transaction is rolled back).
    pub async fn upsert_bookmarks(&self, items: &[UpsertBookmark]) -> Result<(), DbError> {
        if items.is_empty() {
            return Ok(());
        }
        let conn = self.connect()?;
        conn.execute("BEGIN IMMEDIATE", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;

        let result = writes::upsert_bookmarks_inner(&conn, items).await;
        match result {
            Ok(()) => {
                conn.execute("COMMIT", ())
                    .await
                    .map_err(|error| DbError::Query(error.to_string()))?;
                Ok(())
            }
            Err(error) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(error)
            }
        }
    }

    /// Loads a compact in-memory [`BookmarkIndex`] snapshot for sub-millisecond filtering and search.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if reading from the local database fails.
    pub async fn load_index(&self) -> Result<BookmarkIndex, DbError> {
        let conn = self.connect()?;
        BookmarkIndex::load(&conn).await
    }

    /// Queries the bookmark grid and dynamic tag counts for `filter`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if query execution fails.
    pub async fn query_workspace(
        &self,
        filter: &FilterState,
    ) -> Result<WorkspaceQueryResult, DbError> {
        let conn = self.connect()?;
        queries::execute_workspace_query(&conn, filter).await
    }

    /// Returns all currently stored illustration IDs for the specified bookmark visibility.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if query execution fails.
    pub async fn existing_illust_ids(
        &self,
        bookmark_private: bool,
    ) -> Result<HashSet<i64>, DbError> {
        let conn = self.connect()?;
        let flag = i64::from(bookmark_private);
        let mut rows = conn
            .query("SELECT id FROM illusts WHERE bookmark_private = ?1", [flag])
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        let mut ids = HashSet::new();
        while let Some(row) = rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
        {
            let id: i64 = row
                .get(0)
                .map_err(|error| DbError::Query(error.to_string()))?;
            ids.insert(id);
        }
        Ok(ids)
    }

    /// Reads a metadata value from `sync_state`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if query execution fails.
    pub async fn get_sync_state(&self, key: &str) -> Result<Option<String>, DbError> {
        let conn = self.connect()?;
        let mut rows = conn
            .query("SELECT value FROM sync_state WHERE key = ?1", [key])
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        let Some(row) = rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
        else {
            return Ok(None);
        };
        let value: String = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(Some(value))
    }

    /// Persists a metadata key/value pair into `sync_state`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn set_sync_state(&self, key: &str, value: &str) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO sync_state (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Removes a metadata key from `sync_state`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn delete_sync_state(&self, key: &str) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute("DELETE FROM sync_state WHERE key = ?1", [key])
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Clears all cached bookmarks, artists, tags, and sync markers (used on account switch).
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if clearing fails.
    pub async fn clear_all_bookmarks(&self) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute("BEGIN IMMEDIATE", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        let statements = [
            "DELETE FROM illust_tags",
            "DELETE FROM illusts",
            "DELETE FROM tags",
            "DELETE FROM users",
            "DELETE FROM followed_artists",
            "DELETE FROM sync_state",
        ];
        for sql in statements {
            if let Err(error) = conn.execute(sql, ()).await {
                let _ = conn.execute("ROLLBACK", ()).await;
                return Err(DbError::Query(error.to_string()));
            }
        }
        conn.execute("COMMIT", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Updates user-added bookmark tags (`source = 'bookmark'`)
    /// for a batch of illustrations returned by Pixiv's Web Ajax endpoint,
    /// returning how many illustrations changed.
    ///
    /// Preserves illustration-owned tags (`source = 'illust'`)
    /// and skips illustrations not yet present in `illusts`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if the transaction fails.
    pub async fn upsert_user_bookmark_tags_batch(
        &self,
        entries: &[(i64, Vec<String>)],
    ) -> Result<usize, DbError> {
        if entries.is_empty() {
            return Ok(0);
        }
        let conn = self.connect()?;
        conn.execute("BEGIN IMMEDIATE", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;

        let result = writes::upsert_user_bookmark_tags_batch_inner(&conn, entries).await;
        match result {
            Ok(changed) => {
                conn.execute("COMMIT", ())
                    .await
                    .map_err(|error| DbError::Query(error.to_string()))?;
                Ok(changed)
            }
            Err(error) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(error)
            }
        }
    }

    /// Replaces the cached list of followed artists transactionally.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if the transaction fails.
    pub async fn replace_followed_artists(
        &self,
        artists: &[UpsertFollowedArtist],
    ) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute("BEGIN IMMEDIATE", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;

        let result = writes::replace_followed_artists_inner(&conn, artists).await;
        match result {
            Ok(()) => {
                conn.execute("COMMIT", ())
                    .await
                    .map_err(|error| DbError::Query(error.to_string()))?;
                Ok(())
            }
            Err(error) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(error)
            }
        }
    }

    /// Inserts or updates a single followed artist row in local cache.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn upsert_followed_artist(
        &self,
        artist: &UpsertFollowedArtist,
    ) -> Result<(), DbError> {
        let conn = self.connect()?;
        let restrict = if artist.private { "private" } else { "public" };
        conn.execute(
            "INSERT INTO followed_artists (user_id, name, account, profile_image_url, restrict, follow_order) \
             VALUES (?1, ?2, ?3, ?4, ?5, COALESCE((SELECT MAX(follow_order) FROM followed_artists), 0) + 1) \
             ON CONFLICT(user_id) DO UPDATE SET \
                name = excluded.name, \
                account = excluded.account, \
                profile_image_url = COALESCE(excluded.profile_image_url, followed_artists.profile_image_url), \
                restrict = excluded.restrict",
            (
                artist.user_id,
                artist.name.as_str(),
                artist.account.as_str(),
                artist.profile_image_url.as_deref(),
                restrict,
            ),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Removes a single artist from the local `followed_artists` cache.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn delete_followed_artist(&self, user_id: i64) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute("DELETE FROM followed_artists WHERE user_id = ?1", [user_id])
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Returns followed artists ordered from most favorite to least by local bookmark count.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if query execution fails.
    pub async fn list_followed_artists_ranked(&self) -> Result<Vec<FollowedArtistRow>, DbError> {
        let conn = self.connect()?;
        let mut rows = conn
            .query(
                "SELECT fa.user_id, fa.name, fa.account, fa.profile_image_url, \
                        COUNT(i.id) AS bookmark_count \
                 FROM followed_artists fa \
                 LEFT JOIN illusts i ON i.user_id = fa.user_id \
                 GROUP BY fa.user_id, fa.name, fa.account, fa.profile_image_url, fa.follow_order \
                 ORDER BY bookmark_count DESC, fa.follow_order DESC, fa.name COLLATE NOCASE ASC",
                (),
            )
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;

        let mut list = Vec::new();
        while let Some(row) = rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
        {
            let user_id: i64 = row
                .get(0)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let name: String = row
                .get(1)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let account: String = row
                .get(2)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let profile_image_url: Option<String> = row
                .get(3)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let count_i64: i64 = row
                .get(4)
                .map_err(|error| DbError::Query(error.to_string()))?;
            list.push(FollowedArtistRow {
                user_id,
                name,
                account,
                profile_image_url,
                bookmark_count: u64::try_from(count_i64).unwrap_or(0),
            });
        }
        Ok(list)
    }

    /// Removes a single illustration and its tag links from the local bookmark store.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn delete_bookmark(&self, illust_id: i64) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute("BEGIN IMMEDIATE", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        let r1 = conn
            .execute("DELETE FROM illust_tags WHERE illust_id = ?1", [illust_id])
            .await;
        let r2 = if r1.is_ok() {
            conn.execute("DELETE FROM illusts WHERE id = ?1", [illust_id])
                .await
        } else {
            r1
        };
        match r2 {
            Ok(_) => {
                conn.execute("COMMIT", ())
                    .await
                    .map_err(|error| DbError::Query(error.to_string()))?;
                Ok(())
            }
            Err(error) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(DbError::Query(error.to_string()))
            }
        }
    }

    /// Updates `bookmark_private` for a locally stored illustration.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn set_bookmark_visibility(
        &self,
        illust_id: i64,
        private: bool,
    ) -> Result<(), DbError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE illusts SET bookmark_private = ?1 WHERE id = ?2",
            (i64::from(private), illust_id),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
        Ok(())
    }

    /// Returns the highest stored `bookmark_order` (used to place newly added bookmarks at the top).
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if execution fails.
    pub async fn max_bookmark_order(&self) -> Result<i64, DbError> {
        let conn = self.connect()?;
        let mut rows = conn
            .query("SELECT COALESCE(MAX(bookmark_order), 0) FROM illusts", ())
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        let Some(row) = rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
        else {
            return Ok(0);
        };
        row.get(0)
            .map_err(|error| DbError::Query(error.to_string()))
    }

    /// Returns all user-added bookmark tags (`from_bookmark = 1`) with optional translation,
    /// ordered from most to least used.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if query execution fails.
    pub async fn list_user_bookmark_tags_ranked(
        &self,
    ) -> Result<Vec<(String, Option<String>, u64)>, DbError> {
        let conn = self.connect()?;
        let mut rows = conn
            .query(
                "SELECT t.name, t.translated_name, COUNT(*) AS usage_count \
                 FROM illust_tags it \
                 JOIN tags t ON t.id = it.tag_id \
                 WHERE it.from_bookmark = 1 \
                 GROUP BY t.id, t.name, t.translated_name \
                 ORDER BY usage_count DESC, t.name ASC",
                (),
            )
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;

        let mut list = Vec::new();
        while let Some(row) = rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
        {
            let name: String = row
                .get(0)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let translated_name: Option<String> = row
                .get(1)
                .map_err(|error| DbError::Query(error.to_string()))?;
            let count_i64: i64 = row
                .get(2)
                .map_err(|error| DbError::Query(error.to_string()))?;
            list.push((name, translated_name, u64::try_from(count_i64).unwrap_or(0)));
        }
        Ok(list)
    }
}
