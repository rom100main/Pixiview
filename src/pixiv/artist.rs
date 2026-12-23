//! Pixiv Artist & User APIs: `/v1/user/detail`, `/v1/user/follow/detail`,
//! `/v1/user/follow/{add,delete}`, `/v1/user/following`, `/v1/user/illusts`,
//! `/v1/user/related`, follow state transitions, and validated social links extraction.
use serde::Deserialize;
use url::Url;

use super::client::{PixivClient, validate_app_api_next_url};
use super::types::{
    AccessToken, ApiError, BookmarkPage, BookmarkRestrict, PixivUserProfileImages,
    UserPreviewsPage, deserialize_i64_or_string, deserialize_null_default,
};

const USER_DETAIL_URL: &str = "https://app-api.pixiv.net/v1/user/detail";
const USER_FOLLOW_DETAIL_URL: &str = "https://app-api.pixiv.net/v1/user/follow/detail";
const USER_FOLLOW_ADD_URL: &str = "https://app-api.pixiv.net/v1/user/follow/add";
const USER_FOLLOW_DELETE_URL: &str = "https://app-api.pixiv.net/v1/user/follow/delete";
const USER_FOLLOWING_URL: &str = "https://app-api.pixiv.net/v1/user/following";
const USER_ILLUSTS_URL: &str = "https://app-api.pixiv.net/v1/user/illusts";
const USER_RELATED_URL: &str = "https://app-api.pixiv.net/v1/user/related";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserWorkType {
    Illust,
    Manga,
}

