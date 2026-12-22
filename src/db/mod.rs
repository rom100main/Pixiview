//! Local embedded Turso `SQLite` bookmark store, schema initialization, and upserts.
mod queries;
mod types;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use turso::{Builder, Connection, Database, Value, params_from_iter};

use types::{DbError, WorkspaceQueryResult};
pub use types::{
    FilterState, IllustCard, SortOrder, TagFilterState, TagRow, UpsertBookmark, UpsertTag,
    UpsertUser,
};

const TAG_SOURCE_ILLUST: &str = "illust";
const TAG_SOURCE_BOOKMARK: &str = "bookmark";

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
        tools_json          TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_illusts_bookmark_order ON illusts (bookmark_order DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_create_date ON illusts (create_date DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_total_bookmarks ON illusts (total_bookmarks DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_bookmark_private ON illusts (bookmark_private)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_ai_type ON illusts (illust_ai_type)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_x_restrict ON illusts (x_restrict)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_user_id ON illusts (user_id)",
    "CREATE TABLE IF NOT EXISTS tags (
        id              INTEGER PRIMARY KEY AUTOINCREMENT,
        name            TEXT NOT NULL UNIQUE,
        translated_name TEXT
    )",
    "CREATE INDEX IF NOT EXISTS idx_tags_name ON tags (name)",
    "CREATE INDEX IF NOT EXISTS idx_tags_translated_name ON tags (translated_name)",
    "CREATE TABLE IF NOT EXISTS illust_tags (
        illust_id INTEGER NOT NULL REFERENCES illusts(id) ON DELETE CASCADE,
        tag_id    INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        source    TEXT NOT NULL DEFAULT 'illust',
        PRIMARY KEY (illust_id, tag_id, source)
    )",
    "CREATE INDEX IF NOT EXISTS idx_illust_tags_tag_id ON illust_tags (tag_id, illust_id)",
    "CREATE TABLE IF NOT EXISTS sync_state (
        key   TEXT PRIMARY KEY NOT NULL,
        value TEXT NOT NULL
    )",
];

const SCHEMA_VERIFY_QUERIES: &[&str] = &[
    "SELECT id, name, account, profile_image_url, is_followed FROM users LIMIT 0",
    "SELECT id, user_id, title, illust_type, caption, create_date, page_count, width, height, \
            sanity_level, total_view, total_bookmarks, visible, x_restrict, illust_ai_type, \
            bookmark_private, bookmark_order, square_medium_url, medium_url, large_url, \
            image_urls_json, meta_pages_json, tools_json \
     FROM illusts LIMIT 0",
    "SELECT id, name, translated_name FROM tags LIMIT 0",
    "SELECT illust_id, tag_id, source FROM illust_tags LIMIT 0",
    "SELECT key, value FROM sync_state LIMIT 0",
];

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
        if let Ok(store) = Self::open_once(path).await {
            return Ok(store);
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
        store.init_schema().await?;
        store.verify_schema().await?;
        Ok(store)
    }

    /// Opens an ephemeral in-memory Turso database for isolated testing.
    ///
    /// # Errors
    /// Returns [`DbError::Init`] if initialization fails.
    #[cfg(test)]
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
        self.db
            .connect()
            .map_err(|error| DbError::Init(error.to_string()))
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

        let result = upsert_bookmarks_inner(&conn, items).await;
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

        let result = upsert_user_bookmark_tags_batch_inner(&conn, entries).await;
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
}

