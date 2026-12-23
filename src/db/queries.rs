//! Parameterized SQL query engine for bookmark search, checkbox filters,
//! sorting, tag include/exclude matching, and dynamic tag frequency counts.
use std::collections::{HashMap, HashSet};

use turso::{Connection, Value, params_from_iter};

use super::BookmarkStore;
use super::filter::{FilterState, TagFilterState};
use super::index::BookmarkIndex;
use super::models::{DbError, FollowedArtistRow, IllustCard, TagRow, WorkspaceQueryResult};

struct WhereBuilder {
    clauses: Vec<String>,
    params: Vec<Value>,
}

impl WhereBuilder {
    const fn new() -> Self {
        Self {
            clauses: Vec::new(),
            params: Vec::new(),
        }
    }

    fn push_clause(&mut self, clause: impl Into<String>) {
        self.clauses.push(clause.into());
    }

    fn push_param(&mut self, value: impl Into<Value>) -> usize {
        self.params.push(value.into());
        self.params.len()
    }

    fn finish(self) -> (String, Vec<Value>) {
        if self.clauses.is_empty() {
            (String::from("1 = 1"), self.params)
        } else {
            (self.clauses.join(" AND "), self.params)
        }
    }
}

fn escape_like(term: &str) -> String {
    let mut escaped = String::with_capacity(term.len().saturating_add(2));
    escaped.push('%');
    for ch in term.chars() {
        match ch {
            '%' | '_' | '\\' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    escaped.push('%');
    escaped
}

const fn is_impossible_filter(filter: &FilterState) -> bool {
    (!filter.show_public && !filter.show_private)
        || (!filter.show_non_ai && !filter.show_ai)
        || (!filter.show_safe && !filter.show_r18 && !filter.show_r18g)
}

fn append_checkbox_clauses(builder: &mut WhereBuilder, filter: &FilterState) {
    match (filter.show_public, filter.show_private) {
        (true, false) => builder.push_clause("i.bookmark_private = 0"),
        (false, true) => builder.push_clause("i.bookmark_private = 1"),
        _ => {}
    }

    match (filter.show_non_ai, filter.show_ai) {
        (true, false) => builder.push_clause("i.illust_ai_type != 2"),
        (false, true) => builder.push_clause("i.illust_ai_type = 2"),
        _ => {}
    }

    if !(filter.show_safe && filter.show_r18 && filter.show_r18g) {
        let mut allowed = Vec::new();
        if filter.show_safe {
            allowed.push("0");
        }
        if filter.show_r18 {
            allowed.push("1");
        }
        if filter.show_r18g {
            allowed.push("2");
        }
        if !allowed.is_empty() {
            builder.push_clause(format!("i.x_restrict IN ({})", allowed.join(", ")));
        }
    }
}

const fn tag_source_predicate(filter: &FilterState) -> &'static str {
    match (filter.show_artist_tags, filter.show_user_tags) {
        (true, true) => "(it.from_illust = 1 OR it.from_bookmark = 1)",
        (true, false) => "it.from_illust = 1",
        (false, true) => "it.from_bookmark = 1",
        (false, false) => "0 = 1",
    }
}

fn append_search_clauses(builder: &mut WhereBuilder, filter: &FilterState) {
    let src_pred = tag_source_predicate(filter);
    for term in filter.search_query.split_whitespace() {
        let pattern = escape_like(&term.to_lowercase());
        let p_text = builder.push_param(pattern.clone());
        let p_tag_name = builder.push_param(pattern.clone());
        let p_tag_trans = builder.push_param(pattern);

        builder.push_clause(format!(
            "(i.search_text LIKE ?{p_text} ESCAPE '\\' \
             OR EXISTS (\
                 SELECT 1 FROM illust_tags it \
                 JOIN tags t ON t.id = it.tag_id \
                 WHERE it.illust_id = i.id \
                   AND {src_pred} \
                   AND (t.name_lower LIKE ?{p_tag_name} ESCAPE '\\' \
                        OR COALESCE(t.translated_name_lower, '') LIKE ?{p_tag_trans} ESCAPE '\\')\
             ))"
        ));
    }
}

async fn resolve_tag_ids(
    conn: &Connection,
    names: &[String],
) -> Result<HashMap<String, i64>, DbError> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let mut placeholders = Vec::with_capacity(names.len());
    let mut params = Vec::with_capacity(names.len());
    for (idx, name) in names.iter().enumerate() {
        let param_idx = idx.saturating_add(1);
        placeholders.push(format!("?{param_idx}"));
        params.push(Value::from(name.clone()));
    }
    let sql = format!(
        "SELECT id, name FROM tags WHERE name IN ({})",
        placeholders.join(", ")
    );
    let mut rows = conn
        .query(&sql, params_from_iter(params))
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

    let mut map = HashMap::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let name: String = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        map.insert(name, id);
    }
    Ok(map)
}

