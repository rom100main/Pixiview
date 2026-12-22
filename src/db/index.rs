//! Compact in-memory columnar + inverted bookmark index loaded from Turso.
//!
//! Exploits Pixiv's hard cap of <= 20 tags per artwork (<= 10 illust + <= 10 user)
//! by packing deduplicated `u32` tag IDs into a flat CSR slice, pre-sorting all
//! 5 sort orders, and using a compact bitset for fast posting-list intersection.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use turso::Connection;

use super::types::{
    DbError, FilterState, IllustCard, SortOrder, TagFilterState, TagRow, WorkspaceQueryResult,
};

/// Tag metadata stored once inside [`BookmarkIndex`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedTagMeta {
    pub name: String,
    pub translated_name: Option<String>,
    name_lower: String,
    translated_lower: Option<String>,
}

/// Lightweight tag count entry referencing [`BookmarkIndex::tag`] without cloning strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedTagEntry {
    pub tag_idx: u32,
    pub count: u64,
    pub state: TagFilterState,
}

/// Zero-string-allocation query output from [`BookmarkIndex`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexedWorkspaceResult {
    pub illust_indices: Arc<[u32]>,
    pub unfiltered_tags: Arc<[IndexedTagEntry]>,
}

struct IndexedIllust {
    card: IllustCard,
    bookmark_order: i64,
    create_date: String,
    total_bookmarks: i64,
    /// Bit 0: `bookmark_private`, bit 1: `illust_ai_type == 2`, bits 2..=3: `x_restrict` (0/1/2).
    flags: u8,
    tag_start: u32,
    tag_len: u16,
    search_text: String,
}

/// In-memory filter, search, sort, and dynamic tag-counting index.
pub struct BookmarkIndex {
    illusts: Vec<IndexedIllust>,
    tag_ids_flat: Vec<u32>,
    tags: Vec<IndexedTagMeta>,
    tag_postings: Vec<Vec<u32>>,
    tag_by_name: HashMap<String, u32>,
    by_newest_liked: Vec<u32>,
    by_newer: Vec<u32>,
    by_popular: Vec<u32>,
}

impl BookmarkIndex {
    /// Loads a fresh [`BookmarkIndex`] snapshot from `conn`.
    ///
    /// # Errors
    /// Returns [`DbError::Query`] if reading from Turso fails.
    pub async fn load(conn: &Connection) -> Result<Self, DbError> {
        let (tags, tag_id_to_idx, tag_by_name) = load_tags(conn).await?;
        let (mut illusts, illust_id_to_idx) = load_illusts(conn).await?;
        let (tag_ids_flat, tag_postings) = load_tag_links(
            conn,
            tags.len(),
            &mut illusts,
            &illust_id_to_idx,
            &tag_id_to_idx,
        )
        .await?;

        let (by_newest_liked, by_newer, by_popular) = build_sort_orders(&illusts);

        Ok(Self {
            illusts,
            tag_ids_flat,
            tags,
            tag_postings,
            tag_by_name,
            by_newest_liked,
            by_newer,
            by_popular,
        })
    }

    #[must_use]
    pub const fn illust_count(&self) -> usize {
        self.illusts.len()
    }

    #[must_use]
    pub const fn tag_count(&self) -> usize {
        self.tags.len()
    }

    #[must_use]
    pub const fn flat_tag_links(&self) -> usize {
        self.tag_ids_flat.len()
    }

    #[must_use]
    pub fn illust(&self, idx: u32) -> Option<&IllustCard> {
        self.illusts
            .get(usize::try_from(idx).ok()?)
            .map(|item| &item.card)
    }

    #[must_use]
    pub fn tag(&self, idx: u32) -> Option<&IndexedTagMeta> {
        self.tags.get(usize::try_from(idx).ok()?)
    }

