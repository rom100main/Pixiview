//! Pure Pixiv Search filter enums, date presets, URL composition, and client-side result filters.
use std::time::{SystemTime, UNIX_EPOCH};

use url::Url;

use super::super::types::{ApiError, PixivIllust};

const SEARCH_ILLUST_URL: &str = "https://app-api.pixiv.net/v1/search/illust";
const SEARCH_POPULAR_PREVIEW_URL: &str =
    "https://app-api.pixiv.net/v1/search/popular-preview/illust";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTarget {
    #[default]
    PartialTag,
    ExactTag,
    TitleAndCaption,
}

impl SearchTarget {
    pub const ALL: &'static [Self] = &[Self::PartialTag, Self::ExactTag, Self::TitleAndCaption];

    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::PartialTag => "partial_match_for_tags",
            Self::ExactTag => "exact_match_for_tags",
            Self::TitleAndCaption => "title_and_caption",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PartialTag => "Partial tag",
            Self::ExactTag => "Exact tag",
            Self::TitleAndCaption => "Title & caption",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchWorkType {
    #[default]
    All,
    Illust,
    Manga,
    Ugoira,
}

impl SearchWorkType {
    pub const ALL: &'static [Self] = &[Self::All, Self::Illust, Self::Manga, Self::Ugoira];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All works",
            Self::Illust => "Illustrations",
            Self::Manga => "Manga",
            Self::Ugoira => "Ugoira",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchDateRange {
    #[default]
    AllTime,
    Day1,
    Week1,
    Month1,
    Month6,
    Year1,
    Custom,
}

impl SearchDateRange {
    pub const ALL: &'static [Self] = &[
        Self::AllTime,
        Self::Day1,
        Self::Week1,
        Self::Month1,
        Self::Month6,
        Self::Year1,
        Self::Custom,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AllTime => "All time",
            Self::Day1 => "1 day",
            Self::Week1 => "1 week",
            Self::Month1 => "1 month",
            Self::Month6 => "6 months",
            Self::Year1 => "1 year",
            Self::Custom => "Custom range",
        }
    }

