//! Pixiv Bookmarks App API (list, detail, add, delete) and Web Ajax `bookmarkTags` sync parser.
use std::collections::HashMap;

use serde::{Deserialize, Deserializer};
use url::Url;

use super::client::{PixivClient, body_snippet, contains_ascii_ci, validate_bookmarks_next_url};
use super::types::{
    AccessToken, ApiError, BookmarkPage, BookmarkRestrict, PhpSessionId, WebBookmarkTagEntry,
    WebBookmarkTagsPage, deserialize_i64_or_string, deserialize_null_default,
};

const BOOKMARKS_URL: &str = "https://app-api.pixiv.net/v1/user/bookmarks/illust";
const BOOKMARK_DETAIL_URL: &str = "https://app-api.pixiv.net/v2/illust/bookmark/detail";
const BOOKMARK_ADD_URL: &str = "https://app-api.pixiv.net/v2/illust/bookmark/add";
const BOOKMARK_DELETE_URL: &str = "https://app-api.pixiv.net/v1/illust/bookmark/delete";

/// Tag entry returned by `/v2/illust/bookmark/detail`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BookmarkDetailTag {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default)]
    pub is_registered: bool,
}

/// Current bookmark visibility and registered tags for a single illustration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkDetail {
    pub is_bookmarked: bool,
    pub restrict: BookmarkRestrict,
    pub tags: Vec<BookmarkDetailTag>,
}

#[derive(Debug, Deserialize)]
struct BookmarkDetailEnvelope {
    bookmark_detail: RawBookmarkDetail,
}

#[derive(Debug, Deserialize)]
struct RawBookmarkDetail {
    #[serde(default)]
    is_bookmarked: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    restrict: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    tags: Vec<BookmarkDetailTag>,
}

fn format_bookmark_tags_param(tags: &[String]) -> Option<String> {
    let cleaned: Vec<&str> = tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    (!cleaned.is_empty()).then(|| cleaned.join(" "))
}

fn deserialize_string_or_int<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Int(i64),
        Str(String),
    }

    match Raw::deserialize(deserializer)? {
        Raw::Int(value) => Ok(value.to_string()),
        Raw::Str(text) => Ok(text),
    }
}

/// Pixiv's PHP Web Ajax backend serializes an empty `bookmarkTags` map as `[]` instead of `{}`.
fn deserialize_bookmark_tags_map<'de, D>(
    deserializer: D,
) -> Result<HashMap<String, Vec<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawMap {
        Map(HashMap<String, Vec<String>>),
        EmptyList(#[allow(dead_code)] Vec<serde::de::IgnoredAny>),
    }

    match Option::<RawMap>::deserialize(deserializer)? {
        Some(RawMap::Map(map)) => Ok(map),
        Some(RawMap::EmptyList(_)) | None => Ok(HashMap::new()),
    }
}

#[derive(Debug, Deserialize)]
struct WebAjaxEnvelope {
    #[serde(default)]
    error: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    message: String,
    body: Option<WebAjaxBookmarksBody>,
}

#[derive(Debug, Default, Deserialize)]
struct WebAjaxBookmarksBody {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    works: Vec<WebAjaxWork>,
    #[serde(default)]
    total: usize,
    #[serde(
        rename = "bookmarkTags",
        default,
        deserialize_with = "deserialize_bookmark_tags_map"
    )]
    bookmark_tags: HashMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct WebAjaxWork {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    id: i64,
    #[serde(rename = "bookmarkData", default)]
    bookmark_data: Option<WebAjaxBookmarkData>,
}

#[derive(Debug, Deserialize)]
struct WebAjaxBookmarkData {
    #[serde(deserialize_with = "deserialize_string_or_int")]
    id: String,
}

