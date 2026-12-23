//! Compact in-memory columnar + inverted bookmark index loaded from Turso.
//!
//! Exploits Pixiv's hard cap of <= 20 tags per artwork (<= 10 illust + <= 10 user)
//! by packing deduplicated `u32` tag IDs into a flat CSR slice, pre-sorting all
//! 5 sort orders, and using a compact bitset for fast posting-list intersection.
mod load;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use turso::Connection;

use self::load::{build_sort_orders, load_illusts, load_tag_links, load_tags};
use super::filter::{FilterState, SortOrder, TagFilterState};
use super::models::{DbError, IllustCard, TagRow, WorkspaceQueryResult};

pub(super) const TAG_SRC_ILLUST: u8 = 1;
pub(super) const TAG_SRC_BOOKMARK: u8 = 2;

/// Tag metadata stored once inside [`BookmarkIndex`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedTagMeta {
    pub name: String,
    pub translated_name: Option<String>,
    name_lower: String,
    translated_lower: Option<String>,
}

impl IndexedTagMeta {
    pub(super) const fn new(
        name: String,
        translated_name: Option<String>,
        name_lower: String,
        translated_lower: Option<String>,
    ) -> Self {
        Self {
            name,
            translated_name,
            name_lower,
            translated_lower,
        }
    }
}

/// Lightweight tag count entry referencing [`BookmarkIndex::tag`] without cloning strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedTagEntry {
    pub tag_idx: u32,
    pub count: u64,
    pub state: TagFilterState,
}

/// Artist metadata stored once inside [`BookmarkIndex`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedArtistMeta {
    pub user_id: i64,
    pub name: String,
    pub account: String,
    pub profile_image_url: Option<String>,
    name_lower: String,
    account_lower: String,
}

impl IndexedArtistMeta {
    pub(super) fn new(
        user_id: i64,
        name: String,
        account: String,
        profile_image_url: Option<String>,
    ) -> Self {
        let name_lower = name.to_lowercase();
        let account_lower = account.to_lowercase();
        Self {
            user_id,
            name,
            account,
            profile_image_url,
            name_lower,
            account_lower,
        }
    }

    #[must_use]
    pub fn display_name(&self) -> String {
        if self.name.is_empty() {
            format!("User {}", self.user_id)
        } else {
            self.name.clone()
        }
    }
}

/// Lightweight artist count entry referencing [`BookmarkIndex::artist`] without cloning strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedArtistEntry {
    pub artist_idx: u32,
    pub count: u64,
    pub state: TagFilterState,
}

/// Zero-string-allocation query output from [`BookmarkIndex`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexedWorkspaceResult {
    pub illust_indices: Arc<[u32]>,
    pub unfiltered_tags: Arc<[IndexedTagEntry]>,
    pub unfiltered_artists: Arc<[IndexedArtistEntry]>,
}

pub(super) struct IndexedIllust {
    pub card: IllustCard,
    pub artist_idx: u32,
    pub bookmark_order: i64,
    pub create_date: String,
    pub total_bookmarks: i64,
    /// Bit 0: `bookmark_private`, bit 1: `illust_ai_type == 2`, bits 2..=3: `x_restrict` (0/1/2).
    pub flags: u8,
    pub tag_start: u32,
    pub tag_len: u16,
    pub search_text: String,
}

struct QueryContext<'a> {
    filter: &'a FilterState,
    source_mask: u8,
    candidate_bits: Option<Vec<u64>>,
    inc_tag_ids: Vec<u32>,
    exc_tag_ids: Vec<u32>,
    inc_artist_idxs: Vec<u32>,
    exc_artist_idxs: Vec<u32>,
    search_terms: Vec<(String, Vec<bool>)>,
}

/// In-memory filter, search, sort, and dynamic tag/artist-counting index.
pub struct BookmarkIndex {
    illusts: Vec<IndexedIllust>,
    tag_ids_flat: Vec<u32>,
    tag_sources_flat: Vec<u8>,
    tags: Vec<IndexedTagMeta>,
    tag_postings: Vec<Vec<u32>>,
    tag_by_name: HashMap<String, u32>,
    artists: Vec<IndexedArtistMeta>,
    artist_by_id: HashMap<i64, u32>,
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
        let mut loaded_illusts = load_illusts(conn).await?;
        let loaded_links = load_tag_links(
            conn,
            tags.len(),
            &mut loaded_illusts.illusts,
            &loaded_illusts.illust_id_to_idx,
            &tag_id_to_idx,
        )
        .await?;

        let (by_newest_liked, by_newer, by_popular) = build_sort_orders(&loaded_illusts.illusts);

