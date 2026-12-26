//! Pure tag-row projection and auto-tagging rules for the right-sidebar favorites editor.
use std::collections::{HashMap, HashSet};

use crate::pixiv::{BookmarkRestrict, PixivIllust};

/// Maximum number of bookmark tags Pixiv allows on a single illustration.
pub const MAX_BOOKMARK_TAGS: usize = 10;

/// Single row rendered inside the right-sidebar tag list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorTagRow {
    Spacer,
    SectionHeader {
        title: &'static str,
        right_label: Option<String>,
    },
    Tag {
        name: String,
        translated_name: Option<String>,
        count: Option<u64>,
        selected: bool,
    },
}

/// Returns `true` when `ch` is a Japanese Hiragana, Katakana, or CJK Ideograph character.
#[must_use]
const fn is_japanese_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{309F}' // Hiragana
            | '\u{30A0}'..='\u{30FF}' // Katakana
            | '\u{31F0}'..='\u{31FF}' // Katakana Phonetic Extensions
            | '\u{FF65}'..='\u{FF9F}' // Halfwidth Katakana
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs (Kanji)
            | '\u{3400}'..='\u{4DBF}' // CJK Unified Ideographs Extension A
            | '\u{3005}' | '\u{3006}' | '\u{3007}' // 々, 〆, 〇
    )
}

/// Returns `true` when `text` contains at least one Japanese character.
#[must_use]
pub fn contains_japanese_char(text: &str) -> bool {
    text.chars().any(is_japanese_char)
}

/// Returns `true` for Pixiv bookmark-count milestone tags like `1000users入り`,
/// `10000users入り`, `オリジナル500users入り`, etc.
#[must_use]
pub fn is_users_bookmark_count_tag(tag: &str) -> bool {
    let lower = tag.trim().to_ascii_lowercase();
    lower.contains("users入り") || lower.contains("user入り")
}

/// Determines the default visibility when bookmarking an illustration:
/// `Private` for R-18 / R-18G (`x_restrict > 0`), `Public` otherwise.
#[must_use]
pub const fn auto_bookmark_restrict(illust: &PixivIllust) -> BookmarkRestrict {
    if illust.x_restrict > 0 {
        BookmarkRestrict::Private
    } else {
        BookmarkRestrict::Public
    }
}

/// Selects automatic bookmark tags for a newly bookmarked illustration:
/// all illustration tags containing Japanese characters, excluding `*users入り` milestone tags,
/// deduplicated and capped at [`MAX_BOOKMARK_TAGS`].
#[must_use]
pub fn select_auto_bookmark_tags(illust: &PixivIllust) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut tags = Vec::new();
    for tag in &illust.tags {
        let trimmed = tag.name.trim();
        if trimmed.is_empty()
            || !contains_japanese_char(trimmed)
            || is_users_bookmark_count_tag(trimmed)
            || !seen.insert(trimmed)
        {
            continue;
        }
        tags.push(trimmed.to_owned());
        if tags.len() >= MAX_BOOKMARK_TAGS {
            break;
        }
    }
    tags
}

fn clean_translation(name: &str, translated: Option<&str>) -> Option<String> {
    translated
        .map(str::trim)
        .filter(|en| !en.is_empty() && !en.eq_ignore_ascii_case(name))
        .map(str::to_owned)
}

fn matches_tag_query(name: &str, translated: Option<&str>, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    name.to_lowercase().contains(query_lower)
        || translated.is_some_and(|en| en.to_lowercase().contains(query_lower))
}

fn collect_translations<'a>(
    illust_tags: &'a [(String, Option<String>)],
    user_tags: &'a [(String, Option<String>, u64)],
) -> HashMap<&'a str, &'a str> {
    let mut translations: HashMap<&'a str, &'a str> = HashMap::new();
    for (name, translated) in illust_tags {
        if let Some(en) = translated
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            translations.entry(name.trim()).or_insert(en);
        }
    }
    for (name, translated, _) in user_tags {
        if let Some(en) = translated
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            translations.entry(name.trim()).or_insert(en);
        }
    }
    translations
}

/// Builds the ordered tag editor list filtered by `query` (case-insensitive substring match on
/// tag name or English translation):
/// 1. Currently selected bookmark tags pinned at the top (with `−`).
/// 2. Empty spacer row + Section 1: remaining illustration tags (with `+`).
/// 3. Empty spacer row + Section 2: remaining user bookmark tags ordered most-to-least (with `+`).
#[must_use]
pub fn build_editor_tag_rows(
    selected: &[String],
    illust_tags: &[(String, Option<String>)],
    user_tags: &[(String, Option<String>, u64)],
    query: &str,
) -> Vec<EditorTagRow> {
    let translations = collect_translations(illust_tags, user_tags);
    let query_lower = query.trim().to_lowercase();

    let mut rows = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    let selected_clean: Vec<&str> = selected
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty() && seen.insert(*name))
        .collect();
    rows.push(EditorTagRow::SectionHeader {
        title: "SELECTED TAGS",
        right_label: Some(format!("{}/{MAX_BOOKMARK_TAGS}", selected_clean.len())),
    });
    for trimmed in selected_clean {
        let translated_name = clean_translation(trimmed, translations.get(trimmed).copied());
        if matches_tag_query(trimmed, translated_name.as_deref(), &query_lower) {
            rows.push(EditorTagRow::Tag {
                name: trimmed.to_owned(),
                translated_name,
                count: None,
                selected: true,
            });
        }
    }

    let remaining_illust: Vec<(&str, Option<String>)> = illust_tags
        .iter()
        .filter_map(|(name, translated)| {
            let trimmed = name.trim();
            if trimmed.is_empty() || !seen.insert(trimmed) {
                return None;
            }
            let en = clean_translation(
                trimmed,
                translated
                    .as_deref()
                    .or_else(|| translations.get(trimmed).copied()),
            );
            matches_tag_query(trimmed, en.as_deref(), &query_lower).then_some((trimmed, en))
        })
        .collect();
    if !remaining_illust.is_empty() {
        rows.push(EditorTagRow::Spacer);
        rows.push(EditorTagRow::SectionHeader {
            title: "ILLUSTRATION TAGS",
            right_label: None,
        });
        for (name, translated_name) in remaining_illust {
            rows.push(EditorTagRow::Tag {
                name: name.to_owned(),
                translated_name,
                count: None,
                selected: false,
            });
        }
    }

    let remaining_user: Vec<(&str, Option<String>, u64)> = user_tags
        .iter()
        .filter_map(|(name, translated, count)| {
            let trimmed = name.trim();
            if trimmed.is_empty() || !seen.insert(trimmed) {
                return None;
            }
            let en = clean_translation(
                trimmed,
                translated
                    .as_deref()
                    .or_else(|| translations.get(trimmed).copied()),
            );
            matches_tag_query(trimmed, en.as_deref(), &query_lower).then_some((trimmed, en, *count))
        })
        .collect();
    if !remaining_user.is_empty() {
        rows.push(EditorTagRow::Spacer);
        rows.push(EditorTagRow::SectionHeader {
            title: "YOUR TAGS",
            right_label: None,
        });
        for (name, translated_name, count) in remaining_user {
            rows.push(EditorTagRow::Tag {
                name: name.to_owned(),
                translated_name,
                count: Some(count),
                selected: false,
            });
        }
    }

    rows
}