pub fn parse_web_bookmark_tags_page(body: &str) -> Result<WebBookmarkTagsPage, ApiError> {
    let envelope: WebAjaxEnvelope = serde_json::from_str(body).map_err(|error| {
        eprintln!(
            "[pixiview][web-ajax] JSON decode error: {error} body={}",
            body_snippet(body)
        );
        ApiError::Decode
    })?;

    if envelope.error {
        let msg = envelope.message.trim().to_owned();
        if contains_ascii_ci(&msg, "login") || contains_ascii_ci(&msg, "auth") {
            return Err(ApiError::Unauthorized);
        }
        return Err(ApiError::HttpStatus {
            code: 400,
            detail: (!msg.is_empty()).then_some(msg),
        });
    }

    let payload = envelope.body.unwrap_or_default();
    let works_count = payload.works.len();
    let mut entries = Vec::with_capacity(works_count);
    for work in payload.works {
        let tags = work
            .bookmark_data
            .and_then(|data| payload.bookmark_tags.get(&data.id))
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|tag| tag.trim().to_owned())
            .filter(|tag| !tag.is_empty())
            .collect();
        entries.push(WebBookmarkTagEntry {
            illust_id: work.id,
            tags,
        });
    }

    Ok(WebBookmarkTagsPage {
        works_count,
        total: payload.total,
        entries,
    })
}