    /// Evaluates checkboxes, main search, tag include/exclude, sort order, and dynamic tag counts.
    #[must_use]
    pub fn query(&self, filter: &FilterState) -> IndexedWorkspaceResult {
        if is_impossible_filter(filter) {
            return IndexedWorkspaceResult {
                illust_indices: Arc::from([]),
                unfiltered_tags: Arc::from(self.zero_active_tags(filter)),
            };
        }

        let Some(inc_ids) = self.resolve_include_ids(&filter.include_tags) else {
            return IndexedWorkspaceResult {
                illust_indices: Arc::from([]),
                unfiltered_tags: Arc::from(self.zero_active_tags(filter)),
            };
        };
        let exc_ids = self.resolve_existing_ids(&filter.exclude_tags);
        let candidate_bits = self.build_include_bitset(&inc_ids);
        let search_terms = self.prepare_search_terms(&filter.search_query);

        let mut matched = Vec::new();
        let mut counts = vec![0_u32; self.tags.len()];

        self.visit_in_order(filter.sort, |idx| {
            if !self.matches_illust(
                idx,
                filter,
                candidate_bits.as_deref(),
                &inc_ids,
                &exc_ids,
                &search_terms,
            ) {
                return;
            }
            matched.push(idx);
            for &tid in self.illust_tags_slice(idx) {
                if let Some(slot) = counts.get_mut(usize::try_from(tid).unwrap_or(0)) {
                    *slot = slot.saturating_add(1);
                }
            }
        });

        let unfiltered_tags = self.collect_tag_entries(counts, filter);
        IndexedWorkspaceResult {
            illust_indices: Arc::from(matched),
            unfiltered_tags: Arc::from(unfiltered_tags),
        }
    }

    /// Re-evaluates only the sorted illustration indices (skips tag recounting on sort-only changes).
    #[must_use]
    pub fn query_illusts_only(&self, filter: &FilterState) -> Arc<[u32]> {
        if is_impossible_filter(filter) {
            return Arc::from([]);
        }
        let Some(inc_ids) = self.resolve_include_ids(&filter.include_tags) else {
            return Arc::from([]);
        };
        let exc_ids = self.resolve_existing_ids(&filter.exclude_tags);
        let candidate_bits = self.build_include_bitset(&inc_ids);
        let search_terms = self.prepare_search_terms(&filter.search_query);

        let mut matched = Vec::new();
        self.visit_in_order(filter.sort, |idx| {
            if self.matches_illust(
                idx,
                filter,
                candidate_bits.as_deref(),
                &inc_ids,
                &exc_ids,
                &search_terms,
            ) {
                matched.push(idx);
            }
        });
        Arc::from(matched)
    }

