//! Database error and storage/projection record models.
use std::fmt;

use super::filter::TagFilterState;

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
    pub user_id: i64,
    pub artist_name: String,
    pub artist_avatar_url: Option<String>,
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