    const fn lookback_days(self) -> Option<i64> {
        match self {
            Self::Day1 => Some(1),
            Self::Week1 => Some(7),
            Self::Month1 => Some(30),
            Self::Month6 => Some(180),
            Self::Year1 => Some(365),
            Self::AllTime | Self::Custom => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchAgeRating {
    #[default]
    Safe,
    All,
    R18,
}

impl SearchAgeRating {
    pub const ALL: &'static [Self] = &[Self::Safe, Self::All, Self::R18];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All ratings",
            Self::Safe => "Safe",
            Self::R18 => "R-18",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PopularityTag {
    #[default]
    Any,
    Users100,
    Users250,
    Users500,
    Users1000,
    Users5000,
    Users7500,
    Users10000,
    Users20000,
    Users30000,
    Users50000,
    Users100000,
}

impl PopularityTag {
    pub const ALL: &'static [Self] = &[
        Self::Any,
        Self::Users100,
        Self::Users250,
        Self::Users500,
        Self::Users1000,
        Self::Users5000,
        Self::Users7500,
        Self::Users10000,
        Self::Users20000,
        Self::Users30000,
        Self::Users50000,
        Self::Users100000,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Any => "Any popularity",
            Self::Users100 => "100+ users",
            Self::Users250 => "250+ users",
            Self::Users500 => "500+ users",
            Self::Users1000 => "1,000+ users",
            Self::Users5000 => "5,000+ users",
            Self::Users7500 => "7,500+ users",
            Self::Users10000 => "10,000+ users",
            Self::Users20000 => "20,000+ users",
            Self::Users30000 => "30,000+ users",
            Self::Users50000 => "50,000+ users",
            Self::Users100000 => "100,000+ users",
        }
    }

    #[must_use]
    pub const fn suffix(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Users100 => Some("100users入り"),
            Self::Users250 => Some("250users入り"),
            Self::Users500 => Some("500users入り"),
            Self::Users1000 => Some("1000users入り"),
            Self::Users5000 => Some("5000users入り"),
            Self::Users7500 => Some("7500users入り"),
            Self::Users10000 => Some("10000users入り"),
            Self::Users20000 => Some("20000users入り"),
            Self::Users30000 => Some("30000users入り"),
            Self::Users50000 => Some("50000users入り"),
            Self::Users100000 => Some("100000users入り"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchSort {
    #[default]
    Popular,
    Newest,
    Oldest,
}

impl SearchSort {
    pub const ALL: &'static [Self] = &[Self::Popular, Self::Newest, Self::Oldest];

    #[must_use]
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Popular => "popular_desc",
            Self::Newest => "date_desc",
            Self::Oldest => "date_asc",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Popular => "Popular",
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchIllustQuery {
    pub word: String,
    pub target: SearchTarget,
    pub work_type: SearchWorkType,
    pub date_range: SearchDateRange,
    pub custom_start: String,
    pub custom_end: String,
    pub rating: SearchAgeRating,
    pub popularity: PopularityTag,
    pub sort: SearchSort,
    pub is_premium: bool,
}

impl SearchIllustQuery {
    /// Returns `true` when Pixiv's non-premium `popular-preview` endpoint is used.
    #[must_use]
    pub const fn uses_popular_preview(&self) -> bool {
        matches!(self.sort, SearchSort::Popular) && !self.is_premium
    }
}

/// Converts days since 1970-01-01 into an ISO-8601 `YYYY-MM-DD` string using
/// Howard Hinnant's proleptic Gregorian algorithm.
#[must_use]
pub fn unix_days_to_ymd(days_since_epoch: i64) -> String {
    let z = days_since_epoch.saturating_add(719_468);
    let era = if z >= 0 {
        z.div_euclid(146_097)
    } else {
        z.saturating_sub(146_096).div_euclid(146_097)
    };
    let doe = z.saturating_sub(era.saturating_mul(146_097));
    let yoe = doe
        .saturating_sub(doe.div_euclid(1460))
        .saturating_add(doe.div_euclid(36_524))
        .saturating_sub(doe.div_euclid(146_096))
        .div_euclid(365);
    let y = yoe.saturating_add(era.saturating_mul(400));
    let doy = doe.saturating_sub(
        yoe.saturating_mul(365)
            .saturating_add(yoe.div_euclid(4))
            .saturating_sub(yoe.div_euclid(100)),
    );
    let mp = doy.saturating_mul(5).saturating_add(2).div_euclid(153);
    let day = doy
        .saturating_sub(mp.saturating_mul(153).saturating_add(2).div_euclid(5))
        .saturating_add(1);
    let month = if mp < 10 {
        mp.saturating_add(3)
    } else {
        mp.saturating_sub(9)
    };
    let year = if month <= 2 { y.saturating_add(1) } else { y };
    format!("{year:04}-{month:02}-{day:02}")
}

#[must_use]
pub fn today_unix_days() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    i64::try_from(secs / 86_400).unwrap_or(0)
}

fn valid_ymd(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split('-');
    let y = parts.next()?;
    let m = parts.next()?;
    let d = parts.next()?;
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let _y: u16 = y.parse().ok()?;
    let m_num: u8 = m.parse().ok()?;
    let d_num: u8 = d.parse().ok()?;
    ((1..=12).contains(&m_num) && (1..=31).contains(&d_num)).then(|| trimmed.to_owned())
}

#[must_use]
pub fn compute_date_bounds(
    range: SearchDateRange,
    today_days: i64,
    custom_start: &str,
    custom_end: &str,
) -> (Option<String>, Option<String>) {
    if let Some(days) = range.lookback_days() {
        return (
            Some(unix_days_to_ymd(today_days.saturating_sub(days))),
            Some(unix_days_to_ymd(today_days)),
        );
    }
    if range == SearchDateRange::Custom {
        return (valid_ymd(custom_start), valid_ymd(custom_end));
    }
    (None, None)
}

#[must_use]
pub fn compose_search_word(query: &SearchIllustQuery) -> String {
    let mut parts: Vec<String> = Vec::new();
    let trimmed = query.word.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_owned());
    }
    if let Some(suffix) = query.popularity.suffix()
        && !trimmed.contains(suffix)
    {
        parts.push(suffix.to_owned());
    }
    if query.rating == SearchAgeRating::R18
        && query.target != SearchTarget::TitleAndCaption
        && !trimmed.to_ascii_lowercase().contains("r-18")
    {
        parts.push("R-18".to_owned());
    }
    parts.join(" ")
}

/// Builds the Pixiv illustration search URL, switching to `/v1/search/popular-preview/illust`
/// for non-premium users when `Popular` sort is active.
///
/// # Errors
/// Returns [`ApiError::ProtocolViolation`] if URL construction fails.
pub fn build_search_illust_url(
    query: &SearchIllustQuery,
    today_days: i64,
) -> Result<Url, ApiError> {
    let base = if query.uses_popular_preview() {
        SEARCH_POPULAR_PREVIEW_URL
    } else {
        SEARCH_ILLUST_URL
    };

    let word = compose_search_word(query);
    let mut params: Vec<(&str, String)> = vec![
        ("filter", "for_android".to_owned()),
        ("include_translated_tag_results", "true".to_owned()),
        ("merge_plain_keyword_results", "true".to_owned()),
        ("word", word),
        ("search_target", query.target.as_api_str().to_owned()),
    ];

    if !query.uses_popular_preview() {
        params.push(("sort", query.sort.as_api_str().to_owned()));
    }

    let (start_date, end_date) = compute_date_bounds(
        query.date_range,
        today_days,
        &query.custom_start,
        &query.custom_end,
    );
    if let Some(start) = start_date {
        params.push(("start_date", start));
    }
    if let Some(end) = end_date {
        params.push(("end_date", end));
    }

    Url::parse_with_params(base, params)
        .map_err(|_| ApiError::ProtocolViolation("failed to build search illust URL"))
}

/// Client-side filter applied to search results for work type and age rating.
#[must_use]
pub fn illust_matches_search_filters(
    illust: &PixivIllust,
    work_type: SearchWorkType,
    rating: SearchAgeRating,
) -> bool {
    let type_ok = match work_type {
        SearchWorkType::All => true,
        SearchWorkType::Illust => illust.illust_type == "illust",
        SearchWorkType::Manga => illust.illust_type == "manga",
        SearchWorkType::Ugoira => illust.illust_type == "ugoira",
    };
    let rating_ok = match rating {
        SearchAgeRating::All => true,
        SearchAgeRating::Safe => illust.x_restrict == 0,
        SearchAgeRating::R18 => illust.x_restrict > 0,
    };
    type_ok && rating_ok
}

#[cfg(test)]
mod tests {
    use super::{
        PopularityTag, SearchAgeRating, SearchDateRange, SearchIllustQuery, SearchSort,
        SearchTarget, SearchWorkType, build_search_illust_url, compose_search_word,
        compute_date_bounds, illust_matches_search_filters, unix_days_to_ymd,
    };
    use crate::pixiv::{PixivIllust, PixivImageUrls, PixivMetaSinglePage, PixivUser};

    fn sample_illust(illust_type: &str, x_restrict: i64) -> PixivIllust {
        PixivIllust {
            id: 1,
            title: String::new(),
            illust_type: illust_type.to_owned(),
            caption: String::new(),
            create_date: String::new(),
            page_count: 1,
            width: 100,
            height: 100,
            sanity_level: 2,
            total_view: 0,
            total_bookmarks: 0,
            is_bookmarked: false,
            visible: true,
            x_restrict,
            illust_ai_type: 1,
            image_urls: PixivImageUrls::default(),
            meta_single_page: PixivMetaSinglePage::default(),
            meta_pages: Vec::new(),
            tools: Vec::new(),
            user: PixivUser::default(),
            tags: Vec::new(),
        }
    }

    #[test]
    fn builds_premium_and_non_premium_popular_urls_with_word_and_date_presets() {
        // 2025-03-15 is 20162 days since 1970-01-01.
        let today = 20_162_i64;
        assert_eq!(unix_days_to_ymd(today), "2025-03-15");

        let mut query = SearchIllustQuery {
            word: "風景".to_owned(),
            target: SearchTarget::ExactTag,
            date_range: SearchDateRange::Week1,
            popularity: PopularityTag::Users1000,
            sort: SearchSort::Popular,
            is_premium: false,
            ..SearchIllustQuery::default()
        };

        assert_eq!(compose_search_word(&query), "風景 1000users入り");
        let preview = build_search_illust_url(&query, today);
        assert!(preview.is_ok());
        if let Ok(url) = preview {
            assert_eq!(url.path(), "/v1/search/popular-preview/illust");
            let pairs: Vec<(String, String)> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert!(pairs.contains(&("word".to_owned(), "風景 1000users入り".to_owned())));
            assert!(pairs.contains(&(
                "search_target".to_owned(),
                "exact_match_for_tags".to_owned()
            )));
            assert!(pairs.contains(&("start_date".to_owned(), "2025-03-08".to_owned())));
            assert!(pairs.contains(&("end_date".to_owned(), "2025-03-15".to_owned())));
            assert!(!pairs.iter().any(|(k, _)| k == "sort"));
        }

        query.is_premium = true;
        let full = build_search_illust_url(&query, today);
        assert!(full.is_ok());
        if let Ok(url) = full {
            assert_eq!(url.path(), "/v1/search/illust");
            assert!(
                url.query_pairs()
                    .any(|(k, v)| k == "sort" && v == "popular_desc")
            );
        }

        assert_eq!(
            compute_date_bounds(SearchDateRange::Custom, today, "2024-01-01", "bad-date"),
            (Some("2024-01-01".to_owned()), None)
        );
    }

    #[test]
    fn filters_work_types_and_age_ratings() {
        assert_eq!(SearchIllustQuery::default().rating, SearchAgeRating::Safe);

        let safe_illust = sample_illust("illust", 0);
        let r18_manga = sample_illust("manga", 1);
        let safe_ugoira = sample_illust("ugoira", 0);

        assert!(illust_matches_search_filters(
            &safe_illust,
            SearchWorkType::Illust,
            SearchAgeRating::Safe
        ));
        assert!(!illust_matches_search_filters(
            &safe_illust,
            SearchWorkType::Manga,
            SearchAgeRating::All
        ));
        assert!(illust_matches_search_filters(
            &r18_manga,
            SearchWorkType::Manga,
            SearchAgeRating::R18
        ));
        assert!(!illust_matches_search_filters(
            &r18_manga,
            SearchWorkType::All,
            SearchAgeRating::Safe
        ));
        assert!(illust_matches_search_filters(
            &safe_ugoira,
            SearchWorkType::Ugoira,
            SearchAgeRating::All
        ));
    }
}
