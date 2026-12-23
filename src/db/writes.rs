//! Internal transactional write helpers for bookmark, artist, and tag upserts.
use std::collections::HashSet;

use turso::{Connection, Value, params_from_iter};

use super::BookmarkStore;
use super::models::{DbError, UpsertBookmark, UpsertFollowedArtist, UpsertTag};

fn build_search_text(title: &str, caption: &str, user_name: &str, user_account: &str) -> String {
    let mut text = String::with_capacity(
        title
            .len()
            .saturating_add(caption.len())
            .saturating_add(user_name.len())
            .saturating_add(user_account.len())
            .saturating_add(4),
    );
    text.push_str(&title.to_lowercase());
    text.push('\n');
    text.push_str(&caption.to_lowercase());
    text.push('\n');
    text.push_str(&user_name.to_lowercase());
    text.push('\n');
    text.push_str(&user_account.to_lowercase());
    text
}

pub async fn upsert_bookmarks_inner(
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

        let search_text = build_search_text(
            &item.title,
            &item.caption,
            &item.user.name,
            &item.user.account,
        );

        conn.execute(
            "INSERT INTO illusts ( \
                id, user_id, title, illust_type, caption, create_date, \
                page_count, width, height, sanity_level, total_view, total_bookmarks, \
                visible, x_restrict, illust_ai_type, bookmark_private, bookmark_order, \
                square_medium_url, medium_url, large_url, \
                image_urls_json, meta_pages_json, tools_json, search_text \
             ) VALUES ( \
                ?1, ?2, ?3, ?4, ?5, ?6, \
                ?7, ?8, ?9, ?10, ?11, ?12, \
                ?13, ?14, ?15, ?16, ?17, \
                ?18, ?19, ?20, \
                ?21, ?22, ?23, ?24 \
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
                tools_json = excluded.tools_json, \
                search_text = excluded.search_text",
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
                Value::from(search_text),
            ]),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        upsert_illust_tags(conn, item.id, &item.tags).await?;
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
             WHERE it.illust_id = ?1 AND it.from_bookmark = 1",
            [illust_id],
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

pub async fn upsert_user_bookmark_tags_batch_inner(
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
            "UPDATE illust_tags SET from_bookmark = 0 WHERE illust_id = ?1 AND from_bookmark = 1",
            [*illust_id],
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        for tag_name in &normalized {
            let Some(tag_id) = ensure_tag_id(conn, tag_name, None).await? else {
                continue;
            };
            conn.execute(
                "INSERT INTO illust_tags (illust_id, tag_id, from_illust, from_bookmark) \
                 VALUES (?1, ?2, 0, 1) \
                 ON CONFLICT(illust_id, tag_id) DO UPDATE SET from_bookmark = 1",
                (*illust_id, tag_id),
            )
            .await
            .map_err(|error| DbError::Query(error.to_string()))?;
        }

        conn.execute(
            "DELETE FROM illust_tags \
             WHERE illust_id = ?1 AND from_illust = 0 AND from_bookmark = 0",
            [*illust_id],
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

        changed = changed.saturating_add(1);
    }

    Ok(changed)
}

async fn ensure_tag_id(
    conn: &Connection,
    name: &str,
    translated_name: Option<&str>,
) -> Result<Option<i64>, DbError> {
    let name_lower = name.to_lowercase();
    let translated_lower = translated_name.map(str::to_lowercase);
    conn.execute(
        "INSERT INTO tags (name, translated_name, name_lower, translated_name_lower) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(name) DO UPDATE SET \
            translated_name = COALESCE(excluded.translated_name, tags.translated_name), \
            translated_name_lower = COALESCE(excluded.translated_name_lower, tags.translated_name_lower)",
        (
            name,
            translated_name,
            name_lower.as_str(),
            translated_lower.as_deref(),
        ),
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

async fn upsert_illust_tags(
    conn: &Connection,
    illust_id: i64,
    tags: &[UpsertTag],
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE illust_tags SET from_illust = 0 WHERE illust_id = ?1 AND from_illust = 1",
        [illust_id],
    )
    .await
    .map_err(|error| DbError::Query(error.to_string()))?;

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
            "INSERT INTO illust_tags (illust_id, tag_id, from_illust, from_bookmark) \
             VALUES (?1, ?2, 1, 0) \
             ON CONFLICT(illust_id, tag_id) DO UPDATE SET from_illust = 1",
            (illust_id, tag_id),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    }

    conn.execute(
        "DELETE FROM illust_tags \
         WHERE illust_id = ?1 AND from_illust = 0 AND from_bookmark = 0",
        [illust_id],
    )
    .await
    .map_err(|error| DbError::Query(error.to_string()))?;

    Ok(())
}

pub async fn replace_followed_artists_inner(
    conn: &Connection,
    artists: &[UpsertFollowedArtist],
) -> Result<(), DbError> {
    conn.execute("DELETE FROM followed_artists", ())
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

    for artist in artists {
        let restrict = if artist.private { "private" } else { "public" };
        conn.execute(
            "INSERT INTO followed_artists \
             (user_id, name, account, profile_image_url, restrict, follow_order) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(user_id) DO UPDATE SET \
                name = excluded.name, \
                account = excluded.account, \
                profile_image_url = COALESCE(excluded.profile_image_url, followed_artists.profile_image_url), \
                restrict = excluded.restrict, \
                follow_order = MAX(followed_artists.follow_order, excluded.follow_order)",
            (
                artist.user_id,
                artist.name.as_str(),
                artist.account.as_str(),
                artist.profile_image_url.as_deref(),
                restrict,
                artist.follow_order,
            ),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    }
    Ok(())
}

impl BookmarkStore {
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

    /// Updates user-added bookmark tags (`from_bookmark = 1`) for a batch of illustrations,
    /// returning how many illustrations changed while preserving illustration-owned tags.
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

        let result = replace_followed_artists_inner(&conn, artists).await;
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
}