        Ok(Self {
            illusts: loaded_illusts.illusts,
            tag_ids_flat: loaded_links.ids_flat,
            tag_sources_flat: loaded_links.sources_flat,
            tags,
            tag_postings: loaded_links.postings,
            tag_by_name,
            artists: loaded_illusts.artists,
            artist_by_id: loaded_illusts.artist_by_id,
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

    #[must_use]
    pub fn artist(&self, idx: u32) -> Option<&IndexedArtistMeta> {
        self.artists.get(usize::try_from(idx).ok()?)
    }

    #[must_use]
    pub fn artist_by_user_id(&self, user_id: i64) -> Option<&IndexedArtistMeta> {
        let &idx = self.artist_by_id.get(&user_id)?;
        self.artist(idx)
    }

    fn prepare_query<'a>(&self, filter: &'a FilterState) -> Option<QueryContext<'a>> {
        let source_mask = tag_source_mask(filter);
        if is_impossible_filter(filter) || (!filter.include_tags.is_empty() && source_mask == 0) {
            return None;
        }
        let inc_tag_ids = self.resolve_include_ids(&filter.include_tags)?;
        let exc_tag_ids = self.resolve_existing_ids(&filter.exclude_tags);
        let inc_artist_idxs = self.resolve_existing_artist_idxs(&filter.include_artists);
        let exc_artist_idxs = self.resolve_existing_artist_idxs(&filter.exclude_artists);
        let candidate_bits = self.build_include_bitset(&inc_tag_ids);
        let search_terms = self.prepare_search_terms(&filter.search_query);
        Some(QueryContext {
            filter,
            source_mask,
            candidate_bits,
            inc_tag_ids,
            exc_tag_ids,
            inc_artist_idxs,
            exc_artist_idxs,
            search_terms,
        })
    }

    /// Evaluates checkboxes, main search, tag/artist include/exclude, sort order, and dynamic counts.
    #[must_use]
    pub fn query(&self, filter: &FilterState) -> IndexedWorkspaceResult {
        let Some(ctx) = self.prepare_query(filter) else {
            return IndexedWorkspaceResult {
                illust_indices: Arc::from([]),
                unfiltered_tags: Arc::from(self.zero_active_tags(filter)),
                unfiltered_artists: Arc::from(self.zero_active_artists(filter)),
            };
        };

        let mut matched = Vec::new();
        let mut tag_counts = vec![0_u32; self.tags.len()];
        let mut artist_counts = vec![0_u32; self.artists.len()];
        let has_include_artists = !filter.include_artists.is_empty();

        self.visit_in_order(filter.sort, |idx| {
            let Some(artist_idx) = self.matches_illust_base(idx, &ctx) else {
                return;
            };
            if let Some(slot) = artist_counts.get_mut(usize::try_from(artist_idx).unwrap_or(0)) {
                *slot = slot.saturating_add(1);
            }
            if has_include_artists && !ctx.inc_artist_idxs.contains(&artist_idx) {
                return;
            }
            matched.push(idx);
            if ctx.source_mask != 0 {
                for (&tid, &src) in self
                    .illust_tags_slice(idx)
                    .iter()
                    .zip(self.illust_tag_sources_slice(idx))
                {
                    if (src & ctx.source_mask) != 0
                        && let Some(slot) = tag_counts.get_mut(usize::try_from(tid).unwrap_or(0))
                    {
                        *slot = slot.saturating_add(1);
                    }
                }
            }
        });

        let unfiltered_tags = self.collect_tag_entries(tag_counts, filter);
        let unfiltered_artists = self.collect_artist_entries(artist_counts, filter);
        IndexedWorkspaceResult {
            illust_indices: Arc::from(matched),
            unfiltered_tags: Arc::from(unfiltered_tags),
            unfiltered_artists: Arc::from(unfiltered_artists),
        }
    }

