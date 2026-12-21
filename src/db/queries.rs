//! Parameterized SQL query engine for bookmark search, checkbox filters,
//! sorting, tag include/exclude matching, and dynamic tag frequency counts.
use std::collections::{HashMap, HashSet};

use turso::{Connection, Value, params_from_iter};

use super::types::{
    DbError, FilterState, IllustCard, TagFilterState, TagRow, WorkspaceQueryResult,
};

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

fn append_search_clauses(builder: &mut WhereBuilder, search_query: &str) {
    for term in search_query.split_whitespace() {
        let pattern = escape_like(&term.to_lowercase());
        let p_title = builder.push_param(pattern.clone());
        let p_caption = builder.push_param(pattern.clone());
        let p_user_name = builder.push_param(pattern.clone());
        let p_user_acct = builder.push_param(pattern.clone());
        let p_tag_name = builder.push_param(pattern.clone());
        let p_tag_trans = builder.push_param(pattern);

        builder.push_clause(format!(
            "(lower(i.title) LIKE ?{p_title} ESCAPE '\\' \
             OR lower(i.caption) LIKE ?{p_caption} ESCAPE '\\' \
             OR lower(u.name) LIKE ?{p_user_name} ESCAPE '\\' \
             OR lower(u.account) LIKE ?{p_user_acct} ESCAPE '\\' \
             OR EXISTS (\
                 SELECT 1 FROM illust_tags it \
                 JOIN tags t ON t.id = it.tag_id \
                 WHERE it.illust_id = i.id \
                   AND (lower(t.name) LIKE ?{p_tag_name} ESCAPE '\\' \
                        OR lower(COALESCE(t.translated_name, '')) LIKE ?{p_tag_trans} ESCAPE '\\')\
             ))"
        ));
    }
}

fn append_tag_clauses(builder: &mut WhereBuilder, filter: &FilterState) {
    for tag in &filter.include_tags {
        let idx = builder.push_param(tag.clone());
        builder.push_clause(format!(
            "EXISTS (\
                SELECT 1 FROM illust_tags it \
                JOIN tags t ON t.id = it.tag_id \
                WHERE it.illust_id = i.id AND t.name = ?{idx}\
            )"
        ));
    }

    if !filter.exclude_tags.is_empty() {
        let mut placeholders = Vec::with_capacity(filter.exclude_tags.len());
        for tag in &filter.exclude_tags {
            let idx = builder.push_param(tag.clone());
            placeholders.push(format!("?{idx}"));
        }
        builder.push_clause(format!(
            "NOT EXISTS (\
                SELECT 1 FROM illust_tags it \
                JOIN tags t ON t.id = it.tag_id \
                WHERE it.illust_id = i.id AND t.name IN ({})\
            )",
            placeholders.join(", ")
        ));
    }
}

fn build_filter_where(filter: &FilterState) -> (String, Vec<Value>) {
    let mut builder = WhereBuilder::new();
    append_checkbox_clauses(&mut builder, filter);
    append_search_clauses(&mut builder, &filter.search_query);
    append_tag_clauses(&mut builder, filter);
    builder.finish()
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
        "SELECT i.id, i.title, i.square_medium_url, i.bookmark_private, \
                i.x_restrict, i.illust_ai_type, i.page_count \
         FROM illusts i \
         JOIN users u ON u.id = i.user_id \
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
        let title: String = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let square_medium_url: String = row
            .get(2)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let bookmark_private: i64 = row
            .get(3)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let x_restrict: i64 = row
            .get(4)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let illust_ai_type: i64 = row
            .get(5)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let page_count: i64 = row
            .get(6)
            .map_err(|error| DbError::Query(error.to_string()))?;
        illusts.push(IllustCard {
            id,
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
            " AND (lower(t.name) LIKE ?{p_name} ESCAPE '\\' \
                   OR lower(COALESCE(t.translated_name, '')) LIKE ?{p_trans} ESCAPE '\\')"
        )
    };

    let sql = format!(
        "SELECT t.name, t.translated_name, COUNT(DISTINCT it.illust_id) AS usage_count \
         FROM illusts i \
         JOIN users u ON u.id = i.user_id \
         JOIN illust_tags it ON it.illust_id = i.id \
         JOIN tags t ON t.id = it.tag_id \
         WHERE {where_sql}{tag_filter_sql} \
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
    if is_impossible_filter(filter) {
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
                matches_tag_search(&name, translated_name.as_deref(), &filter.tag_search_query)
                    .then(|| {
                        let state = filter.tag_state(&name);
                        TagRow {
                            name,
                            translated_name,
                            count: 0,
                            state,
                        }
                    })
            })
            .collect();
        return Ok(WorkspaceQueryResult {
            illusts: Vec::new(),
            tags,
            total_count: 0,
        });
    }

    let (where_sql, params) = build_filter_where(filter);
    let illusts = query_illusts(conn, &where_sql, params.clone(), filter).await?;
    let tags = query_dynamic_tags(conn, &where_sql, params, filter).await?;
    let total_count = illusts.len();
    Ok(WorkspaceQueryResult {
        illusts,
        tags,
        total_count,
    })
}
