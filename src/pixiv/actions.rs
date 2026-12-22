//! Pixiv App API detail and mutation endpoints (bookmarks, bookmark detail, illust detail).
use serde::Deserialize;
use url::Url;

use super::client::PixivClient;
use super::types::{
    AccessToken, ApiError, BookmarkRestrict, PixivIllust, deserialize_null_default,
};

const ILLUST_DETAIL_URL: &str = "https://app-api.pixiv.net/v1/illust/detail";
const BOOKMARK_DETAIL_URL: &str = "https://app-api.pixiv.net/v2/illust/bookmark/detail";
const BOOKMARK_ADD_URL: &str = "https://app-api.pixiv.net/v2/illust/bookmark/add";
const BOOKMARK_DELETE_URL: &str = "https://app-api.pixiv.net/v1/illust/bookmark/delete";
const USER_FOLLOW_ADD_URL: &str = "https://app-api.pixiv.net/v1/user/follow/add";
const USER_FOLLOW_DELETE_URL: &str = "https://app-api.pixiv.net/v1/user/follow/delete";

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
struct IllustDetailEnvelope {
    illust: PixivIllust,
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

    /// Follows a Pixiv artist (`public` or `private`) via `POST /v1/user/follow/add`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport or HTTP failure.
    pub async fn follow_user(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
    ) -> Result<(), ApiError> {
        self.post_app_api_form(
            access_token,
            USER_FOLLOW_ADD_URL,
            vec![
                ("user_id", user_id.to_string()),
                ("restrict", restrict.as_api_str().to_owned()),
            ],
        )
        .await
    }

    /// Unfollows a Pixiv artist via `POST /v1/user/follow/delete`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport or HTTP failure.
    pub async fn unfollow_user(
        &self,
        access_token: &AccessToken,
        user_id: i64,
    ) -> Result<(), ApiError> {
        self.post_app_api_form(
            access_token,
            USER_FOLLOW_DELETE_URL,
            vec![("user_id", user_id.to_string())],
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::{BookmarkDetailEnvelope, format_bookmark_tags_param};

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
}
