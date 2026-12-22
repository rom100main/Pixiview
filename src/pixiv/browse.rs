//! Pixiv App API browse endpoints: Home discovery, Rankings (14 modes), and Following feed.
use url::Url;

use super::client::PixivClient;
use super::parse::validate_app_api_next_url;
use super::types::{AccessToken, ApiError, BookmarkPage};

const RECOMMENDED_URL: &str = "https://app-api.pixiv.net/v1/illust/recommended";
const RANKING_URL: &str = "https://app-api.pixiv.net/v1/illust/ranking";
const FOLLOW_ILLUSTS_URL: &str = "https://app-api.pixiv.net/v2/illust/follow";

/// Supported Pixiv illustration ranking categories (general + R-18 variants).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RankingMode {
    #[default]
    Day,
    Week,
    Month,
    WeekRookie,
    WeekOriginal,
    DayAi,
    DayMale,
    DayFemale,
    DayR18,
    WeekR18,
    WeekR18g,
    DayR18Ai,
    DayMaleR18,
    DayFemaleR18,
}

impl RankingMode {
    pub const GENERAL: &[Self] = &[
        Self::Day,
        Self::Week,
        Self::Month,
        Self::WeekRookie,
        Self::WeekOriginal,
        Self::DayAi,
        Self::DayMale,
        Self::DayFemale,
    ];

    pub const R18: &[Self] = &[
        Self::DayR18,
        Self::WeekR18,
        Self::WeekR18g,
        Self::DayR18Ai,
        Self::DayMaleR18,
        Self::DayFemaleR18,
    ];

    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::WeekRookie => "week_rookie",
            Self::WeekOriginal => "week_original",
            Self::DayAi => "day_ai",
            Self::DayMale => "day_male",
            Self::DayFemale => "day_female",
            Self::DayR18 => "day_r18",
            Self::WeekR18 => "week_r18",
            Self::WeekR18g => "week_r18g",
            Self::DayR18Ai => "day_r18_ai",
            Self::DayMaleR18 => "day_male_r18",
            Self::DayFemaleR18 => "day_female_r18",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Day => "Daily",
            Self::Week => "Weekly",
            Self::Month => "Monthly",
            Self::WeekRookie => "Rookie",
            Self::WeekOriginal => "Original",
            Self::DayAi => "AI",
            Self::DayMale => "Popular (Male)",
            Self::DayFemale => "Popular (Female)",
            Self::DayR18 => "Daily R-18",
            Self::WeekR18 => "Weekly R-18",
            Self::WeekR18g => "Weekly R-18G",
            Self::DayR18Ai => "AI R-18",
            Self::DayMaleR18 => "Male R-18",
            Self::DayFemaleR18 => "Female R-18",
        }
    }
}

/// Visibility filter for `/v2/illust/follow`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowRestrict {
    #[default]
    All,
    Public,
    Private,
}

impl FollowRestrict {
    pub const ALL: &[Self] = &[Self::All, Self::Public, Self::Private];

    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Public => "public",
            Self::Private => "private",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Public => "Public",
            Self::Private => "Private",
        }
    }
}

impl PixivClient {
    /// Fetches a page of personalized Home Discovery illustrations (`/v1/illust/recommended`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or decode error.
    pub async fn recommended_illusts_page(
        &self,
        access_token: &AccessToken,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(
                RECOMMENDED_URL,
                [("filter", "for_android"), ("include_ranking_label", "true")],
            )
            .map_err(|_| ApiError::ProtocolViolation("failed to build recommended URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a page of Pixiv illustration rankings (`/v1/illust/ranking`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or decode error.
    pub async fn ranking_illusts_page(
        &self,
        access_token: &AccessToken,
        mode: RankingMode,
        date: Option<&str>,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            let mut params = vec![
                ("filter", "for_android".to_owned()),
                ("mode", mode.as_api_str().to_owned()),
            ];
            if let Some(d) = date.filter(|value| !value.trim().is_empty()) {
                params.push(("date", d.trim().to_owned()));
            }
            Url::parse_with_params(RANKING_URL, params)
                .map_err(|_| ApiError::ProtocolViolation("failed to build ranking URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }

    /// Fetches a page of illustrations from followed artists (`/v2/illust/follow`).
    ///
    /// # Errors
    /// Returns [`ApiError`] on invalid `next_url`, transport failure, HTTP error, or decode error.
    pub async fn follow_illusts_page(
        &self,
        access_token: &AccessToken,
        restrict: FollowRestrict,
        next_url: Option<&str>,
    ) -> Result<BookmarkPage, ApiError> {
        let url = if let Some(raw) = next_url {
            validate_app_api_next_url(raw)?
        } else {
            Url::parse_with_params(FOLLOW_ILLUSTS_URL, [("restrict", restrict.as_api_str())])
                .map_err(|_| ApiError::ProtocolViolation("failed to build follow feed URL"))?
        };
        self.get_app_api_json(access_token, url).await
    }
}

#[cfg(test)]
mod tests {
    use super::{FollowRestrict, RankingMode};

    #[test]
    fn ranking_mode_api_strings_cover_all_fourteen_categories() {
        let general: Vec<&str> = RankingMode::GENERAL
            .iter()
            .map(|m| m.as_api_str())
            .collect();
        assert_eq!(
            general,
            vec![
                "day",
                "week",
                "month",
                "week_rookie",
                "week_original",
                "day_ai",
                "day_male",
                "day_female"
            ]
        );
        let r18: Vec<&str> = RankingMode::R18.iter().map(|m| m.as_api_str()).collect();
        assert_eq!(
            r18,
            vec![
                "day_r18",
                "week_r18",
                "week_r18g",
                "day_r18_ai",
                "day_male_r18",
                "day_female_r18"
            ]
        );
        assert_eq!(FollowRestrict::All.as_api_str(), "all");
        assert_eq!(FollowRestrict::Public.as_api_str(), "public");
        assert_eq!(FollowRestrict::Private.as_api_str(), "private");
    }
}