    /// Filters a cached dynamic tag list by `query` (Japanese or translated name) in sub-millisecond time.
    #[must_use]
    pub fn filter_tags(
        &self,
        unfiltered: &[IndexedTagEntry],
        query: &str,
    ) -> Arc<[IndexedTagEntry]> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Arc::from(unfiltered);
        }
        let needle = trimmed.to_lowercase();
        let filtered: Vec<IndexedTagEntry> = unfiltered
            .iter()
            .copied()
            .filter(|entry| {
                self.tag(entry.tag_idx).is_some_and(|meta| {
                    meta.name_lower.contains(&needle)
                        || meta
                            .translated_lower
                            .as_deref()
                            .is_some_and(|trans| trans.contains(&needle))
                })
            })
            .collect();
        Arc::from(filtered)
    }

    /// Materializes a [`WorkspaceQueryResult`] (used for parity tests and benchmarks).
    #[must_use]
    pub fn query_workspace(&self, filter: &FilterState) -> WorkspaceQueryResult {
        let indexed = self.query(filter);
        let visible_tags = self.filter_tags(&indexed.unfiltered_tags, &filter.tag_search_query);

        let illusts: Vec<IllustCard> = indexed
            .illust_indices
            .iter()
            .filter_map(|&idx| self.illust(idx).cloned())
            .collect();
        let mut tags: Vec<TagRow> = visible_tags
            .iter()
            .filter_map(|entry| {
                let meta = self.tag(entry.tag_idx)?;
                Some(TagRow {
                    name: meta.name.clone(),
                    translated_name: meta.translated_name.clone(),
                    count: entry.count,
                    state: entry.state,
                })
            })
            .collect();

        // Include any active filter tag names that don't exist in `tags` at all.
        let needle = filter.tag_search_query.trim().to_lowercase();
        for name in filter.include_tags.iter().chain(filter.exclude_tags.iter()) {
            if !self.tag_by_name.contains_key(name)
                && (needle.is_empty() || name.to_lowercase().contains(&needle))
            {
                tags.push(TagRow {
                    name: name.clone(),
                    translated_name: None,
                    count: 0,
                    state: filter.tag_state(name),
                });
            }
        }

        let total_count = illusts.len();
        WorkspaceQueryResult {
            illusts,
            tags,
            total_count,
        }
    }

    fn illust_tags_slice(&self, idx: u32) -> &[u32] {
        let Some(illust) = self.illusts.get(usize::try_from(idx).unwrap_or(usize::MAX)) else {
            return &[];
        };
        let start = usize::try_from(illust.tag_start).unwrap_or(0);
        let end = start.saturating_add(usize::from(illust.tag_len));
        self.tag_ids_flat.get(start..end).unwrap_or(&[])
    }

    fn resolve_include_ids(&self, names: &[String]) -> Option<Vec<u32>> {
        let mut ids = Vec::with_capacity(names.len());
        for name in names {
            ids.push(*self.tag_by_name.get(name)?);
        }
        Some(ids)
    }

    fn resolve_existing_ids(&self, names: &[String]) -> Vec<u32> {
        names
            .iter()
            .filter_map(|name| self.tag_by_name.get(name).copied())
            .collect()
    }

    fn build_include_bitset(&self, include_ids: &[u32]) -> Option<Vec<u64>> {
        let (&smallest_tid, _) = include_ids
            .iter()
            .filter_map(|tid| {
                let len = self
                    .tag_postings
                    .get(usize::try_from(*tid).ok()?)
                    .map(Vec::len)?;
                Some((tid, len))
            })
            .min_by_key(|&(_, len)| len)?;

        let postings = self.tag_postings.get(usize::try_from(smallest_tid).ok()?)?;
        let words = self.illusts.len().div_ceil(64);
        let mut bits = vec![0_u64; words];
        for &illust_idx in postings {
            let idx = usize::try_from(illust_idx).unwrap_or(usize::MAX);
            if let Some(word) = bits.get_mut(idx >> 6) {
                *word |= 1_u64 << (idx & 63);
            }
        }
        Some(bits)
    }

    fn prepare_search_terms(&self, search_query: &str) -> Vec<(String, Vec<bool>)> {
        search_query
            .split_whitespace()
            .map(|raw| {
                let term = raw.to_lowercase();
                let tag_flags: Vec<bool> = self
                    .tags
                    .iter()
                    .map(|tag| {
                        tag.name_lower.contains(&term)
                            || tag
                                .translated_lower
                                .as_deref()
                                .is_some_and(|trans| trans.contains(&term))
                    })
                    .collect();
                (term, tag_flags)
            })
            .collect()
    }

    fn visit_in_order(&self, sort: SortOrder, mut visit: impl FnMut(u32)) {
        match sort {
            SortOrder::NewestLiked => {
                for &idx in &self.by_newest_liked {
                    visit(idx);
                }
            }
            SortOrder::OldestLiked => {
                for &idx in self.by_newest_liked.iter().rev() {
                    visit(idx);
                }
            }
            SortOrder::Newer => {
                for &idx in &self.by_newer {
                    visit(idx);
                }
            }
            SortOrder::Oldest => {
                for &idx in self.by_newer.iter().rev() {
                    visit(idx);
                }
            }
            SortOrder::Popular => {
                for &idx in &self.by_popular {
                    visit(idx);
                }
            }
        }
    }

    fn matches_illust(
        &self,
        idx: u32,
        filter: &FilterState,
        candidate_bits: Option<&[u64]>,
        inc_ids: &[u32],
        exc_ids: &[u32],
        search_terms: &[(String, Vec<bool>)],
    ) -> bool {
        let i_usize = usize::try_from(idx).unwrap_or(usize::MAX);
        if let Some(bits) = candidate_bits {
            let Some(&word) = bits.get(i_usize >> 6) else {
                return false;
            };
            if (word & (1_u64 << (i_usize & 63))) == 0 {
                return false;
            }
        }

        let Some(illust) = self.illusts.get(i_usize) else {
            return false;
        };
        if !matches_flags(illust.flags, filter) {
            return false;
        }

        let itag_slice = self.illust_tags_slice(idx);
        if !inc_ids.iter().all(|req| itag_slice.contains(req)) {
            return false;
        }
        if exc_ids.iter().any(|ban| itag_slice.contains(ban)) {
            return false;
        }
        if !search_terms.is_empty() {
            let all_match = search_terms.iter().all(|(term, tag_flags)| {
                illust.search_text.contains(term.as_str())
                    || itag_slice.iter().any(|&tid| {
                        tag_flags
                            .get(usize::try_from(tid).unwrap_or(usize::MAX))
                            .copied()
                            .unwrap_or(false)
                    })
            });
            if !all_match {
                return false;
            }
        }
        true
    }

    fn collect_tag_entries(&self, counts: Vec<u32>, filter: &FilterState) -> Vec<IndexedTagEntry> {
        let mut seen = HashSet::new();
        let mut entries: Vec<IndexedTagEntry> = counts
            .into_iter()
            .enumerate()
            .filter(|&(_, count)| count > 0)
            .filter_map(|(idx, count)| {
                let tag_idx = u32::try_from(idx).ok()?;
                let meta = self.tags.get(idx)?;
                seen.insert(tag_idx);
                Some(IndexedTagEntry {
                    tag_idx,
                    count: u64::from(count),
                    state: filter.tag_state(&meta.name),
                })
            })
            .collect();

        entries.sort_unstable_by(|a, b| {
            b.count.cmp(&a.count).then_with(|| {
                let na = self.tag(a.tag_idx).map(|t| t.name.as_str());
                let nb = self.tag(b.tag_idx).map(|t| t.name.as_str());
                na.cmp(&nb)
            })
        });

        // Keep actively included/excluded tags visible with count 0 so users can toggle them off.
        for name in filter.include_tags.iter().chain(filter.exclude_tags.iter()) {
            if let Some(&tag_idx) = self.tag_by_name.get(name)
                && seen.insert(tag_idx)
            {
                let state = filter.tag_state(name);
                if state != TagFilterState::Neutral {
                    entries.push(IndexedTagEntry {
                        tag_idx,
                        count: 0,
                        state,
                    });
                }
            }
        }
        entries
    }

    fn zero_active_tags(&self, filter: &FilterState) -> Vec<IndexedTagEntry> {
        let mut seen = HashSet::new();
        filter
            .include_tags
            .iter()
            .chain(filter.exclude_tags.iter())
            .filter_map(|name| {
                let &tag_idx = self.tag_by_name.get(name)?;
                if !seen.insert(tag_idx) {
                    return None;
                }
                let state = filter.tag_state(name);
                (state != TagFilterState::Neutral).then_some(IndexedTagEntry {
                    tag_idx,
                    count: 0,
                    state,
                })
            })
            .collect()
    }
}

