//! Pixiv HTTP image proxy, domain types, and async API client.
mod actions;
mod artist;
mod browse;
mod client;
mod detail;
mod image_http;
mod parse;
mod runtime;
mod search;
mod search_web;
mod types;

pub use artist::{FollowState, UserDetail, extract_artist_social_links};
pub use browse::{FollowRestrict, RankingMode};
pub use client::PixivClient;
pub use detail::{
    ArtistNeighbors, CommentsPage, IllustComment, UserWorkType, extract_illust_page_urls,
    select_artist_neighbors,
};
pub use image_http::PixivHttpClient;
pub use runtime::{run_blocking_init, run_on_tokio, sleep_abortable};
pub use search::{
    PopularityTag, SearchAgeRating, SearchDateRange, SearchIllustQuery, SearchSort, SearchTarget,
    SearchWorkType, TrendingTag, illust_matches_search_filters,
};
pub use search_web::WebTagSearchInfo;
pub use types::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivAccount,
    PixivIllust, PixivTag, RefreshToken, UserPreview, UserPreviewsPage, WebBookmarkTagsPage,
};
#[cfg(test)]
pub use types::{
    PixivImageUrls, PixivMetaSinglePage, PixivUser, PixivUserProfileImages, WebBookmarkTagEntry,
};