impl UserWorkType {
    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Illust => "illust",
            Self::Manga => "manga",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserDetailUser {
    #[serde(deserialize_with = "deserialize_i64_or_string")]
    pub id: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub account: String,
    #[serde(default)]
    pub profile_image_urls: PixivUserProfileImages,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment: String,
    #[serde(default)]
    pub is_followed: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserProfile {
    #[serde(default)]
    pub webpage: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub twitter_account: String,
    #[serde(default)]
    pub twitter_url: Option<String>,
    #[serde(default)]
    pub pawoo_url: Option<String>,
    #[serde(default)]
    pub background_image_url: Option<String>,
    #[serde(default)]
    pub total_follow_users: i64,
    #[serde(default)]
    pub total_mypixiv_users: i64,
    #[serde(default)]
    pub total_illusts: i64,
    #[serde(default)]
    pub total_manga: i64,
    #[serde(default)]
    pub total_illust_bookmarks_public: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserDetail {
    pub user: UserDetailUser,
    #[serde(default)]
    pub profile: UserProfile,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowState {
    #[default]
    NotFollowed,
    Public,
    Private,
}

impl FollowState {
    #[must_use]
    pub const fn is_followed(self) -> bool {
        !matches!(self, Self::NotFollowed)
    }

    #[must_use]
    pub const fn is_private(self) -> bool {
        matches!(self, Self::Private)
    }

    /// Computes the next follow state when clicking either the main Follow button
    /// (`clicked_private = false`) or the Public/Private visibility toggle (`clicked_private = true`).
    #[must_use]
    pub const fn transition(self, clicked_private: bool) -> Self {
        if clicked_private {
            match self {
                Self::Private => Self::Public,
                Self::NotFollowed | Self::Public => Self::Private,
            }
        } else {
            match self {
                Self::NotFollowed => Self::Public,
                Self::Public | Self::Private => Self::NotFollowed,
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct FollowDetailEnvelope {
    follow_detail: RawFollowDetail,
}

#[derive(Debug, Deserialize)]
struct RawFollowDetail {
    #[serde(default)]
    is_followed: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    restrict: String,
}

impl RawFollowDetail {
    fn into_state(self) -> FollowState {
        if !self.is_followed {
            FollowState::NotFollowed
        } else if self.restrict == "private" {
            FollowState::Private
        } else {
            FollowState::Public
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocialLink {
    pub label: String,
    pub url: String,
}

fn valid_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

/// Extracts safe (`http://`/`https://`) external social links from a Pixiv [`UserProfile`].
#[must_use]
pub fn extract_artist_social_links(profile: &UserProfile) -> Vec<SocialLink> {
    let mut links = Vec::new();
    if let Some(url) = profile.webpage.as_deref().and_then(valid_http_url) {
        links.push(SocialLink {
            label: "Website".to_owned(),
            url,
        });
    }
    if let Some(url) = profile.twitter_url.as_deref().and_then(valid_http_url) {
        let handle = profile.twitter_account.trim();
        let label = if handle.is_empty() {
            "X / Twitter".to_owned()
        } else {
            format!("@{handle}")
        };
        links.push(SocialLink { label, url });
    }
    if let Some(url) = profile.pawoo_url.as_deref().and_then(valid_http_url) {
        links.push(SocialLink {
            label: "Pawoo".to_owned(),
            url,
        });
    }
    links
}

impl PixivClient {
    /// Fetches an artist's profile details (`/v1/user/detail`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn user_detail(
        &self,
        access_token: &AccessToken,
        user_id: i64,
    ) -> Result<UserDetail, ApiError> {
        let url = Url::parse_with_params(
            USER_DETAIL_URL,
            [
                ("filter", "for_android".to_owned()),
                ("user_id", user_id.to_string()),
            ],
        )
        .map_err(|_| ApiError::ProtocolViolation("failed to build user detail URL"))?;
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches whether the signed-in user follows `user_id` publicly or privately
    /// (`/v1/user/follow/detail`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on transport, HTTP, or JSON decode failure.
    pub async fn user_follow_detail(
        &self,
        access_token: &AccessToken,
        user_id: i64,
    ) -> Result<FollowState, ApiError> {
        let url =
            Url::parse_with_params(USER_FOLLOW_DETAIL_URL, [("user_id", user_id.to_string())])
                .map_err(|_| ApiError::ProtocolViolation("failed to build follow detail URL"))?;
        let env: FollowDetailEnvelope = self.get_app_api_json(access_token, url).await?;
        Ok(env.follow_detail.into_state())
    }

    /// Fetches similar artists related to `seed_user_id` (`/v1/user/related`), or follows `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn user_related_page(
        &self,
        access_token: &AccessToken,
        seed_user_id: i64,
        next_url: Option<&str>,
    ) -> Result<UserPreviewsPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                USER_RELATED_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("seed_user_id", seed_user_id.to_string()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build user related URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a single page of users followed by `user_id` (`public` or `private`),
    /// or follows a validated Pixiv `next_url` pagination cursor.
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or JSON decode failure.
    pub async fn user_following_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> Result<UserPreviewsPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                USER_FOLLOWING_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("user_id", user_id.to_string()),
                    ("restrict", restrict.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build following URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a page of an artist's works (`/v1/user/illusts?type=illust|manga`), or follows `next_url`.
    ///
    /// # Errors
    /// Returns [`ApiError`] on URL, transport, HTTP, or JSON decode failure.
    pub async fn user_illusts_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        work_type: UserWorkType,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                USER_ILLUSTS_URL,
                [
                    ("filter", "for_android".to_owned()),
                    ("user_id", user_id.to_string()),
                    ("type", work_type.as_api_str().to_owned()),
                ],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build user illusts URL"))?
        };
        self.get_app_api_json(access_token, url).await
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
    use super::{
        FollowDetailEnvelope, FollowState, SocialLink, UserDetail, UserProfile,
        extract_artist_social_links,
    };
    use crate::pixiv::UserPreviewsPage;

    #[test]
    fn deserializes_user_detail_follow_detail_and_related_artists() {
        let detail_json = r#"{
            "user": {
                "id": 9001,
                "name": "Hana",
                "account": "hana_art",
                "profile_image_urls": { "medium": "https://i.pximg.net/u/9001.jpg" },
                "comment": "Illustrator<br />Commissions closed.",
                "is_followed": true
            },
            "profile": {
                "webpage": "https://hana.example.com",
                "twitter_account": "hana_art",
                "twitter_url": "https://twitter.com/hana_art",
                "pawoo_url": "javascript:alert(1)",
                "background_image_url": "https://i.pximg.net/bg/9001.jpg",
                "total_follow_users": 120,
                "total_mypixiv_users": 5,
                "total_illusts": 88,
                "total_manga": 4,
                "total_illust_bookmarks_public": 340
            }
        }"#;
        let detail: Result<UserDetail, _> = serde_json::from_str(detail_json);
        assert!(detail.is_ok());
        if let Ok(detail) = detail {
            assert_eq!(detail.user.id, 9001);
            assert_eq!(detail.profile.total_illusts, 88);
            assert_eq!(
                extract_artist_social_links(&detail.profile),
                vec![
                    SocialLink {
                        label: "Website".to_owned(),
                        url: "https://hana.example.com/".to_owned(),
                    },
                    SocialLink {
                        label: "@hana_art".to_owned(),
                        url: "https://twitter.com/hana_art".to_owned(),
                    },
                ]
            );
        }

        let follow_json = r#"{"follow_detail":{"is_followed":true,"restrict":"private"}}"#;
        let follow: Result<FollowDetailEnvelope, _> = serde_json::from_str(follow_json);
        assert!(follow.is_ok());
        if let Ok(env) = follow {
            assert_eq!(env.follow_detail.into_state(), FollowState::Private);
        }

        let related_json = r#"{
            "user_previews": [
                {
                    "user": { "id": 77, "name": "Sora", "account": "sora" },
                    "illusts": [],
                    "is_muted": false
                }
            ],
            "next_url": null
        }"#;
        let related: Result<UserPreviewsPage, _> = serde_json::from_str(related_json);
        assert!(related.is_ok());
        if let Ok(page) = related {
            assert_eq!(page.user_previews.len(), 1);
        }

        let empty_profile = UserProfile::default();
        assert_eq!(extract_artist_social_links(&empty_profile), Vec::new());
    }

    #[test]
    fn follow_state_transitions_cover_public_private_and_unfollow() {
        assert_eq!(
            FollowState::NotFollowed.transition(false),
            FollowState::Public
        );
        assert_eq!(
            FollowState::NotFollowed.transition(true),
            FollowState::Private
        );
        assert_eq!(FollowState::Public.transition(true), FollowState::Private);
        assert_eq!(
            FollowState::Public.transition(false),
            FollowState::NotFollowed
        );
        assert_eq!(FollowState::Private.transition(true), FollowState::Public);
        assert_eq!(
            FollowState::Private.transition(false),
            FollowState::NotFollowed
        );
    }
}