    /// Re-evaluates only the sorted illustration indices (skips tag/artist recounting on sort-only changes).
    #[must_use]
    pub fn query_illusts_only(&self, filter: &FilterState) -> Arc<[u32]> {
        let Some(ctx) = self.prepare_query(filter) else {
            return Arc::from([]);
        };
        let has_include_artists = !filter.include_artists.is_empty();

        let mut matched = Vec::new();
        self.visit_in_order(filter.sort, |idx| {
            if let Some(artist_idx) = self.matches_illust_base(idx, &ctx)
                && (!has_include_artists || ctx.inc_artist_idxs.contains(&artist_idx))
            {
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

    /// Filters a cached dynamic artist list by `query` (artist name or account) in sub-millisecond time.
    #[must_use]
    pub fn filter_artists(
        &self,
        unfiltered: &[IndexedArtistEntry],
        query: &str,
    ) -> Arc<[IndexedArtistEntry]> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Arc::from(unfiltered);
        }
        let needle = trimmed.to_lowercase();
        let filtered: Vec<IndexedArtistEntry> = unfiltered
            .iter()
            .copied()
            .filter(|entry| {
                self.artist(entry.artist_idx).is_some_and(|meta| {
                    meta.name_lower.contains(&needle)
                        || meta.account_lower.contains(&needle)
                        || (meta.name.is_empty() && meta.user_id.to_string().contains(&needle))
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

    fn illust_tag_sources_slice(&self, idx: u32) -> &[u8] {
        let Some(illust) = self.illusts.get(usize::try_from(idx).unwrap_or(usize::MAX)) else {
            return &[];
        };
        let start = usize::try_from(illust.tag_start).unwrap_or(0);
        let end = start.saturating_add(usize::from(illust.tag_len));
        self.tag_sources_flat.get(start..end).unwrap_or(&[])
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

    fn resolve_existing_artist_idxs(&self, user_ids: &[i64]) -> Vec<u32> {
        user_ids
            .iter()
            .filter_map(|uid| self.artist_by_id.get(uid).copied())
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

    /// Evaluates all predicates except `include_artists`, returning the matched `artist_idx`.
    fn matches_illust_base(&self, idx: u32, ctx: &QueryContext<'_>) -> Option<u32> {
        let i_usize = usize::try_from(idx).unwrap_or(usize::MAX);
        if let Some(bits) = ctx.candidate_bits.as_deref() {
            let word = *bits.get(i_usize >> 6)?;
            if (word & (1_u64 << (i_usize & 63))) == 0 {
                return None;
            }
        }

        let illust = self.illusts.get(i_usize)?;
        if !matches_flags(illust.flags, ctx.filter) {
            return None;
        }
        if ctx.exc_artist_idxs.contains(&illust.artist_idx) {
            return None;
        }

        let itag_slice = self.illust_tags_slice(idx);
        let isrc_slice = self.illust_tag_sources_slice(idx);

        if !ctx.inc_tag_ids.iter().all(|&req| {
            itag_slice
                .iter()
                .zip(isrc_slice)
                .any(|(&tid, &src)| tid == req && (src & ctx.source_mask) != 0)
        }) {
            return None;
        }
        if !ctx.exc_tag_ids.is_empty()
            && ctx.source_mask != 0
            && itag_slice
                .iter()
                .zip(isrc_slice)
                .any(|(&tid, &src)| (src & ctx.source_mask) != 0 && ctx.exc_tag_ids.contains(&tid))
        {
            return None;
        }
        if !ctx.search_terms.is_empty() {
            let all_match = ctx.search_terms.iter().all(|(term, tag_flags)| {
                illust.search_text.contains(term.as_str())
                    || (ctx.source_mask != 0
                        && itag_slice.iter().zip(isrc_slice).any(|(&tid, &src)| {
                            (src & ctx.source_mask) != 0
                                && tag_flags
                                    .get(usize::try_from(tid).unwrap_or(usize::MAX))
                                    .copied()
                                    .unwrap_or(false)
                        }))
            });
            if !all_match {
                return None;
            }
        }
        Some(illust.artist_idx)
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

    fn collect_artist_entries(
        &self,
        counts: Vec<u32>,
        filter: &FilterState,
    ) -> Vec<IndexedArtistEntry> {
        let mut seen = HashSet::new();
        let mut entries: Vec<IndexedArtistEntry> = counts
            .into_iter()
            .enumerate()
            .filter(|&(_, count)| count > 0)
            .filter_map(|(idx, count)| {
                let artist_idx = u32::try_from(idx).ok()?;
                let meta = self.artists.get(idx)?;
                seen.insert(artist_idx);
                Some(IndexedArtistEntry {
                    artist_idx,
                    count: u64::from(count),
                    state: filter.artist_state(meta.user_id),
                })
            })
            .collect();

        entries.sort_unstable_by(|a, b| {
            b.count.cmp(&a.count).then_with(|| {
                let ma = self.artist(a.artist_idx);
                let mb = self.artist(b.artist_idx);
                ma.map(|m| m.name_lower.as_str())
                    .cmp(&mb.map(|m| m.name_lower.as_str()))
                    .then_with(|| ma.map(|m| m.user_id).cmp(&mb.map(|m| m.user_id)))
            })
        });

        for &user_id in filter
            .include_artists
            .iter()
            .chain(filter.exclude_artists.iter())
        {
            if let Some(&artist_idx) = self.artist_by_id.get(&user_id)
                && seen.insert(artist_idx)
            {
                let state = filter.artist_state(user_id);
                if state != TagFilterState::Neutral {
                    entries.push(IndexedArtistEntry {
                        artist_idx,
                        count: 0,
                        state,
                    });
                }
            }
        }
        entries
    }

    fn zero_active_artists(&self, filter: &FilterState) -> Vec<IndexedArtistEntry> {
        let mut seen = HashSet::new();
        filter
            .include_artists
            .iter()
            .chain(filter.exclude_artists.iter())
            .filter_map(|&user_id| {
                let &artist_idx = self.artist_by_id.get(&user_id)?;
                if !seen.insert(artist_idx) {
                    return None;
                }
                let state = filter.artist_state(user_id);
                (state != TagFilterState::Neutral).then_some(IndexedArtistEntry {
                    artist_idx,
                    count: 0,
                    state,
                })
            })
            .collect()
    }
}

const fn tag_source_mask(filter: &FilterState) -> u8 {
    let mut mask = 0_u8;
    if filter.show_artist_tags {
        mask |= TAG_SRC_ILLUST;
    }
    if filter.show_user_tags {
        mask |= TAG_SRC_BOOKMARK;
    }
    mask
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
