//! Pixiv Search API endpoints (illustrations, users, autocomplete, trending tags, Pixpedia).
mod query;
mod web_parse;

use serde::Deserialize;
use url::Url;

pub use self::query::{
    PopularityTag, SearchAgeRating, SearchDateRange, SearchIllustQuery, SearchSort, SearchTarget,
    SearchWorkType, build_search_illust_url, illust_matches_search_filters, today_unix_days,
};
pub use self::web_parse::{
    WebTagSearchInfo, parse_web_search_tag_info, parse_web_tag_info_pixpedia,
};
use super::client::{PixivClient, validate_app_api_next_url};
use super::types::{
    AccessToken, ApiError, BookmarkPage, PhpSessionId, PixivIllust, PixivTag, UserPreviewsPage,
    deserialize_null_default,
};

const SEARCH_USER_URL: &str = "https://app-api.pixiv.net/v1/search/user";
const SEARCH_AUTOCOMPLETE_URL: &str = "https://app-api.pixiv.net/v2/search/autocomplete";
const TRENDING_TAGS_URL: &str = "https://app-api.pixiv.net/v1/trending-tags/illust";

#[derive(Clone, Debug, Deserialize)]
pub struct TrendingTag {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub tag: String,
    #[serde(default)]
    pub translated_name: Option<String>,
    pub illust: PixivIllust,
}

#[derive(Debug, Deserialize)]
struct TrendingTagsEnvelope {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    trend_tags: Vec<TrendingTag>,
}

#[derive(Debug, Deserialize)]
struct AutocompleteEnvelope {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    tags: Vec<PixivTag>,
}

impl PixivClient {
    /// Searches illustrations via `/v1/search/illust` or `/v1/search/popular-preview/illust`
    /// (for non-premium Popular sort), or follows a validated `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn search_illusts_page(
        &self,
        access_token: &AccessToken,
        query: &SearchIllustQuery,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            build_search_illust_url(query, today_unix_days())?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Searches Pixiv artists via `/v1/search/user`, or follows a validated `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn search_users_page(
        &self,
        access_token: &AccessToken,
        word: &str,
        next_url: Option<&str>,
    ) -> Result<UserPreviewsPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                SEARCH_USER_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("word", word.trim().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build search user URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches tag autocomplete suggestions via `/v2/search/autocomplete`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn search_autocomplete(
        &self,
        access_token: &AccessToken,
        word: &str,
    ) -> Result<Vec<PixivTag>, ApiError> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let url = Url::parse_with_params(
            SEARCH_AUTOCOMPLETE_URL,
            [
                ("merge_plain_keyword_results", "true".to_owned()),
                ("word", trimmed.to_owned()),
            ],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build autocomplete URL"))?;
        let env: AutocompleteEnvelope = self.get_app_api_json(access_token, url).await?;
        Ok(env.tags)
    }

    /// Fetches trending illustration tags via `/v1/trending-tags/illust`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn trending_tags_illust(
        &self,
        access_token: &AccessToken,
    ) -> Result<Vec<TrendingTag>, ApiError> {
        let url = Url::parse_with_params(TRENDING_TAGS_URL, [("filter", "for_android")])
            .map_err(|_| ApiError::ProtocolViolation("failed to build trending tags URL"))?;
        let env: TrendingTagsEnvelope = self.get_app_api_json(access_token, url).await?;
        Ok(env.trend_tags)
    }

    /// Fetches related tags + translations from `/ajax/search/artworks/{word}` and Pixpedia
    /// summary/thumbnail from `/ajax/tag/info?tag={word}` in parallel.
    ///
    /// # Errors
    /// Returns [`ApiError`] if URL construction fails or both web requests fail.
    pub async fn web_search_tag_info(
        &self,
        php_session_id: Option<&PhpSessionId>,
        word: &str,
    ) -> Result<WebTagSearchInfo, ApiError> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return Ok(WebTagSearchInfo::default());
        }
        let mut search_url = Url::parse("https://www.pixiv.net/ajax/search/artworks/")
            .map_err(|_| ApiError::ProtocolViolation("failed to build web search URL"))?;
        search_url
            .path_segments_mut()
            .map_err(|()| ApiError::ProtocolViolation("web search URL cannot be base"))?
            .pop_if_empty()
            .push(trimmed);
        search_url
            .query_pairs_mut()
            .append_pair("word", trimmed)
            .append_pair("p", "1")
            .append_pair("mode", "all")
            .append_pair("lang", "en");

        let tag_info_url = Url::parse_with_params(
            "https://www.pixiv.net/ajax/tag/info",
            [("tag", trimmed), ("lang", "en")],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build web tag info URL"))?;

        let (search_res, tag_info_res) = futures::future::join(
            self.get_web_ajax_text(php_session_id, search_url, "https://www.pixiv.net/"),
            self.get_web_ajax_text(php_session_id, tag_info_url, "https://www.pixiv.net/"),
        )
        .await;

        let mut info = match search_res {
            Ok(body) => parse_web_search_tag_info(trimmed, &body).unwrap_or_default(),
            Err(err) => {
                if tag_info_res.is_err() {
                    return Err(err);
                }
                WebTagSearchInfo::default()
            }
        };

        if let Ok(tag_body) = tag_info_res
            && let Ok((pixpedia, en_tag)) = parse_web_tag_info_pixpedia(&tag_body)
        {
            if pixpedia.is_some() {
                info.pixpedia = pixpedia;
            }
            if info.translated_name.is_none() {
                info.translated_name = en_tag;
            }
        }

        Ok(info)
    }
}
