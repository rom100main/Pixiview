//! Local bookmark database read queries (`BookmarkIndex` load, sync metadata, and ranked lists).
use std::collections::HashSet;

use super::BookmarkStore;
use super::index::BookmarkIndex;
use super::models::{DbError, FollowedArtistRow};

impl BookmarkStore {
    /// Loads a compact in-memory [`BookmarkIndex`] snapshot for sub-millisecond filtering and search.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if reading from the local database fails.
    pub async fn load_index(&self) -> Result<BookmarkIndex, DbError> {
        let conn = self.connect()?;
        BookmarkIndex::load(&conn).await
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