fn append_tag_id_clauses(
    builder: &mut WhereBuilder,
    filter: &FilterState,
    include_ids: &[i64],
    exclude_ids: &[i64],
) {
    let src_pred = tag_source_predicate(filter);
    for &tag_id in include_ids {
        let idx = builder.push_param(tag_id);
        builder.push_clause(format!(
            "EXISTS (SELECT 1 FROM illust_tags it \
                     WHERE it.illust_id = i.id AND it.tag_id = ?{idx} AND {src_pred})"
        ));
    }

    if !exclude_ids.is_empty() {
        let mut placeholders = Vec::with_capacity(exclude_ids.len());
        for &tag_id in exclude_ids {
            let idx = builder.push_param(tag_id);
            placeholders.push(format!("?{idx}"));
        }
        builder.push_clause(format!(
            "NOT EXISTS (SELECT 1 FROM illust_tags it \
                         WHERE it.illust_id = i.id AND it.tag_id IN ({}) AND {src_pred})",
            placeholders.join(", ")
        ));
    }
}

fn append_artist_id_clauses(builder: &mut WhereBuilder, filter: &FilterState) {
    if !filter.include_artists.is_empty() {
        let mut placeholders = Vec::with_capacity(filter.include_artists.len());
        for &user_id in &filter.include_artists {
            let idx = builder.push_param(user_id);
            placeholders.push(format!("?{idx}"));
        }
        builder.push_clause(format!("i.user_id IN ({})", placeholders.join(", ")));
    }

    if !filter.exclude_artists.is_empty() {
        let mut placeholders = Vec::with_capacity(filter.exclude_artists.len());
        for &user_id in &filter.exclude_artists {
            let idx = builder.push_param(user_id);
            placeholders.push(format!("?{idx}"));
        }
        builder.push_clause(format!("i.user_id NOT IN ({})", placeholders.join(", ")));
    }
}

fn matches_tag_search(name: &str, translated_name: Option<&str>, query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let needle = trimmed.to_lowercase();
    name.to_lowercase().contains(&needle)
        || translated_name.is_some_and(|trans| trans.to_lowercase().contains(&needle))
}

async fn query_illusts(
    conn: &Connection,
    where_sql: &str,
    params: Vec<Value>,
    filter: &FilterState,
) -> Result<Vec<IllustCard>, DbError> {
    let order_by = filter.sort.order_by_sql();
    let sql = format!(
        "SELECT i.id, i.user_id, COALESCE(u.name, ''), u.profile_image_url, \
                i.title, i.square_medium_url, i.bookmark_private, \
                i.x_restrict, i.illust_ai_type, i.page_count \
         FROM illusts i \
         LEFT JOIN users u ON u.id = i.user_id \
         WHERE {where_sql} \
         ORDER BY {order_by}"
    );
    let mut rows = conn
        .query(&sql, params_from_iter(params))
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

    let mut illusts = Vec::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let user_id: i64 = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let artist_name: String = row
            .get(2)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let artist_avatar_url: Option<String> = row
            .get(3)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let title: String = row
            .get(4)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let square_medium_url: String = row
            .get(5)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let bookmark_private: i64 = row
            .get(6)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let x_restrict: i64 = row
            .get(7)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let illust_ai_type: i64 = row
            .get(8)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let page_count: i64 = row
            .get(9)
            .map_err(|error| DbError::Query(error.to_string()))?;
        illusts.push(IllustCard {
            id,
            user_id,
            artist_name,
            artist_avatar_url,
            title,
            square_medium_url,
            bookmark_private: bookmark_private != 0,
            x_restrict,
            illust_ai_type,
            page_count,
        });
    }
    Ok(illusts)
}

async fn fetch_active_tag_translations(
    conn: &Connection,
    names: &[String],
) -> Result<HashMap<String, Option<String>>, DbError> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let mut placeholders = Vec::with_capacity(names.len());
    let mut params = Vec::with_capacity(names.len());
    for (idx, name) in names.iter().enumerate() {
        let param_idx = idx.saturating_add(1);
        placeholders.push(format!("?{param_idx}"));
        params.push(Value::from(name.clone()));
    }
    let sql = format!(
        "SELECT name, translated_name FROM tags WHERE name IN ({})",
        placeholders.join(", ")
    );
    let mut rows = conn
        .query(&sql, params_from_iter(params))
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

    let mut translations = HashMap::new();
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
        translations.insert(name, translated_name);
    }
    Ok(translations)
}

