//! Local Bookmarks filter, sort order, and tri-state tag toggle domain model.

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

/// Complete search, checkbox, sort, tag, and artist filter state for the Bookmarks workspace.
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
    pub show_artist_tags: bool,
    pub show_user_tags: bool,
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub tag_search_query: String,
    pub include_artists: Vec<i64>,
    pub exclude_artists: Vec<i64>,
    pub artist_search_query: String,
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
            show_artist_tags: true,
            show_user_tags: true,
            include_tags: Vec::new(),
            exclude_tags: Vec::new(),
            tag_search_query: String::new(),
            include_artists: Vec::new(),
            exclude_artists: Vec::new(),
            artist_search_query: String::new(),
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

    #[must_use]
    pub fn artist_state(&self, user_id: i64) -> TagFilterState {
        if self.include_artists.contains(&user_id) {
            TagFilterState::Included
        } else if self.exclude_artists.contains(&user_id) {
            TagFilterState::Excluded
        } else {
            TagFilterState::Neutral
        }
    }

    pub fn toggle_include_artist(&mut self, user_id: i64) {
        if let Some(pos) = self.include_artists.iter().position(|&id| id == user_id) {
            self.include_artists.remove(pos);
            return;
        }
        self.exclude_artists.retain(|&id| id != user_id);
        self.include_artists.push(user_id);
    }

    pub fn toggle_exclude_artist(&mut self, user_id: i64) {
        if let Some(pos) = self.exclude_artists.iter().position(|&id| id == user_id) {
            self.exclude_artists.remove(pos);
            return;
        }
        self.include_artists.retain(|&id| id != user_id);
        self.exclude_artists.push(user_id);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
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
        assert!(state.show_artist_tags);
        assert!(state.show_user_tags);
        assert_eq!(state.include_tags.len(), 0);
        assert_eq!(state.exclude_tags.len(), 0);
        assert_eq!(state.include_artists.len(), 0);
        assert_eq!(state.exclude_artists.len(), 0);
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

    #[test]
    fn artist_toggles_are_mutually_exclusive_and_reversible() {
        let mut state = FilterState::default();
        assert_eq!(state.artist_state(42), TagFilterState::Neutral);

        state.toggle_include_artist(42);
        assert_eq!(state.artist_state(42), TagFilterState::Included);

        state.toggle_exclude_artist(42);
        assert_eq!(state.artist_state(42), TagFilterState::Excluded);
        assert_eq!(state.include_artists.len(), 0);

        state.toggle_exclude_artist(42);
        assert_eq!(state.artist_state(42), TagFilterState::Neutral);
        assert_eq!(state.exclude_artists.len(), 0);

        state.toggle_include_artist(42);
        state.toggle_include_artist(42);
        assert_eq!(state.artist_state(42), TagFilterState::Neutral);
    }
}
