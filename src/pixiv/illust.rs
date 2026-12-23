//! Pixiv Illustration Detail APIs: `/v1/illust/detail`, full-resolution/multi-page URL
//! extraction, artist neighbor works, comments pagination, and Web Ajax Like (いいね).
use serde::Deserialize;
use url::Url;

use super::client::{PixivClient, validate_app_api_next_url};
use super::types::{
    AccessToken, ApiError, BookmarkPage, PhpSessionId, PixivIllust, PixivUser,
    deserialize_i64_or_string, deserialize_null_default,
};

const ILLUST_DETAIL_URL: &str = "https://app-api.pixiv.net/v1/illust/detail";
const ILLUST_COMMENTS_URL: &str = "https://app-api.pixiv.net/v3/illust/comments";
const ILLUST_RELATED_URL: &str = "https://app-api.pixiv.net/v2/illust/related";
const WEB_LIKE_URL: &str = "https://www.pixiv.net/ajax/illusts/like";

#[derive(Debug, Deserialize)]
struct IllustDetailEnvelope {
    illust: PixivIllust,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct CommentStamp {
    #[serde(default)]
    pub stamp_id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub stamp_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct IllustComment {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    pub id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub date: String,
    pub user: PixivUser,
    #[serde(default)]
    pub stamp: Option<CommentStamp>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CommentsPage {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comments: Vec<IllustComment>,
    #[serde(default)]
    pub next_url: Option<String>,
}

/// Immediate `(previous, current, next)` neighbors of an illustration in its artist's feed.
#[derive(Clone, Debug, Default)]
pub struct ArtistNeighbors {
    pub previous: Option<PixivIllust>,
    pub current: Option<PixivIllust>,
    pub next: Option<PixivIllust>,
}

/// Extracts ordered full-quality display image URLs (`original`, falling back to `large`,
/// then `medium`) for single-page and multi-page illustrations, matching `PixEz`'s original quality.
#[must_use]
pub fn extract_illust_page_urls(illust: &PixivIllust) -> Vec<String> {
    if illust.page_count > 1 && !illust.meta_pages.is_empty() {
        let mut urls = Vec::with_capacity(illust.meta_pages.len());
        for entry in &illust.meta_pages {
            let Some(imgs) = entry
                .get("image_urls")
                .and_then(serde_json::Value::as_object)
            else {
                continue;
            };
            let picked = imgs
                .get("original")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    imgs.get("large")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| !s.is_empty())
                })
                .or_else(|| {
                    imgs.get("medium")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| !s.is_empty())
                });
            if let Some(url) = picked {
                urls.push(url.to_owned());
            }
        }
        if !urls.is_empty() {
            return urls;
        }
    }

    let single = illust
        .meta_single_page
        .original_image_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| illust.image_urls.large.as_deref().filter(|s| !s.is_empty()))
        .or_else(|| (!illust.image_urls.medium.is_empty()).then_some(&illust.image_urls.medium))
        .or_else(|| {
            (!illust.image_urls.square_medium.is_empty())
                .then_some(&illust.image_urls.square_medium)
        });
    single.map_or_default(|u| vec![u.to_owned()])
}

/// Selects the immediate `(previous, current, next)` works around `current_id` in an artist's
/// chronological work list.
#[must_use]
pub fn select_artist_neighbors(works: &[PixivIllust], current_id: i64) -> ArtistNeighbors {
    let Some(pos) = works.iter().position(|w| w.id == current_id) else {
        return ArtistNeighbors::default();
    };
    let previous = pos.checked_sub(1).and_then(|ix| works.get(ix)).cloned();
    let current = works.get(pos).cloned();
    let next = pos.checked_add(1).and_then(|ix| works.get(ix)).cloned();
    ArtistNeighbors {
        previous,
        current,
        next,
    }
}

/// Extracts Pixiv's web CSRF token (`"token":"..."`) embedded in `www.pixiv.net` HTML pages.
#[must_use]
pub fn extract_csrf_token(html: &str) -> Option<String> {
    for needle in [r#""token":""#, r#"\"token\":\""#] {
        if let Some(start) = html.find(needle) {
            let rest = html.get(start.saturating_add(needle.len())..)?;
            let end_char = if needle.contains('\\') { '\\' } else { '"' };
            if let Some(end) = rest.find(end_char) {
                let candidate = rest.get(..end)?.trim();
                if candidate.len() >= 16
                    && candidate
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Some(candidate.to_owned());
                }
            }
        }
    }
    None
}