async fn upsert_bookmarks_inner(
    conn: &Connection,
    items: &[UpsertBookmark],
) -> Result<(), DbError> {
    for item in items {
        conn.execute(
            "INSERT INTO users (id, name, account, profile_image_url, is_followed) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(id) DO UPDATE SET \
                name = excluded.name, \
                account = excluded.account, \
                profile_image_url = COALESCE(excluded.profile_image_url, users.profile_image_url), \
                is_followed = excluded.is_followed",
            (
                item.user.id,
                item.user.name.as_str(),
                item.user.account.as_str(),
                item.user.profile_image_url.as_deref(),
                i64::from(item.user.is_followed),
            ),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        conn.execute(
            "INSERT INTO illusts ( \
                id, user_id, title, illust_type, caption, create_date, \
                page_count, width, height, sanity_level, total_view, total_bookmarks, \
                visible, x_restrict, illust_ai_type, bookmark_private, bookmark_order, \
                square_medium_url, medium_url, large_url, \
                image_urls_json, meta_pages_json, tools_json \
             ) VALUES ( \
                ?1, ?2, ?3, ?4, ?5, ?6, \
                ?7, ?8, ?9, ?10, ?11, ?12, \
                ?13, ?14, ?15, ?16, ?17, \
                ?18, ?19, ?20, \
                ?21, ?22, ?23 \
             ) \
             ON CONFLICT(id) DO UPDATE SET \
                user_id = excluded.user_id, \
                title = excluded.title, \
                illust_type = excluded.illust_type, \
                caption = excluded.caption, \
                create_date = excluded.create_date, \
                page_count = excluded.page_count, \
                width = excluded.width, \
                height = excluded.height, \
                sanity_level = excluded.sanity_level, \
                total_view = excluded.total_view, \
                total_bookmarks = excluded.total_bookmarks, \
                visible = excluded.visible, \
                x_restrict = excluded.x_restrict, \
                illust_ai_type = excluded.illust_ai_type, \
                bookmark_private = excluded.bookmark_private, \
                bookmark_order = excluded.bookmark_order, \
                square_medium_url = excluded.square_medium_url, \
                medium_url = excluded.medium_url, \
                large_url = excluded.large_url, \
                image_urls_json = excluded.image_urls_json, \
                meta_pages_json = excluded.meta_pages_json, \
                tools_json = excluded.tools_json",
            params_from_iter(vec![
                Value::from(item.id),
                Value::from(item.user.id),
                Value::from(item.title.clone()),
                Value::from(item.illust_type.clone()),
                Value::from(item.caption.clone()),
                Value::from(item.create_date.clone()),
                Value::from(item.page_count),
                Value::from(item.width),
                Value::from(item.height),
                Value::from(item.sanity_level),
                Value::from(item.total_view),
                Value::from(item.total_bookmarks),
                Value::from(i64::from(item.visible)),
                Value::from(item.x_restrict),
                Value::from(item.illust_ai_type),
                Value::from(i64::from(item.bookmark_private)),
                Value::from(item.bookmark_order),
                Value::from(item.square_medium_url.clone()),
                Value::from(item.medium_url.clone()),
                item.large_url
                    .as_ref()
                    .map_or(Value::Null, |value| Value::from(value.clone())),
                Value::from(item.image_urls_json.clone()),
                Value::from(item.meta_pages_json.clone()),
                Value::from(item.tools_json.clone()),
            ]),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        conn.execute(
            "DELETE FROM illust_tags WHERE illust_id = ?1 AND source = ?2",
            (item.id, TAG_SOURCE_ILLUST),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        upsert_item_tags(conn, item.id, &item.tags, TAG_SOURCE_ILLUST).await?;
    }
    Ok(())
}

async fn existing_user_bookmark_tags(
    conn: &Connection,
    illust_id: i64,
) -> Result<HashSet<String>, DbError> {
    let mut rows = conn
        .query(
            "SELECT t.name FROM illust_tags it \
             JOIN tags t ON t.id = it.tag_id \
             WHERE it.illust_id = ?1 AND it.source = ?2",
            (illust_id, TAG_SOURCE_BOOKMARK),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    let mut existing = HashSet::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let name: String = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        existing.insert(name);
    }
    Ok(existing)
}

async fn upsert_user_bookmark_tags_batch_inner(
    conn: &Connection,
    entries: &[(i64, Vec<String>)],
) -> Result<usize, DbError> {
    let mut changed: usize = 0;

    for (illust_id, raw_tags) in entries {
        let normalized: HashSet<String> = raw_tags
            .iter()
            .map(|tag| tag.trim())
            .filter(|tag| !tag.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let current = existing_user_bookmark_tags(conn, *illust_id).await?;
        if current == normalized {
            continue;
        }

        // Only link user bookmark tags for illustrations stored in `illusts`.
        let mut exists_rows = conn
            .query("SELECT 1 FROM illusts WHERE id = ?1", [*illust_id])
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        if exists_rows
            .next()
            .await
            .map_err(|error| DbError::Query(error.to_string()))?
            .is_none()
        {
            continue;
        }

        conn.execute(
            "DELETE FROM illust_tags WHERE illust_id = ?1 AND source = ?2",
            (*illust_id, TAG_SOURCE_BOOKMARK),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        for tag_name in &normalized {
            let Some(tag_id) = ensure_tag_id(conn, tag_name, None).await? else {
                continue;
            };
            conn.execute(
                "INSERT OR IGNORE INTO illust_tags (illust_id, tag_id, source) \
                 VALUES (?1, ?2, ?3)",
                (*illust_id, tag_id, TAG_SOURCE_BOOKMARK),
            )
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        }
        changed = changed.saturating_add(1);
    }

    Ok(changed)
}

async fn ensure_tag_id(
    conn: &Connection,
    name: &str,
    translated_name: Option<&str>,
) -> Result<Option<i64>, DbError> {
    conn.execute(
        "INSERT INTO tags (name, translated_name) VALUES (?1, ?2) \
         ON CONFLICT(name) DO UPDATE SET \
            translated_name = COALESCE(excluded.translated_name, tags.translated_name)",
        (name, translated_name),
    )
    .await
    .map_err(|error| DbError::Query(error.to_string()))?;

    let mut rows = conn
        .query("SELECT id FROM tags WHERE name = ?1", [name])
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    else {
        return Ok(None);
    };
    let tag_id: i64 = row
        .get(0)
        .map_err(|error| DbError::Query(error.to_string()))?;
    Ok(Some(tag_id))
}

async fn upsert_item_tags(
    conn: &Connection,
    illust_id: i64,
    tags: &[UpsertTag],
    source: &str,
) -> Result<(), DbError> {
    for tag in tags {
        if tag.name.trim().is_empty() {
            continue;
        }
        let Some(tag_id) =
            ensure_tag_id(conn, tag.name.as_str(), tag.translated_name.as_deref()).await?
        else {
            continue;
        };
        conn.execute(
            "INSERT OR IGNORE INTO illust_tags (illust_id, tag_id, source) VALUES (?1, ?2, ?3)",
            (illust_id, tag_id, source),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::significant_drop_tightening)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn make_bookmark(
        id: i64,
        artist_id: i64,
        artist_name: &str,
        title: &str,
        caption: &str,
        create_date: &str,
        total_bookmarks: i64,
        bookmark_order: i64,
        bookmark_private: bool,
        illust_ai_type: i64,
        x_restrict: i64,
        tags: &[(&str, Option<&str>)],
    ) -> UpsertBookmark {
        UpsertBookmark {
            id,
            user: UpsertUser {
                id: artist_id,
                name: artist_name.to_owned(),
                account: format!("acct_{artist_id}"),
                profile_image_url: None,
                is_followed: false,
            },
            title: title.to_owned(),
            illust_type: "illust".to_owned(),
            caption: caption.to_owned(),
            create_date: create_date.to_owned(),
            page_count: 1,
            width: 1200,
            height: 1200,
            sanity_level: 2,
            total_view: total_bookmarks.saturating_mul(10),
            total_bookmarks,
            visible: true,
            x_restrict,
            illust_ai_type,
            bookmark_private,
            bookmark_order,
            square_medium_url: format!("https://i.pximg.net/c/360x360_70/{id}_square1200.jpg"),
            medium_url: format!("https://i.pximg.net/c/540x540_70/{id}_master1200.jpg"),
            large_url: None,
            image_urls_json: "{}".to_owned(),
            meta_pages_json: "[]".to_owned(),
            tools_json: "[]".to_owned(),
            tags: tags
                .iter()
                .map(|(name, translated)| UpsertTag {
                    name: (*name).to_owned(),
                    translated_name: translated.map(ToOwned::to_owned),
                })
                .collect(),
        }
    }

    async fn seeded_store() -> BookmarkStore {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let fixtures = vec![
            // Public, Non-AI, Safe — oldest created, highest bookmark_order (newest liked)
            make_bookmark(
                101,
                1,
                "Hana",
                "Blue Horizon",
                "Ocean breeze at dusk",
                "2023-01-10T00:00:00+09:00",
                500,
                5000,
                false,
                1,
                0,
                &[
                    ("風景", Some("scenery")),
                    ("空", Some("sky")),
                    ("オリジナル", Some("original")),
                ],
            ),
            // Public, Non-AI, Safe — newer created, most popular, liked earlier than 101
            make_bookmark(
                102,
                2,
                "Ren",
                "Starry City",
                "Neon reflections",
                "2025-05-01T00:00:00+09:00",
                9000,
                3000,
                false,
                1,
                0,
                &[("風景", Some("scenery")), ("夜景", Some("night view"))],
            ),
            // Private, Non-AI, R-18
            make_bookmark(
                103,
                2,
                "Ren",
                "Secret Sketch",
                "Late night study",
                "2024-06-15T00:00:00+09:00",
                1200,
                4000,
                true,
                1,
                1,
                &[("R-18", None), ("オリジナル", Some("original"))],
            ),
            // Public, AI, Safe
            make_bookmark(
                104,
                3,
                "SynthBot",
                "Synthetic Garden",
                "Generated botanical art",
                "2025-08-20T00:00:00+09:00",
                2500,
                4500,
                false,
                2,
                0,
                &[
                    ("AIイラスト", Some("AI illustration")),
                    ("風景", Some("scenery")),
                ],
            ),
            // Private, Non-AI, R-18G
            make_bookmark(
                105,
                1,
                "Hana",
                "Crimson Blade",
                "Dark fantasy",
                "2024-02-02T00:00:00+09:00",
                800,
                2000,
                true,
                0,
                2,
                &[("R-18G", None), ("空", Some("sky"))],
            ),
        ];
        store
            .upsert_bookmarks(&fixtures)
            .await
            .unwrap_or_else(|_| std::process::abort());
        store
    }

    #[tokio::test]
    async fn default_filters_and_all_five_sort_orders() {
        let store = seeded_store().await;

        // Default: Public + Non-AI + Safe, sorted NewestLiked -> [101, 102]
        let default_res = store
            .query_workspace(&FilterState::default())
            .await
            .unwrap_or_else(|_| std::process::abort());
        let default_ids: Vec<i64> = default_res.illusts.iter().map(|i| i.id).collect();
        assert_eq!(default_ids, vec![101, 102]);
        assert_eq!(default_res.total_count, 2);

        // Enable all checkboxes and check all 5 sort modes
        let mut all = FilterState {
            show_public: true,
            show_private: true,
            show_non_ai: true,
            show_ai: true,
            show_safe: true,
            show_r18: true,
            show_r18g: true,
            ..FilterState::default()
        };

        let expected = [
            (SortOrder::NewestLiked, vec![101, 104, 103, 102, 105]),
            (SortOrder::OldestLiked, vec![105, 102, 103, 104, 101]),
            (SortOrder::Newer, vec![104, 102, 103, 105, 101]),
            (SortOrder::Oldest, vec![101, 105, 103, 102, 104]),
            (SortOrder::Popular, vec![102, 104, 103, 105, 101]),
        ];
        for (sort, want) in expected {
            all.sort = sort;
            let res = store
                .query_workspace(&all)
                .await
                .unwrap_or_else(|_| std::process::abort());
            let got: Vec<i64> = res.illusts.iter().map(|i| i.id).collect();
            assert_eq!(got, want, "mismatch for sort order {sort:?}");
        }
    }

    #[tokio::test]
    async fn checkbox_groups_and_empty_group_behavior() {
        let store = seeded_store().await;

        // Only AI + Public + Safe -> [104]
        let ai_only = FilterState {
            show_non_ai: false,
            show_ai: true,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&ai_only)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![104]
        );

        // Only Private + R-18G -> [105]
        let r18g_only = FilterState {
            show_public: false,
            show_private: true,
            show_safe: false,
            show_r18g: true,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&r18g_only)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![105]
        );

        // Unchecking both public and private yields 0 results
        let none_visible = FilterState {
            show_public: false,
            show_private: false,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&none_visible)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.illusts.len(), 0);
        assert_eq!(res.total_count, 0);
    }

    #[tokio::test]
    async fn main_search_matches_title_caption_artist_and_tags() {
        let store = seeded_store().await;
        let base = FilterState {
            show_public: true,
            show_private: true,
            show_non_ai: true,
            show_ai: true,
            show_safe: true,
            show_r18: true,
            show_r18g: true,
            ..FilterState::default()
        };

        let cases = [
            ("horizon", vec![101]),
            ("neon", vec![102]),
            ("synthbot", vec![104]),
            ("acct_1", vec![101, 105]),
            ("夜景", vec![102]),
            ("night view", vec![102]),
            ("scenery hana", vec![101]),
        ];
        for (query, want) in cases {
            let mut filter = base.clone();
            filter.search_query = query.to_owned();
            let res = store
                .query_workspace(&filter)
                .await
                .unwrap_or_else(|_| std::process::abort());
            let got: Vec<i64> = res.illusts.iter().map(|i| i.id).collect();
            assert_eq!(got, want, "search query {query:?} failed");
        }
    }

    #[tokio::test]
    async fn include_exclude_tags_and_dynamic_tag_counts() {
        let store = seeded_store().await;

        // Default filters match [101, 102]; "風景" appears on both (count 2)
        let res = store
            .query_workspace(&FilterState::default())
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.tags.first().map(|t| t.name.as_str()), Some("風景"));
        assert_eq!(res.tags.first().map(|t| t.count), Some(2));
        assert_eq!(
            res.tags.first().and_then(|t| t.translated_name.as_deref()),
            Some("scenery")
        );

        // Include "風景" AND exclude "夜景" -> only 101 remains; tag counts update dynamically
        let mut filter = FilterState::default();
        filter.toggle_include_tag("風景");
        filter.toggle_exclude_tag("夜景");
        let res = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![101]
        );
        let scenery = res.tags.iter().find(|t| t.name == "風景");
        assert_eq!(scenery.map(|t| t.count), Some(1));
        assert_eq!(scenery.map(|t| t.state), Some(TagFilterState::Included));

        // Excluded tag remains listed with count 0 so the user can toggle it off
        let night = res.tags.iter().find(|t| t.name == "夜景");
        assert_eq!(night.map(|t| t.count), Some(0));
        assert_eq!(night.map(|t| t.state), Some(TagFilterState::Excluded));

        // Tag search filters tag list by English translation
        filter.tag_search_query = "orig".to_owned();
        let res = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            vec!["オリジナル"]
        );
    }

    #[tokio::test]
    async fn reupsert_updates_metadata_and_sync_state_round_trips() {
        let store = seeded_store().await;
        let updated = make_bookmark(
            101,
            1,
            "Hana",
            "Blue Horizon (Edited)",
            "Updated caption",
            "2023-01-10T00:00:00+09:00",
            9999,
            5000,
            true,
            1,
            0,
            &[("風景", Some("scenery"))],
        );
        store
            .upsert_bookmarks(&[updated])
            .await
            .unwrap_or_else(|_| std::process::abort());

        let public_ids = store
            .existing_illust_ids(false)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert!(!public_ids.contains(&101));
        let private_ids = store
            .existing_illust_ids(true)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert!(private_ids.contains(&101));

        store
            .set_sync_state("full_sync_completed", "1")
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            store
                .get_sync_state("full_sync_completed")
                .await
                .unwrap_or_else(|_| std::process::abort()),
            Some("1".to_owned())
        );

        store
            .clear_all_bookmarks()
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            store
                .existing_illust_ids(true)
                .await
                .unwrap_or_else(|_| std::process::abort())
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn user_bookmark_tags_merge_without_double_counting_and_survive_reupsert() {
        let store = seeded_store().await;
        // Add custom user tag "wallpaper" to 101 & 102, and overlapping illust tag "風景" to 101
        let changed = store
            .upsert_user_bookmark_tags_batch(&[
                (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
                (102, vec!["wallpaper".to_owned()]),
            ])
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(changed, 2);

        // Re-running with identical bookmark tags reports 0 changes (enables fast incremental stop)
        let unchanged = store
            .upsert_user_bookmark_tags_batch(&[
                (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
                (102, vec!["wallpaper".to_owned()]),
            ])
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(unchanged, 0);

        // Re-upserting illust 101 should NOT erase its user-added "wallpaper" tag
        let reupserted = make_bookmark(
            101,
            1,
            "Hana",
            "Blue Horizon",
            "Ocean breeze at dusk",
            "2023-01-10T00:00:00+09:00",
            550,
            5000,
            false,
            1,
            0,
            &[("風景", Some("scenery"))],
        );
        store
            .upsert_bookmarks(&[reupserted])
            .await
            .unwrap_or_else(|_| std::process::abort());

        let mut filter = FilterState::default();
        let res = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        // "風景" count must still be 2 (not 3!) thanks to COUNT(DISTINCT it.illust_id)
        let scenery = res.tags.iter().find(|t| t.name == "風景");
        assert_eq!(scenery.map(|t| t.count), Some(2));
        // Custom user bookmark tag "wallpaper" appears with count 2
        let wallpaper = res.tags.iter().find(|t| t.name == "wallpaper");
        assert_eq!(wallpaper.map(|t| t.count), Some(2));

        // Filtering by custom user bookmark tag returns [101, 102]
        filter.toggle_include_tag("wallpaper");
        let filtered = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            filtered.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![101, 102]
        );
    }

    #[tokio::test]
    async fn open_rebuilds_corrupt_and_incompatible_local_db_automatically() {
        let dir = tempfile::tempdir().unwrap_or_else(|_| std::process::abort());
        let db_path = dir.path().join("pixiview.db");

        // 1. Corrupt non-SQLite bytes on disk -> rebuilt automatically
        std::fs::write(&db_path, b"not a valid sqlite database")
            .unwrap_or_else(|_| std::process::abort());
        let store = BookmarkStore::open(&db_path)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let res = store
            .query_workspace(&FilterState::default())
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.total_count, 0);
        drop(store);

        // 2. Incompatible schema (missing `source` column on `illust_tags`) -> rebuilt automatically
        remove_db_files(&db_path);
        let path_str = db_path.to_string_lossy().into_owned();
        let old_db = Builder::new_local(&path_str)
            .build()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let old_conn = old_db.connect().unwrap_or_else(|_| std::process::abort());
        old_conn
            .execute(
                "CREATE TABLE illust_tags (illust_id INTEGER NOT NULL, tag_id INTEGER NOT NULL)",
                (),
            )
            .await
            .unwrap_or_else(|_| std::process::abort());
        drop(old_conn);
        drop(old_db);

        let rebuilt = BookmarkStore::open(&db_path)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let changed = rebuilt
            .upsert_user_bookmark_tags_batch(&[])
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(changed, 0);
    }
}
