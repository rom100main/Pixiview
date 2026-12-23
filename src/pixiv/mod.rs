//! Pixiv HTTP image proxy, core domain types, and feature-scoped async API client.
mod artist;
mod auth;
mod bookmarks;
mod client;
mod feeds;
mod illust;
mod image_http;
mod runtime;
mod search;
mod types;

pub use artist::{FollowState, UserDetail, UserWorkType, extract_artist_social_links};
pub use client::PixivClient;
pub use feeds::{FollowRestrict, RankingMode};
pub use illust::{
    ArtistNeighbors, CommentsPage, IllustComment, extract_illust_page_urls, select_artist_neighbors,
};
pub use image_http::PixivHttpClient;
pub use runtime::{run_blocking_init, run_on_tokio, sleep_abortable};
pub use search::{
    PopularityTag, SearchAgeRating, SearchDateRange, SearchIllustQuery, SearchSort, SearchTarget,
    SearchWorkType, TrendingTag, WebTagSearchInfo, illust_matches_search_filters,
};
pub use types::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivAccount,
    PixivIllust, PixivTag, RefreshToken, UserPreview, UserPreviewsPage, WebBookmarkTagsPage,
};
#[cfg(test)]
pub use types::{
    PixivImageUrls, PixivMetaSinglePage, PixivUser, PixivUserProfileImages, WebBookmarkTagEntry,
};