const fn is_impossible_filter(filter: &FilterState) -> bool {
    (!filter.show_public && !filter.show_private)
        || (!filter.show_non_ai && !filter.show_ai)
        || (!filter.show_safe && !filter.show_r18 && !filter.show_r18g)
}

const fn matches_flags(flags: u8, filter: &FilterState) -> bool {
    let is_private = (flags & 1) != 0;
    let is_ai = (flags & 2) != 0;
    let xr = (flags >> 2) & 3;

    let vis_ok = (filter.show_public && !is_private) || (filter.show_private && is_private);
    let ai_ok = (filter.show_non_ai && !is_ai) || (filter.show_ai && is_ai);
    let rating_ok = match xr {
        0 => filter.show_safe,
        1 => filter.show_r18,
        _ => filter.show_r18g,
    };
    vis_ok && ai_ok && rating_ok
}

async fn load_tags(
    conn: &Connection,
) -> Result<(Vec<IndexedTagMeta>, HashMap<i64, u32>, HashMap<String, u32>), DbError> {
    let mut tag_id_to_idx = HashMap::new();
    let mut tag_by_name = HashMap::new();
    let mut tags = Vec::new();

    let mut rows = conn
        .query(
            "SELECT id, name, translated_name, name_lower, translated_name_lower FROM tags",
            (),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let db_id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let name: String = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let translated_name: Option<String> = row
            .get(2)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let name_lower_raw: String = row
            .get(3)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let translated_lower_raw: Option<String> = row
            .get(4)
            .map_err(|error| DbError::Query(error.to_string()))?;

        let name_lower = if name_lower_raw.is_empty() && !name.is_empty() {
            name.to_lowercase()
        } else {
            name_lower_raw
        };
        let translated_lower =
            translated_lower_raw.or_else(|| translated_name.as_deref().map(str::to_lowercase));

        let idx = u32::try_from(tags.len()).unwrap_or(u32::MAX);
        tag_id_to_idx.insert(db_id, idx);
        tag_by_name.insert(name.clone(), idx);
        tags.push(IndexedTagMeta {
            name,
            translated_name,
            name_lower,
            translated_lower,
        });
    }

    Ok((tags, tag_id_to_idx, tag_by_name))
}