impl PixivClient {
    /// Fetches complete metadata for a single illustration (`/v1/illust/detail`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn illust_detail(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
    ) -> Result<PixivIllust, ApiError> {
        let url = Url::parse_with_params(
            ILLUST_DETAIL_URL,
            [
                ("filter", "for_android".to_owned()),
                ("illust_id", illust_id.to_string()),
            ],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build illust detail URL"))?;
        let env: IllustDetailEnvelope = self.get_app_api_json(access_token, url).await?;
        Ok(env.illust)
    }

    /// Fetches a page of comments for `illust_id` (`/v3/illust/comments`), or follows `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn illust_comments_page(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
        next_url: Option<&str>,
    ) -> Result<CommentsPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(ILLUST_COMMENTS_URL, [("illust_id", illust_id.to_string())])
                .map_err(|_| ApiError::ProtocolViolation("failed to build comments URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a page of recommended/related illustrations for `illust_id`
    /// (`/v2/illust/related?filter=for_android&illust_id=...`), or follows `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn illust_related_page(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                ILLUST_RELATED_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("illust_id", illust_id.to_string()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build related illusts URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    async fn resolve_csrf_token(
        &self,
        php_session_id: &PhpSessionId,
        illust_id: i64,
    ) -> Result<String, ApiError> {
        if let Some(cached) = self.cached_csrf_token() {
            return Ok(cached);
        }
        let page_url = Url::parse(&format!("https://www.pixiv.net/artworks/{illust_id}"))
            .map_err(|_| ApiError::ProtocolViolation("failed to build artwork page URL"))?;
        let html = self
            .get_web_ajax_text(Some(php_session_id), page_url, "https://www.pixiv.net/")
            .await?;
        let token = extract_csrf_token(&html).ok_or(ApiError::ProtocolViolation(
            "couldn’t extract Pixiv CSRF token",
        ))?;
        self.store_csrf_token(token.clone());
        Ok(token)
    }

    /// Sends a Like (いいね) for `illust_id` via Pixiv's Web Ajax endpoint using `PHPSESSID`.
    /// Automatically refreshes a stale cached CSRF token once on HTTP 400/403.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or CSRF extraction failure.
    pub async fn like_illust(
        &self,
        php_session_id: &PhpSessionId,
        illust_id: i64,
    ) -> Result<(), ApiError> {
        let referer = format!("https://www.pixiv.net/artworks/{illust_id}");
        let payload = serde_json::json!({ "illust_id": illust_id.to_string() }).to_string();
        let token = self.resolve_csrf_token(php_session_id, illust_id).await?;

        match self
            .post_web_ajax_json(
                php_session_id,
                &token,
                WEB_LIKE_URL,
                &referer,
                payload.clone(),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(ApiError::Forbidden | ApiError::HttpStatus { code: 400, .. }) => {
                self.clear_csrf_token();
                let fresh = self.resolve_csrf_token(php_session_id, illust_id).await?;
                self.post_web_ajax_json(php_session_id, &fresh, WEB_LIKE_URL, &referer, payload)
                    .await?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CommentsPage, extract_csrf_token, extract_illust_page_urls, select_artist_neighbors,
    };
    use crate::pixiv::{PixivIllust, PixivImageUrls, PixivMetaSinglePage, PixivUser};

    fn make_illust(id: i64, page_count: i64, meta_pages: Vec<serde_json::Value>) -> PixivIllust {
        PixivIllust {
            id,
            title: format!("Art {id}"),
            illust_type: "illust".to_owned(),
            caption: String::new(),
            create_date: String::new(),
            page_count,
            width: 1000,
            height: 1000,
            sanity_level: 2,
            total_view: 0,
            total_bookmarks: 0,
            is_bookmarked: false,
            visible: true,
            x_restrict: 0,
            illust_ai_type: 1,
            image_urls: PixivImageUrls {
                square_medium: format!("https://i.pximg.net/sq/{id}.jpg"),
                medium: format!("https://i.pximg.net/med/{id}.jpg"),
                large: Some(format!("https://i.pximg.net/lg/{id}.jpg")),
            },
            meta_single_page: PixivMetaSinglePage::default(),
            meta_pages,
            tools: Vec::new(),
            user: PixivUser::default(),
            tags: Vec::new(),
        }
    }

    #[test]
    fn extracts_single_and_multi_page_image_urls() {
        let mut single = make_illust(10, 1, Vec::new());
        assert_eq!(
            extract_illust_page_urls(&single),
            vec!["https://i.pximg.net/lg/10.jpg".to_owned()]
        );

        single.meta_single_page.original_image_url =
            Some("https://i.pximg.net/img-original/img/10_p0.png".to_owned());
        assert_eq!(
            extract_illust_page_urls(&single),
            vec!["https://i.pximg.net/img-original/img/10_p0.png".to_owned()]
        );

        let multi = make_illust(
            11,
            3,
            vec![
                serde_json::json!({"image_urls": {"original": "https://i.pximg.net/img-original/p0.png", "large": "https://i.pximg.net/p0.jpg"}}),
                serde_json::json!({"image_urls": {"large": "https://i.pximg.net/p1.jpg", "medium": "https://i.pximg.net/p1m.jpg"}}),
                serde_json::json!({"image_urls": {"medium": "https://i.pximg.net/p2m.jpg"}}),
            ],
        );
        assert_eq!(
            extract_illust_page_urls(&multi),
            vec![
                "https://i.pximg.net/img-original/p0.png".to_owned(),
                "https://i.pximg.net/p1.jpg".to_owned(),
                "https://i.pximg.net/p2m.jpg".to_owned(),
            ]
        );
    }

    #[test]
    fn selects_artist_neighbors_across_boundaries() {
        let works = vec![
            make_illust(100, 1, Vec::new()),
            make_illust(200, 1, Vec::new()),
            make_illust(300, 1, Vec::new()),
        ];

        let first = select_artist_neighbors(&works, 100);
        assert!(first.previous.is_none());
        assert_eq!(first.current.map(|i| i.id), Some(100));
        assert_eq!(first.next.map(|i| i.id), Some(200));

        let mid = select_artist_neighbors(&works, 200);
        assert_eq!(mid.previous.map(|i| i.id), Some(100));
        assert_eq!(mid.current.map(|i| i.id), Some(200));
        assert_eq!(mid.next.map(|i| i.id), Some(300));

        let last = select_artist_neighbors(&works, 300);
        assert_eq!(last.previous.map(|i| i.id), Some(200));
        assert_eq!(last.current.map(|i| i.id), Some(300));
        assert!(last.next.is_none());

        let missing = select_artist_neighbors(&works, 999);
        assert!(missing.previous.is_none());
        assert!(missing.current.is_none());
        assert!(missing.next.is_none());
    }

    #[test]
    fn deserializes_comments_page_with_text_and_stamp_and_extracts_csrf() {
        let raw = r#"{
            "comments": [
                {
                    "id": 501,
                    "comment": "Beautiful lighting!",
                    "date": "2025-05-01T08:00:00+09:00",
                    "user": { "id": 12, "name": "Aoi", "account": "aoi" },
                    "stamp": null
                },
                {
                    "id": 502,
                    "comment": "",
                    "date": "2025-05-01T09:00:00+09:00",
                    "user": { "id": 13, "name": "Ren", "account": "ren" },
                    "stamp": { "stamp_id": 301, "stamp_url": "https://s.pximg.net/stamp/301.jpg" }
                }
            ],
            "next_url": "https://app-api.pixiv.net/v3/illust/comments?illust_id=1&offset=30"
        }"#;
        let parsed: Result<CommentsPage, _> = serde_json::from_str(raw);
        assert!(parsed.is_ok());
        if let Ok(page) = parsed {
            assert_eq!(page.comments.len(), 2);
            assert_eq!(
                page.comments.first().map(|c| c.comment.as_str()),
                Some("Beautiful lighting!")
            );
            assert_eq!(
                page.comments
                    .get(1)
                    .and_then(|c| c.stamp.as_ref())
                    .map(|s| s.stamp_url.as_str()),
                Some("https://s.pximg.net/stamp/301.jpg")
            );
        }

        let html =
            r#"<meta name="global-data" content='{"token":"0123456789abcdef0123456789abcdef"}'>"#;
        assert_eq!(
            extract_csrf_token(html).as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }
}