impl PixivClient {
    /// Fetches a single page of bookmarked illustrations for `user_id` and `restrict`,
    /// or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn bookmarks_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_bookmarks_next_url(raw)?
        } else {
            Url::parse_with_params(
                BOOKMARKS_URL,
                [
                    ("user_id", user_id.to_string()),
                    ("restrict", restrict.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build bookmarks URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches bookmark state, visibility, and currently assigned bookmark tags
    /// (`/v2/illust/bookmark/detail`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn illust_bookmark_detail(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
    ) -> Result<BookmarkDetail, ApiError> {
        let url =
            Url::parse_with_params(BOOKMARK_DETAIL_URL, [("illust_id", illust_id.to_string())])
                .map_err(|_| ApiError::ProtocolViolation("failed to build bookmark detail URL"))?;
        let env: BookmarkDetailEnvelope = self.get_app_api_json(access_token, url).await?;
        let restrict = if env.bookmark_detail.restrict == "private" {
            BookmarkRestrict::Private
        } else {
            BookmarkRestrict::Public
        };
        Ok(BookmarkDetail {
            is_bookmarked: env.bookmark_detail.is_bookmarked,
            restrict,
            tags: env.bookmark_detail.tags,
        })
    }

    /// Adds or updates a bookmark (visibility and optional user bookmark tags)
    /// via `POST /v2/illust/bookmark/add`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport or HTTP failure.
    pub async fn add_bookmark(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
        restrict: BookmarkRestrict,
        tags: &[String],
    ) -> Result<(), ApiError> {
        let mut params = vec![
            ("illust_id", illust_id.to_string()),
            ("restrict", restrict.as_api_str().to_owned()),
        ];
        if let Some(tag_str) = format_bookmark_tags_param(tags) {
            params.push(("tags[]", tag_str));
        }
        self.post_app_api_form(access_token, BOOKMARK_ADD_URL, params)
            .await
    }

    /// Removes a bookmark via `POST /v1/illust/bookmark/delete`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport or HTTP failure.
    pub async fn delete_bookmark(
        &self,
        access_token: &AccessToken,
        illust_id: i64,
    ) -> Result<(), ApiError> {
        let params = vec![("illust_id", illust_id.to_string())];
        self.post_app_api_form(access_token, BOOKMARK_DELETE_URL, params)
            .await
    }

    /// Fetches up to `limit` (100) bookmarked illustrations and their inline user-added `bookmarkTags`
    /// from Pixiv's Web Ajax endpoint using the `PHPSESSID` web cookie.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport failure, expired cookie (`Unauthorized`), rate limit,
    /// HTTP status error, or JSON decode failure.
    pub async fn web_bookmark_tags_page(
        &self,
        php_session_id: &PhpSessionId,
        user_id: i64,
        restrict: BookmarkRestrict,
        offset: usize,
        limit: usize,
    ) -> Result<WebBookmarkTagsPage, ApiError> {
        let rest = match restrict {
            BookmarkRestrict::Public => "show",
            BookmarkRestrict::Private => "hide",
        };
        let base = format!("https://www.pixiv.net/ajax/user/{user_id}/illusts/bookmarks");
        let url = Url::parse_with_params(
            &base,
            [
                ("tag", String::new()),
                ("offset", offset.to_string()),
                ("limit", limit.to_string()),
                ("rest", rest.to_owned()),
                ("lang", "en".to_owned()),
            ],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build web bookmarks URL"))?;

        let referer = format!("https://www.pixiv.net/users/{user_id}/bookmarks/artworks");
        let body = self
            .get_web_ajax_text(Some(php_session_id), url, &referer)
            .await?;
        parse_web_bookmark_tags_page(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BookmarkDetailEnvelope, WebBookmarkTagEntry, format_bookmark_tags_param,
        parse_web_bookmark_tags_page,
    };

    #[test]
    fn formats_bookmark_tags_param_and_deserializes_detail() {
        assert_eq!(format_bookmark_tags_param(&[]), None);
        assert_eq!(
            format_bookmark_tags_param(&["  ".to_owned(), "fav".to_owned(), "sky ".to_owned()]),
            Some("fav sky".to_owned())
        );

        let raw = r#"{
            "bookmark_detail": {
                "is_bookmarked": true,
                "restrict": "private",
                "tags": [
                    { "name": "wallpaper", "is_registered": true },
                    { "name": "風景", "is_registered": false }
                ]
            }
        }"#;
        let parsed: Result<BookmarkDetailEnvelope, _> = serde_json::from_str(raw);
        assert!(parsed.is_ok());
        let Ok(parsed) = parsed else {
            return;
        };
        assert!(parsed.bookmark_detail.is_bookmarked);
        assert_eq!(parsed.bookmark_detail.restrict, "private");
        assert_eq!(parsed.bookmark_detail.tags.len(), 2);
    }

    #[test]
    fn parses_web_ajax_bookmark_tags_object_and_php_empty_array() {
        let with_tags = r#"{
            "error": false,
            "message": "",
            "body": {
                "works": [
                    { "id": "101", "bookmarkData": { "id": "9001", "private": false } },
                    { "id": 102, "bookmarkData": { "id": 9002, "private": false } },
                    { "id": "103", "bookmarkData": null }
                ],
                "total": 20000,
                "bookmarkTags": {
                    "9001": ["wallpaper", "fav-2026"]
                }
            }
        }"#;
        let page = parse_web_bookmark_tags_page(with_tags);
        assert!(page.is_ok());
        let Ok(page) = page else {
            return;
        };
        assert_eq!(page.works_count, 3);
        assert_eq!(page.total, 20_000);
        assert_eq!(
            page.entries,
            vec![
                WebBookmarkTagEntry {
                    illust_id: 101,
                    tags: vec!["wallpaper".to_owned(), "fav-2026".to_owned()],
                },
                WebBookmarkTagEntry {
                    illust_id: 102,
                    tags: Vec::new(),
                },
                WebBookmarkTagEntry {
                    illust_id: 103,
                    tags: Vec::new(),
                },
            ]
        );

        let empty_php_array = r#"{
            "error": false,
            "message": "",
            "body": {
                "works": [
                    { "id": "201", "bookmarkData": { "id": "9999", "private": true } }
                ],
                "total": 1,
                "bookmarkTags": []
            }
        }"#;
        let empty_page = parse_web_bookmark_tags_page(empty_php_array);
        assert!(empty_page.is_ok());
        let Ok(empty_page) = empty_page else {
            return;
        };
        assert_eq!(empty_page.works_count, 1);
        assert_eq!(
            empty_page.entries,
            vec![WebBookmarkTagEntry {
                illust_id: 201,
                tags: Vec::new(),
            }]
        );
    }
}
