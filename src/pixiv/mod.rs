//! Pixiv HTTP image proxy, core domain types, and feature-scoped async API client.
mod artist;
mod auth;
mod bookmarks;
mod cache;
mod client;
mod feeds;
mod illust;
mod image_http;
mod runtime;
mod search;
mod types;

pub use artist::{
    FollowState, SocialLink, UserDetail, UserWorkType, extract_artist_social_links,
    social_url_dedup_key,
};
pub use bookmarks::{BookmarkDetail, BookmarkDetailTag};
pub use cache::TtlCache;
pub use client::PixivClient;
pub use feeds::{FollowRestrict, RankingMode};
pub use illust::{CommentsPage, IllustComment, extract_illust_page_urls};
pub use image_http::{PixivHttpClient, save_pixiv_images_to_downloads};
pub use runtime::{run_blocking_init, run_on_tokio, sleep_abortable};
pub use search::{
    PopularityTag, SearchAgeRating, SearchDateRange, SearchIllustQuery, SearchSort, SearchTarget,
    SearchWorkType, TrendingTag, WebTagSearchInfo, illust_matches_search_filters,
};
pub use types::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivAccount,
    PixivIllust, PixivImageUrls, PixivTag, PixivUser, RefreshToken, UserPreview, UserPreviewsPage,
    WebBookmarkTagsPage,
};
#[cfg(test)]
pub use types::{PixivMetaSinglePage, PixivUserProfileImages, WebBookmarkTagEntry};