async fn empty_workspace_result(
    conn: &Connection,
    filter: &FilterState,
) -> Result<WorkspaceQueryResult, DbError> {
    let active: Vec<String> = filter
        .include_tags
        .iter()
        .chain(filter.exclude_tags.iter())
        .cloned()
        .collect();
    let translations = fetch_active_tag_translations(conn, &active).await?;
    let tags = active
        .into_iter()
        .filter_map(|name| {
            let translated_name = translations.get(&name).cloned().flatten();
            matches_tag_search(&name, translated_name.as_deref(), &filter.tag_search_query).then(
                || {
                    let state = filter.tag_state(&name);
                    TagRow {
                        name,
                        translated_name,
                        count: 0,
                        state,
                    }
                },
            )
        })
        .collect();
    Ok(WorkspaceQueryResult {
        illusts: Vec::new(),
        tags,
        total_count: 0,
    })
}

async fn query_dynamic_tags(
    conn: &Connection,
    where_sql: &str,
    mut params: Vec<Value>,
    filter: &FilterState,
) -> Result<Vec<TagRow>, DbError> {
    let tag_query = filter.tag_search_query.trim();
    let tag_filter_sql = if tag_query.is_empty() {
        String::new()
    } else {
        let pattern = escape_like(&tag_query.to_lowercase());
        params.push(Value::from(pattern.clone()));
        let p_name = params.len();
        params.push(Value::from(pattern));
        let p_trans = params.len();
        format!(
            " AND (t.name_lower LIKE ?{p_name} ESCAPE '\\' \
                   OR COALESCE(t.translated_name_lower, '') LIKE ?{p_trans} ESCAPE '\\')"
        )
    };

    let src_pred = tag_source_predicate(filter);
    let sql = format!(
        "SELECT t.name, t.translated_name, COUNT(*) AS usage_count \
         FROM illusts i \
         JOIN illust_tags it ON it.illust_id = i.id \
         JOIN tags t ON t.id = it.tag_id \
         WHERE {where_sql} AND {src_pred}{tag_filter_sql} \
         GROUP BY t.id, t.name, t.translated_name \
         ORDER BY usage_count DESC, t.name ASC"
    );

    let mut rows = conn
        .query(&sql, params_from_iter(params))
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;

    let mut tags = Vec::new();
    let mut seen = HashSet::new();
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
        let count = u64::try_from(count_i64).unwrap_or(0);
        let state = filter.tag_state(&name);
        seen.insert(name.clone());
        tags.push(TagRow {
            name,
            translated_name,
            count,
            state,
        });
    }

    // Ensure actively included/excluded tags remain visible for easy toggling even when count is 0.
    let missing_active: Vec<String> = filter
        .include_tags
        .iter()
        .chain(filter.exclude_tags.iter())
        .filter(|name| !seen.contains(name.as_str()))
        .cloned()
        .collect();

    if !missing_active.is_empty() {
        let translations = fetch_active_tag_translations(conn, &missing_active).await?;
        for name in missing_active {
            let translated_name = translations.get(&name).cloned().flatten();
            if matches_tag_search(&name, translated_name.as_deref(), tag_query) {
                let state = filter.tag_state(&name);
                if state != TagFilterState::Neutral {
                    tags.push(TagRow {
                        name,
                        translated_name,
                        count: 0,
                        state,
                    });
                }
            }
        }
    }

    Ok(tags)
}

/// Runs the synchronized illustration and dynamic tag queries for `filter`.
///
/// # Errors
/// Returns [`DbError::Query`] if any SQL statement fails.
pub async fn execute_workspace_query(
    conn: &Connection,
    filter: &FilterState,
) -> Result<WorkspaceQueryResult, DbError> {
    if is_impossible_filter(filter)
        || (!filter.include_tags.is_empty() && !filter.show_artist_tags && !filter.show_user_tags)
    {
        return empty_workspace_result(conn, filter).await;
    }

    let all_filter_tags: Vec<String> = filter
        .include_tags
        .iter()
        .chain(filter.exclude_tags.iter())
        .cloned()
        .collect();
    let resolved = resolve_tag_ids(conn, &all_filter_tags).await?;

    let mut include_ids = Vec::with_capacity(filter.include_tags.len());
    for name in &filter.include_tags {
        let Some(&tag_id) = resolved.get(name) else {
            return empty_workspace_result(conn, filter).await;
        };
        include_ids.push(tag_id);
    }
    let exclude_ids: Vec<i64> = filter
        .exclude_tags
        .iter()
        .filter_map(|name| resolved.get(name).copied())
        .collect();

    let mut builder = WhereBuilder::new();
    append_checkbox_clauses(&mut builder, filter);
    append_search_clauses(&mut builder, filter);
    append_tag_id_clauses(&mut builder, filter, &include_ids, &exclude_ids);
    append_artist_id_clauses(&mut builder, filter);
    let (where_sql, params) = builder.finish();

    let illusts = query_illusts(conn, &where_sql, params.clone(), filter).await?;
    let tags = query_dynamic_tags(conn, &where_sql, params, filter).await?;
    let total_count = illusts.len();
    Ok(WorkspaceQueryResult {
        illusts,
        tags,
        total_count,
    })
}

impl BookmarkStore {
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
        execute_workspace_query(&conn, filter).await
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
