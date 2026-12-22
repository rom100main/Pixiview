//! Internal transactional write helpers for bookmark, artist, and tag upserts.
use std::collections::HashSet;

use turso::{Connection, Value, params_from_iter};

use super::types::{DbError, UpsertBookmark, UpsertTag};

const TAG_SOURCE_ILLUST: &str = "illust";
const TAG_SOURCE_BOOKMARK: &str = "bookmark";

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