async fn load_illusts(
    conn: &Connection,
) -> Result<(Vec<IndexedIllust>, HashMap<i64, u32>), DbError> {
    let mut illust_id_to_idx = HashMap::new();
    let mut illusts = Vec::new();

    let mut rows = conn
        .query(
            "SELECT id, title, square_medium_url, bookmark_private, x_restrict, \
                    illust_ai_type, page_count, bookmark_order, create_date, \
                    total_bookmarks, search_text \
             FROM illusts",
            (),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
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
        let bookmark_private_i64: i64 = row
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
        let bookmark_order: i64 = row
            .get(7)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let create_date: String = row
            .get(8)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let total_bookmarks: i64 = row
            .get(9)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let search_text: String = row
            .get(10)
            .map_err(|error| DbError::Query(error.to_string()))?;

        let bookmark_private = bookmark_private_i64 != 0;
        let mut flags = 0_u8;
        if bookmark_private {
            flags |= 1;
        }
        if illust_ai_type == 2 {
            flags |= 2;
        }
        let xr = u8::try_from(x_restrict.clamp(0, 2)).unwrap_or(0);
        flags |= xr << 2;

        let idx = u32::try_from(illusts.len()).unwrap_or(u32::MAX);
        illust_id_to_idx.insert(id, idx);
        illusts.push(IndexedIllust {
            card: IllustCard {
                id,
                title,
                square_medium_url,
                bookmark_private,
                x_restrict,
                illust_ai_type,
                page_count,
            },
            bookmark_order,
            create_date,
            total_bookmarks,
            flags,
            tag_start: 0,
            tag_len: 0,
            search_text,
        });
    }

    Ok((illusts, illust_id_to_idx))
}

async fn load_tag_links(
    conn: &Connection,
    tag_count: usize,
    illusts: &mut [IndexedIllust],
    illust_id_to_idx: &HashMap<i64, u32>,
    tag_id_to_idx: &HashMap<i64, u32>,
) -> Result<(Vec<u32>, Vec<Vec<u32>>), DbError> {
    let mut per_illust: Vec<Vec<u32>> = vec![Vec::new(); illusts.len()];

    let mut rows = conn
        .query("SELECT illust_id, tag_id FROM illust_tags", ())
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let illust_id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let tag_db_id: i64 = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        if let (Some(&i_idx), Some(&t_idx)) = (
            illust_id_to_idx.get(&illust_id),
            tag_id_to_idx.get(&tag_db_id),
        ) && let Some(slot) = per_illust.get_mut(usize::try_from(i_idx).unwrap_or(usize::MAX))
        {
            slot.push(t_idx);
        }
    }

    let total_links: usize = per_illust.iter().map(Vec::len).sum();
    let mut tag_ids_flat = Vec::with_capacity(total_links);
    let mut tag_postings: Vec<Vec<u32>> = vec![Vec::new(); tag_count];

    for (i_usize, list) in per_illust.into_iter().enumerate() {
        let start = u32::try_from(tag_ids_flat.len()).unwrap_or(u32::MAX);
        let len = u16::try_from(list.len()).unwrap_or(u16::MAX);
        let i_u32 = u32::try_from(i_usize).unwrap_or(u32::MAX);
        for tid in list {
            tag_ids_flat.push(tid);
            if let Some(posting) = tag_postings.get_mut(usize::try_from(tid).unwrap_or(usize::MAX))
            {
                posting.push(i_u32);
            }
        }
        if let Some(illust) = illusts.get_mut(i_usize) {
            illust.tag_start = start;
            illust.tag_len = len;
        }
    }

    Ok((tag_ids_flat, tag_postings))
}

fn build_sort_orders(illusts: &[IndexedIllust]) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let base: Vec<u32> = (0..illusts.len())
        .filter_map(|i| u32::try_from(i).ok())
        .collect();

    let mut by_newest_liked = base.clone();
    by_newest_liked.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .bookmark_order
                .cmp(&ia.bookmark_order)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    let mut by_newer = base.clone();
    by_newer.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .create_date
                .cmp(&ia.create_date)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    let mut by_popular = base;
    by_popular.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .total_bookmarks
                .cmp(&ia.total_bookmarks)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    (by_newest_liked, by_newer, by_popular)
}
