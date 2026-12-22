//! Domain types for bookmark storage, filter state, sorting, and tag queries.
use std::fmt;

/// Structured database error surfaced to callers and UI status banners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DbError {
    Init(String),
    Query(String),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Init(detail) => write!(f, "Couldn’t open local bookmark database: {detail}"),
            Self::Query(detail) => write!(f, "Local bookmark database query failed: {detail}"),
        }
    }
}

/// Supported sort orders for the bookmark result grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    NewestLiked,
    OldestLiked,
    Newer,
    Oldest,
    Popular,
}

impl SortOrder {
    pub const ALL: &[Self] = &[
        Self::NewestLiked,
        Self::OldestLiked,
        Self::Newer,
        Self::Oldest,
        Self::Popular,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NewestLiked => "Newest liked",
            Self::OldestLiked => "Oldest liked",
            Self::Newer => "Newer",
            Self::Oldest => "Oldest",
            Self::Popular => "Popular",
        }
    }

    pub(super) const fn order_by_sql(self) -> &'static str {
        match self {
            Self::NewestLiked => "i.bookmark_order DESC, i.id DESC",
            Self::OldestLiked => "i.bookmark_order ASC, i.id ASC",
            Self::Newer => "i.create_date DESC, i.id DESC",
            Self::Oldest => "i.create_date ASC, i.id ASC",
            Self::Popular => "i.total_bookmarks DESC, i.id DESC",
        }
    }
}

/// Tri-state filter status for a tag row in the tag panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagFilterState {
    #[default]
    Neutral,
    Included,
    Excluded,
}

/// Complete search, checkbox, sort, and tag filter state for the workspace.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterState {
    pub search_query: String,
    pub sort: SortOrder,
    pub show_public: bool,
    pub show_private: bool,
    pub show_non_ai: bool,
    pub show_ai: bool,
    pub show_safe: bool,
    pub show_r18: bool,
    pub show_r18g: bool,
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub tag_search_query: String,
}

impl Default for FilterState {
    fn default() -> Self {
        Self {
            search_query: String::new(),
            sort: SortOrder::NewestLiked,
            show_public: true,
            show_private: false,
            show_non_ai: true,
            show_ai: false,
            show_safe: true,
            show_r18: false,
            show_r18g: false,
            include_tags: Vec::new(),
            exclude_tags: Vec::new(),
            tag_search_query: String::new(),
        }
    }
}

impl FilterState {
    #[must_use]
    pub fn tag_state(&self, name: &str) -> TagFilterState {
        if self.include_tags.iter().any(|tag| tag == name) {
            TagFilterState::Included
        } else if self.exclude_tags.iter().any(|tag| tag == name) {
            TagFilterState::Excluded
        } else {
            TagFilterState::Neutral
        }
    }

    pub fn toggle_include_tag(&mut self, name: &str) {
        if let Some(pos) = self.include_tags.iter().position(|tag| tag == name) {
            self.include_tags.remove(pos);
            return;
        }
        self.exclude_tags.retain(|tag| tag != name);
        self.include_tags.push(name.to_owned());
    }

    pub fn toggle_exclude_tag(&mut self, name: &str) {
        if let Some(pos) = self.exclude_tags.iter().position(|tag| tag == name) {
            self.exclude_tags.remove(pos);
            return;
        }
        self.include_tags.retain(|tag| tag != name);
        self.exclude_tags.push(name.to_owned());
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Artist record normalized for database persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpsertUser {
    pub id: i64,
    pub name: String,
    pub account: String,
    pub profile_image_url: Option<String>,
    pub is_followed: bool,
}

/// Tag record normalized for database persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpsertTag {
    pub name: String,
    pub translated_name: Option<String>,
}

/// Complete illustration bookmark payload for transactional upsert into Turso.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpsertBookmark {
    pub id: i64,
    pub user: UpsertUser,
    pub title: String,
    pub illust_type: String,
    pub caption: String,
    pub create_date: String,
    pub page_count: i64,
    pub width: i64,
    pub height: i64,
    pub sanity_level: i64,
    pub total_view: i64,
    pub total_bookmarks: i64,
    pub visible: bool,
    pub x_restrict: i64,
    pub illust_ai_type: i64,
    pub bookmark_private: bool,
    pub bookmark_order: i64,
    pub square_medium_url: String,
    pub medium_url: String,
    pub large_url: Option<String>,
    pub image_urls_json: String,
    pub meta_pages_json: String,
    pub tools_json: String,
    pub tags: Vec<UpsertTag>,
}

/// Lightweight illustration projection rendered in the 6-wide virtualized grid.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IllustCard {
    pub id: i64,
    pub title: String,
    pub square_medium_url: String,
    pub bookmark_private: bool,
    pub x_restrict: i64,
    pub illust_ai_type: i64,
    pub page_count: i64,
}

/// Tag row with dynamic usage count under the currently active filter state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagRow {
    pub name: String,
    pub translated_name: Option<String>,
    pub count: u64,
    pub state: TagFilterState,
}

/// Artist followed by the authenticated user, for left-sidebar persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpsertFollowedArtist {
    pub user_id: i64,
    pub name: String,
    pub account: String,
    pub profile_image_url: Option<String>,
    pub private: bool,
    pub follow_order: i64,
}

/// Followed artist ranked by local bookmark count descending for the left sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowedArtistRow {
    pub user_id: i64,
    pub name: String,
    pub account: String,
    pub profile_image_url: Option<String>,
    pub bookmark_count: u64,
}

/// Combined query output keeping the grid and tag panel synchronized.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceQueryResult {
    pub illusts: Vec<IllustCard>,
    pub tags: Vec<TagRow>,
    pub total_count: usize,
}

#[cfg(test)]
mod tests {
    use super::{FilterState, SortOrder, TagFilterState};

    #[test]
    fn default_filters_enable_only_public_non_ai_and_safe() {
        let state = FilterState::default();
        assert_eq!(state.sort, SortOrder::NewestLiked);
        assert!(state.show_public);
        assert!(!state.show_private);
        assert!(state.show_non_ai);
        assert!(!state.show_ai);
        assert!(state.show_safe);
        assert!(!state.show_r18);
        assert!(!state.show_r18g);
        assert_eq!(state.include_tags.len(), 0);
        assert_eq!(state.exclude_tags.len(), 0);
    }

    #[test]
    fn tag_toggles_are_mutually_exclusive_and_reversible() {
        let mut state = FilterState::default();
        assert_eq!(state.tag_state("風景"), TagFilterState::Neutral);

        state.toggle_include_tag("風景");
        assert_eq!(state.tag_state("風景"), TagFilterState::Included);

        state.toggle_exclude_tag("風景");
        assert_eq!(state.tag_state("風景"), TagFilterState::Excluded);
        assert_eq!(state.include_tags.len(), 0);

        state.toggle_exclude_tag("風景");
        assert_eq!(state.tag_state("風景"), TagFilterState::Neutral);
        assert_eq!(state.exclude_tags.len(), 0);

        state.toggle_include_tag("風景");
        state.toggle_include_tag("風景");
        assert_eq!(state.tag_state("風景"), TagFilterState::Neutral);
    }
}
