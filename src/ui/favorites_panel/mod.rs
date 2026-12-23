//! Right sidebar ("last favorites edit panel") for rapid bookmark & tag curation.
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::{Context, Task, UniformListScrollHandle, Window};

use crate::pixiv::{BookmarkRestrict, PixivIllust, run_on_tokio};
use crate::sync::illust_to_upsert;
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::{Generation, WorkspaceView};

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

/// State of the right-hand favorites tag editor panel.
pub struct BookmarkEditorState {
    pub illust: Option<PixivIllust>,
    pub is_bookmarked: bool,
    pub restrict: BookmarkRestrict,
    pub selected_tags: Vec<String>,
    pub tag_query: String,
    pub user_tags: Arc<[(String, Option<String>, u64)]>,
    pub rows: Arc<[EditorTagRow]>,
    pub loading: bool,
    pub saving: bool,
    pub error: Option<String>,
    pub load_generation: Generation,
    pub save_generation: Generation,
    pub load_task: Option<Task<()>>,
    pub save_task: Option<Task<()>>,
    pub scroll: UniformListScrollHandle,
}

impl Default for BookmarkEditorState {
    fn default() -> Self {
        Self {
            illust: None,
            is_bookmarked: false,
            restrict: BookmarkRestrict::Public,
            selected_tags: Vec::new(),
            tag_query: String::new(),
            user_tags: Arc::from([]),
            rows: Arc::from([]),
            loading: false,
            saving: false,
            error: None,
            load_generation: Generation::default(),
            save_generation: Generation::default(),
            load_task: None,
            save_task: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl BookmarkEditorState {
    pub fn rebuild_rows(&mut self) {
        let illust_tags: Vec<(String, Option<String>)> = self.illust.as_ref().map_or_default(|i| {
            i.tags
                .iter()
                .map(|t| (t.name.clone(), t.translated_name.clone()))
                .collect()
        });
        self.rows = Arc::from(build_editor_tag_rows(
            &self.selected_tags,
            &illust_tags,
            &self.user_tags,
            &self.tag_query,
        ));
    }

    pub fn clear(&mut self) {
        self.load_task = None;
        self.save_task = None;
        self.load_generation.advance();
        self.save_generation.advance();
        self.illust = None;
        self.is_bookmarked = false;
        self.selected_tags.clear();
        self.tag_query.clear();
        self.rows = Arc::from([]);
        self.loading = false;
        self.saving = false;
        self.error = None;
    }
}

impl WorkspaceView {
    /// Returns the effective bookmarked state for `illust_id`, checking the active editor
    /// first so immediate favorites/removals reflect right away.
    #[must_use]
    pub fn is_illust_bookmarked(&self, illust_id: i64, api_hint: bool) -> bool {
        if self.editor.illust.as_ref().map(|i| i.id) == Some(illust_id) {
            return self.editor.is_bookmarked;
        }
        api_hint
    }

    pub(super) fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        if let Some(detail) = &self.detail.illust
            && detail.id == illust_id
        {
            return Some(detail.clone());
        }
        for slice in [
            &self.feeds.home.illusts,
            &self.feeds.rankings.illusts,
            &self.feeds.feed.illusts,
            &self.search.visible_illusts,
            &self.detail.related,
            &self.artist.illusts.illusts,
            &self.artist.manga.illusts,
            &self.artist.bookmarks.illusts,
        ] {
            if let Some(found) = slice.iter().find(|i| i.id == illust_id) {
                return Some(found.clone());
            }
        }
        None
    }

    pub(super) fn set_remote_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) {
        if let Some(detail) = &mut self.detail.illust
            && detail.id == illust_id
        {
            detail.is_bookmarked = bookmarked;
        }
        for feed in [
            &mut self.feeds.home,
            &mut self.feeds.rankings,
            &mut self.feeds.feed,
            &mut self.artist.illusts,
            &mut self.artist.manga,
            &mut self.artist.bookmarks,
        ] {
            if feed.illusts.iter().any(|i| i.id == illust_id) {
                let mut updated = feed.illusts.to_vec();
                for item in &mut updated {
                    if item.id == illust_id {
                        item.is_bookmarked = bookmarked;
                    }
                }
                feed.illusts = Arc::from(updated);
            }
        }
        if self.detail.related.iter().any(|i| i.id == illust_id) {
            let mut updated = self.detail.related.to_vec();
            for item in &mut updated {
                if item.id == illust_id {
                    item.is_bookmarked = bookmarked;
                }
            }
            self.detail.related = Arc::from(updated);
        }
        if self.search.raw_illusts.iter().any(|i| i.id == illust_id) {
            for item in &mut self.search.raw_illusts {
                if item.id == illust_id {
                    item.is_bookmarked = bookmarked;
                }
            }
            self.search.recompute_visible_illusts();
        }
    }

    /// Opens an illustration in the right-hand favorites editor and hydrates its bookmark tags.
    pub(super) fn open_bookmark_editor_by_id(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        let cached = self.find_cached_illust(illust_id);
        self.load_bookmark_editor(illust_id, cached, false, cx);
    }

    /// Handles clicking the heart button on a card: if unbookmarked, adds the bookmark first
    /// and opens it in the right sidebar; if already bookmarked, opens it directly in the editor.
    pub(super) fn on_card_favorite_clicked(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        let cached = self.find_cached_illust(illust_id);
        let needs_add = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
        if needs_add {
            self.set_remote_bookmarked_flag(illust_id, true);
        }
        self.load_bookmark_editor(illust_id, cached, needs_add, cx);
    }

    fn load_bookmark_editor(
        &mut self,
        illust_id: i64,
        cached: Option<PixivIllust>,
        add_if_unbookmarked: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        self.editor.illust = None;
        self.editor.is_bookmarked = false;
        self.editor.restrict = BookmarkRestrict::Public;
        self.editor.selected_tags.clear();
        self.editor.rows = Arc::from([]);
        self.editor.loading = true;
        self.editor.error = None;
        let generation = self.editor.load_generation.bump();
        let client = self.client.clone();
        let store = self.store.clone();
        cx.notify();

        self.editor.load_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cached = cached.clone();
                async move {
                    if add_if_unbookmarked {
                        client
                            .add_bookmark(&token, illust_id, BookmarkRestrict::Public, &[])
                            .await?;
                    }
                    let illust = if let Some(existing) = cached {
                        existing
                    } else {
                        client.illust_detail(&token, illust_id).await?
                    };
                    let detail = client.illust_bookmark_detail(&token, illust_id).await?;
                    Ok((illust, detail))
                }
            })
            .await;

            // Write newly bookmarked artwork into Turso so local Bookmarks stays in sync.
            if add_if_unbookmarked && let Ok((ref illust, ref detail)) = result {
                let illust_clone = illust.clone();
                let is_priv = detail.restrict.is_private();
                let store_clone = store.clone();
                let _ = run_on_tokio(async move {
                    let order = store_clone
                        .max_bookmark_order()
                        .await
                        .unwrap_or(0)
                        .saturating_add(64);
                    let upsert = illust_to_upsert(illust_clone, is_priv, order);
                    let _ = store_clone.upsert_bookmarks(&[upsert]).await;
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.editor.load_generation != generation {
                    return;
                }
                this.editor.loading = false;
                match result {
                    Ok((mut illust, detail)) => {
                        illust.is_bookmarked = detail.is_bookmarked;
                        this.set_remote_bookmarked_flag(illust.id, detail.is_bookmarked);
                        this.editor.is_bookmarked = detail.is_bookmarked;
                        this.editor.restrict = detail.restrict;
                        this.editor.selected_tags = detail
                            .tags
                            .into_iter()
                            .filter(|t| t.is_registered)
                            .map(|t| t.name)
                            .collect();
                        this.editor.illust = Some(illust);
                        this.editor.error = None;
                        this.editor.rebuild_rows();
                        if add_if_unbookmarked {
                            this.schedule_index_reload(cx);
                        }
                    }
                    Err(error) if error.requires_reauth() => {
                        if add_if_unbookmarked {
                            this.set_remote_bookmarked_flag(illust_id, false);
                        }
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        if add_if_unbookmarked {
                            this.set_remote_bookmarked_flag(illust_id, false);
                        }
                        this.editor.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn submit_editor_tag_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.illust.is_none() {
            return;
        }
        let trimmed = self.editor.tag_query.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let already_selected = self
            .editor
            .selected_tags
            .iter()
            .any(|existing| existing == &trimmed);
        if !already_selected && self.editor.selected_tags.len() >= MAX_BOOKMARK_TAGS {
            return;
        }
        if !already_selected {
            self.editor.selected_tags.insert(0, trimmed);
            self.editor.is_bookmarked = true;
        }
        self.editor.tag_query.clear();
        self.editor_tag_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.editor.rebuild_rows();
        if already_selected {
            cx.notify();
        } else {
            self.persist_editor_bookmark(cx);
        }
    }

    pub(super) fn toggle_editor_tag(&mut self, tag_name: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self
            .editor
            .selected_tags
            .iter()
            .position(|existing| existing == tag_name)
        {
            self.editor.selected_tags.remove(pos);
        } else {
            if self.editor.selected_tags.len() >= MAX_BOOKMARK_TAGS {
                return;
            }
            // Move newly added tag straight to the top of the list.
            self.editor.selected_tags.insert(0, tag_name.to_owned());
        }
        self.editor.is_bookmarked = true;
        self.editor.rebuild_rows();
        self.persist_editor_bookmark(cx);
    }

    pub(super) fn toggle_editor_visibility(&mut self, cx: &mut Context<Self>) {
        self.editor.restrict = match self.editor.restrict {
            BookmarkRestrict::Public => BookmarkRestrict::Private,
            BookmarkRestrict::Private => BookmarkRestrict::Public,
        };
        self.editor.is_bookmarked = true;
        self.persist_editor_bookmark(cx);
    }

    pub(super) fn remove_editor_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(illust) = self.editor.illust.clone() else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let illust_id = illust.id;
        self.editor.is_bookmarked = false;
        self.editor.selected_tags.clear();
        self.editor.rebuild_rows();
        self.editor.saving = true;
        self.editor.error = None;
        self.set_remote_bookmarked_flag(illust_id, false);
        let generation = self.editor.save_generation.bump();
        let client = self.client.clone();
        let store = self.store.clone();
        cx.notify();

        self.editor.save_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.delete_bookmark(&token, illust_id).await }
            })
            .await;

            if result.is_ok() {
                let _ = run_on_tokio(async move {
                    let _ = store.delete_bookmark(illust_id).await;
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.editor.save_generation != generation {
                    return;
                }
                this.editor.saving = false;
                match result {
                    Ok(()) => this.schedule_index_reload(cx),
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => this.editor.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn persist_editor_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(illust) = self.editor.illust.clone() else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let illust_id = illust.id;
        let restrict = self.editor.restrict;
        let tags = self.editor.selected_tags.clone();
        self.editor.saving = true;
        self.editor.error = None;
        self.set_remote_bookmarked_flag(illust_id, true);
        let generation = self.editor.save_generation.bump();
        let client = self.client.clone();
        let store = self.store.clone();
        cx.notify();

        self.editor.save_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let tags = tags.clone();
                async move {
                    client
                        .add_bookmark(&token, illust_id, restrict, &tags)
                        .await
                }
            })
            .await;

            if result.is_ok() {
                let illust_clone = illust.clone();
                let tags_clone = tags.clone();
                let is_priv = restrict.is_private();
                let _ = run_on_tokio(async move {
                    let existing = store
                        .existing_illust_ids(is_priv)
                        .await
                        .unwrap_or_default()
                        .contains(&illust_id);
                    if existing {
                        let _ = store.set_bookmark_visibility(illust_id, is_priv).await;
                    } else {
                        let order = store
                            .max_bookmark_order()
                            .await
                            .unwrap_or(0)
                            .saturating_add(64);
                        let upsert = illust_to_upsert(illust_clone, is_priv, order);
                        let _ = store.upsert_bookmarks(&[upsert]).await;
                    }
                    let _ = store
                        .upsert_user_bookmark_tags_batch(&[(illust_id, tags_clone)])
                        .await;
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.editor.save_generation != generation {
                    return;
                }
                this.editor.saving = false;
                match result {
                    Ok(()) => this.schedule_index_reload(cx),
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => this.editor.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{EditorTagRow, build_editor_tag_rows};

    #[test]
    fn selected_tags_pin_to_top_and_deduplicate_across_sections() {
        let selected = vec!["fav".to_owned(), "風景".to_owned()];
        let illust_tags = vec![
            ("風景".to_owned(), Some("scenery".to_owned())),
            ("空".to_owned(), Some("sky".to_owned())),
        ];
        let user_tags = vec![
            ("fav".to_owned(), None, 50),
            ("空".to_owned(), Some("sky".to_owned()), 20),
            ("wallpaper".to_owned(), Some("wallpaper".to_owned()), 10),
        ];

        let rows = build_editor_tag_rows(&selected, &illust_tags, &user_tags, "");
        assert_eq!(
            rows,
            vec![
                EditorTagRow::SectionHeader {
                    title: "SELECTED TAGS",
                    right_label: Some("2/10".to_owned()),
                },
                EditorTagRow::Tag {
                    name: "fav".to_owned(),
                    translated_name: None,
                    count: None,
                    selected: true,
                },
                EditorTagRow::Tag {
                    name: "風景".to_owned(),
                    translated_name: Some("scenery".to_owned()),
                    count: None,
                    selected: true,
                },
                EditorTagRow::Spacer,
                EditorTagRow::SectionHeader {
                    title: "ILLUSTRATION TAGS",
                    right_label: None,
                },
                EditorTagRow::Tag {
                    name: "空".to_owned(),
                    translated_name: Some("sky".to_owned()),
                    count: None,
                    selected: false,
                },
                EditorTagRow::Spacer,
                EditorTagRow::SectionHeader {
                    title: "YOUR TAGS",
                    right_label: None,
                },
                EditorTagRow::Tag {
                    name: "wallpaper".to_owned(),
                    translated_name: None,
                    count: Some(10),
                    selected: false,
                },
            ]
        );
    }

    #[test]
    fn filtering_editor_tag_rows_matches_name_and_translation_and_keeps_total_count() {
        let selected = vec!["fav".to_owned(), "風景".to_owned()];
        let illust_tags = vec![
            ("風景".to_owned(), Some("scenery".to_owned())),
            ("空".to_owned(), Some("sky".to_owned())),
        ];
        let user_tags = vec![
            ("fav".to_owned(), None, 50),
            ("skyline".to_owned(), None, 12),
            ("wallpaper".to_owned(), None, 10),
        ];

        let rows = build_editor_tag_rows(&selected, &illust_tags, &user_tags, "SKY");
        assert_eq!(
            rows,
            vec![
                EditorTagRow::SectionHeader {
                    title: "SELECTED TAGS",
                    right_label: Some("2/10".to_owned()),
                },
                EditorTagRow::Spacer,
                EditorTagRow::SectionHeader {
                    title: "ILLUSTRATION TAGS",
                    right_label: None,
                },
                EditorTagRow::Tag {
                    name: "空".to_owned(),
                    translated_name: Some("sky".to_owned()),
                    count: None,
                    selected: false,
                },
                EditorTagRow::Spacer,
                EditorTagRow::SectionHeader {
                    title: "YOUR TAGS",
                    right_label: None,
                },
                EditorTagRow::Tag {
                    name: "skyline".to_owned(),
                    translated_name: None,
                    count: Some(12),
                    selected: false,
                },
            ]
        );
    }
}
