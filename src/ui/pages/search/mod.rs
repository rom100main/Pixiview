//! Search page state, autocomplete, trending tags, Pixpedia tag info, and artist follow actions.
mod controls;
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{Context, ListAlignment, ListOffset, ListState, Task, Window, px};

pub use self::controls::SearchControls;
use crate::db::UpsertFollowedArtist;
use crate::pixiv::{
    BookmarkPage, BookmarkRestrict, PixivIllust, PixivTag, SearchIllustQuery, TrendingTag,
    UserPreview, UserPreviewsPage, WebTagSearchInfo, illust_matches_search_filters, run_on_tokio,
};
use crate::ui::components::artist_row::artist_row_tile_px;
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count, sync_list_rows};
use crate::ui::{Generation, WorkspaceView};

const AUTOCOMPLETE_DEBOUNCE: Duration = Duration::from_millis(200);
pub const AUTOCOMPLETE_MAX_VISIBLE: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTab {
    #[default]
    Illustrations,
    Users,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoadStatus {
    #[default]
    Idle,
    Loading,
    LoadingMore,
}

impl LoadStatus {
    #[must_use]
    pub const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }

    #[must_use]
    pub const fn is_loading(self) -> bool {
        matches!(self, Self::Loading)
    }

    #[must_use]
    pub const fn is_loading_more(self) -> bool {
        matches!(self, Self::LoadingMore)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrendingStatus {
    #[default]
    Unloaded,
    Loading,
    Loaded,
}

pub struct SearchState {
    pub tab: SearchTab,
    pub query: SearchIllustQuery,
    pub raw_illusts: Vec<PixivIllust>,
    pub visible_illusts: Arc<[PixivIllust]>,
    pub illusts_next_url: Option<String>,
    pub illusts_status: LoadStatus,
    pub illusts_error: Option<String>,
    pub illusts_scroll: ListState,
    pub synced_illust_rows: usize,
    pub last_tile_px: f32,
    pub illusts_generation: Generation,
    pub illusts_task: Option<Task<()>>,

    pub users: Arc<[UserPreview]>,
    pub users_next_url: Option<String>,
    pub users_status: LoadStatus,
    pub users_error: Option<String>,
    pub users_scroll: ListState,
    pub synced_user_rows: usize,
    pub last_artist_tile_px: f32,
    pub users_generation: Generation,
    pub users_task: Option<Task<()>>,

    pub trending: Arc<[TrendingTag]>,
    pub trending_status: TrendingStatus,
    pub trending_task: Option<Task<()>>,

    pub tag_info: Option<WebTagSearchInfo>,
    pub tag_info_generation: Generation,
    pub tag_info_task: Option<Task<()>>,

    pub autocomplete: Arc<[PixivTag]>,
    pub autocomplete_open: bool,
    pub autocomplete_index: Option<usize>,
    pub autocomplete_generation: Generation,
    pub autocomplete_task: Option<Task<()>>,

    pub followed_overrides: HashMap<i64, bool>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            tab: SearchTab::Illustrations,
            query: SearchIllustQuery::default(),
            raw_illusts: Vec::new(),
            visible_illusts: Arc::from([]),
            illusts_next_url: None,
            illusts_status: LoadStatus::Idle,
            illusts_error: None,
            illusts_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_illust_rows: 0,
            last_tile_px: 150.0,
            illusts_generation: Generation::default(),
            illusts_task: None,
            users: Arc::from([]),
            users_next_url: None,
            users_status: LoadStatus::Idle,
            users_error: None,
            users_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_user_rows: 0,
            last_artist_tile_px: 128.0,
            users_generation: Generation::default(),
            users_task: None,
            trending: Arc::from([]),
            trending_status: TrendingStatus::Unloaded,
            trending_task: None,
            tag_info: None,
            tag_info_generation: Generation::default(),
            tag_info_task: None,
            autocomplete: Arc::from([]),
            autocomplete_open: false,
            autocomplete_index: None,
            autocomplete_generation: Generation::default(),
            autocomplete_task: None,
            followed_overrides: HashMap::new(),
        }
    }
}

impl SearchState {
    pub fn step_autocomplete(&mut self, down: bool) -> Option<usize> {
        let visible = self.autocomplete.len().min(AUTOCOMPLETE_MAX_VISIBLE);
        let last = visible.checked_sub(1)?;
        let next = match self.autocomplete_index {
            None if down => 0,
            None => last,
            Some(ix) if down => {
                if ix >= last {
                    0
                } else {
                    ix.saturating_add(1)
                }
            }
            Some(ix) => ix.checked_sub(1).unwrap_or(last),
        };
        self.autocomplete_index = Some(next);
        Some(next)
    }

    pub fn recompute_visible_illusts(&mut self) {
        let work_type = self.query.work_type;
        let rating = self.query.rating;
        let filtered: Vec<PixivIllust> = self
            .raw_illusts
            .iter()
            .filter(|i| illust_matches_search_filters(i, work_type, rating))
            .cloned()
            .collect();
        self.visible_illusts = Arc::from(filtered);
    }

    pub fn sync_lists(&mut self, available_width: f32) {
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.visible_illusts.len());
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;
        sync_list_rows(
            &self.illusts_scroll,
            1,
            &mut self.synced_illust_rows,
            row_count,
            tile_changed,
        );
        if tile_changed {
            self.last_tile_px = tile_px;
        }

        let user_rows = self.users.len();
        let artist_tile = artist_row_tile_px(available_width);
        let artist_tile_changed = (artist_tile - self.last_artist_tile_px).abs() >= 0.5;
        sync_list_rows(
            &self.users_scroll,
            1,
            &mut self.synced_user_rows,
            user_rows,
            artist_tile_changed,
        );
        if artist_tile_changed {
            self.last_artist_tile_px = artist_tile;
        }
    }

    pub fn clear(&mut self) {
        self.illusts_task = None;
        self.users_task = None;
        self.trending_task = None;
        self.tag_info_task = None;
        self.autocomplete_task = None;
        self.illusts_generation.advance();
        self.users_generation.advance();
        self.tag_info_generation.advance();
        self.autocomplete_generation.advance();
        self.raw_illusts.clear();
        self.visible_illusts = Arc::from([]);
        self.illusts_next_url = None;
        self.illusts_status = LoadStatus::Idle;
        self.illusts_error = None;
        self.users = Arc::from([]);
        self.users_next_url = None;
        self.users_status = LoadStatus::Idle;
        self.users_error = None;
        self.trending = Arc::from([]);
        self.trending_status = TrendingStatus::Unloaded;
        self.tag_info = None;
        self.autocomplete = Arc::from([]);
        self.autocomplete_open = false;
        self.autocomplete_index = None;
        self.followed_overrides.clear();
        sync_list_rows(
            &self.illusts_scroll,
            1,
            &mut self.synced_illust_rows,
            0,
            false,
        );
        sync_list_rows(&self.users_scroll, 1, &mut self.synced_user_rows, 0, false);
    }
}

impl WorkspaceView {
    pub(in crate::ui) fn sync_search_lists(&mut self, window: &Window) {
        let width = Self::central_available_width(window);
        self.search.sync_lists(width);
    }

    /// Returns the effective followed state for `user_id` considering local optimistic overrides
    /// and the synced `followed_artists` list.
    #[must_use]
    pub fn is_artist_followed(&self, user_id: i64, api_hint: bool) -> bool {
        if let Some(&overridden) = self.search.followed_overrides.get(&user_id) {
            return overridden;
        }
        api_hint
            || self
                .browse
                .followed_artists
                .iter()
                .any(|artist| artist.user_id == user_id)
    }

    /// Opens the Search page (`Illustrations` tab) for `term` from any clickable tag chip.
    pub fn open_search_tag(&mut self, term: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.tab = SearchTab::Illustrations;
        self.open_search_query(term, window, cx);
    }

    pub(in crate::ui) fn dismiss_autocomplete(&mut self, cx: &mut Context<Self>) {
        if self.search.autocomplete_open || self.search.autocomplete_index.is_some() {
            self.search.autocomplete_open = false;
            self.search.autocomplete_index = None;
            cx.notify();
        }
    }

    pub(in crate::ui) fn schedule_autocomplete(&mut self, term: &str, cx: &mut Context<Self>) {
        let trimmed = term.trim().to_owned();
        if trimmed.is_empty() {
            self.search.autocomplete = Arc::from([]);
            self.search.autocomplete_open = false;
            self.search.autocomplete_index = None;
            self.search.autocomplete_task = None;
            cx.notify();
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let generation = self.search.autocomplete_generation.bump();
        let client = self.client.clone();

        self.search.autocomplete_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOCOMPLETE_DEBOUNCE).await;
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let word = trimmed.clone();
                async move { client.search_autocomplete(&token, &word).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.search.autocomplete_generation != generation {
                    return;
                }
                if let Ok(tags) = result {
                    this.search.autocomplete_open = !tags.is_empty();
                    this.search.autocomplete_index = None;
                    this.search.autocomplete = Arc::from(tags);
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::ui) fn ensure_trending_loaded(&mut self, cx: &mut Context<Self>) {
        if self.search.trending_status != TrendingStatus::Unloaded {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        self.search.trending_status = TrendingStatus::Loading;
        let client = self.client.clone();
        cx.notify();

        self.search.trending_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.trending_tags_illust(&token).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                match result {
                    Ok(tags) => {
                        this.search.trending = Arc::from(tags);
                        this.search.trending_status = TrendingStatus::Loaded;
                    }
                    Err(_) => {
                        this.search.trending_status = TrendingStatus::Unloaded;
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn set_search_tab(&mut self, tab: SearchTab, cx: &mut Context<Self>) {
        if self.search.tab == tab {
            return;
        }
        self.search.tab = tab;
        if !self.search.query.word.trim().is_empty() {
            match tab {
                SearchTab::Illustrations
                    if self.search.raw_illusts.is_empty()
                        && self.search.illusts_status.is_idle() =>
                {
                    self.run_search_illusts(false, cx);
                }
                SearchTab::Users
                    if self.search.users.is_empty() && self.search.users_status.is_idle() =>
                {
                    self.run_search_users(false, cx);
                }
                SearchTab::Illustrations | SearchTab::Users => {}
            }
        }
        cx.notify();
    }

    pub(in crate::ui) fn execute_current_search(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.nav.global_query.trim().to_owned();
        self.search.query.word.clone_from(&trimmed);
        self.search.query.is_premium = self
            .auth
            .session
            .as_ref()
            .is_some_and(|s| s.user.is_premium);
        self.search.autocomplete_open = false;
        self.search.autocomplete_index = None;

        if trimmed.is_empty() {
            self.search.raw_illusts.clear();
            self.search.visible_illusts = Arc::from([]);
            self.search.users = Arc::from([]);
            self.search.tag_info = None;
            self.ensure_trending_loaded(cx);
            cx.notify();
            return;
        }

        self.load_web_tag_info(&trimmed, cx);
        match self.search.tab {
            SearchTab::Illustrations => {
                self.search.users = Arc::from([]);
                self.search.users_next_url = None;
                self.run_search_illusts(false, cx);
            }
            SearchTab::Users => {
                self.search.raw_illusts.clear();
                self.search.visible_illusts = Arc::from([]);
                self.search.illusts_next_url = None;
                self.run_search_users(false, cx);
            }
        }
    }

    fn load_web_tag_info(&mut self, word: &str, cx: &Context<Self>) {
        let generation = self.search.tag_info_generation.bump();
        self.search.tag_info = None;
        let client = self.client.clone();
        let cookie = self
            .auth
            .session
            .as_ref()
            .and_then(|s| s.php_session_id.clone());
        let word_owned = word.to_owned();

        self.search.tag_info_task = Some(cx.spawn(async move |this, cx| {
            let result = client
                .web_search_tag_info(cookie.as_ref(), &word_owned)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.search.tag_info_generation != generation {
                    return;
                }
                if let Ok(info) = result {
                    this.search.tag_info = Some(info);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn run_search_illusts(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        if self.search.query.word.trim().is_empty() {
            return;
        }
        self.search.query.is_premium = session.user.is_premium;

        let (generation, next_url) = if load_more {
            if !self.search.illusts_status.is_idle() {
                return;
            }
            let Some(cursor) = self.search.illusts_next_url.clone() else {
                return;
            };
            self.search.illusts_status = LoadStatus::LoadingMore;
            (self.search.illusts_generation, Some(cursor))
        } else {
            self.search.raw_illusts.clear();
            self.search.visible_illusts = Arc::from([]);
            self.search.illusts_next_url = None;
            self.search.illusts_status = LoadStatus::Loading;
            self.search.illusts_error = None;
            sync_list_rows(
                &self.search.illusts_scroll,
                1,
                &mut self.search.synced_illust_rows,
                0,
                false,
            );
            self.search.illusts_scroll.scroll_to(ListOffset::default());
            (self.search.illusts_generation.bump(), None)
        };

        let query = self.search.query.clone();
        let client = self.client.clone();
        cx.notify();

        self.search.illusts_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let q = query.clone();
                let cursor = next_url.clone();
                async move {
                    client
                        .search_illusts_page(&token, &q, cursor.as_deref())
                        .await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.search.illusts_generation != generation {
                    return;
                }
                this.search.illusts_status = LoadStatus::Idle;
                match result {
                    Ok(page) => this.append_search_illusts_page(page, load_more),
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.search.illusts_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn append_search_illusts_page(&mut self, page: BookmarkPage, load_more: bool) {
        if !load_more {
            self.search.raw_illusts.clear();
        }
        let mut seen: HashSet<i64> = self.search.raw_illusts.iter().map(|i| i.id).collect();
        for illust in page.illusts {
            if seen.insert(illust.id) {
                self.search.raw_illusts.push(illust);
            }
        }
        self.search.illusts_next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.search.recompute_visible_illusts();
        self.search.illusts_error = None;
    }

    pub(super) fn run_search_users(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let word = self.search.query.word.trim().to_owned();
        if word.is_empty() {
            return;
        }

        let (generation, next_url) = if load_more {
            if !self.search.users_status.is_idle() {
                return;
            }
            let Some(cursor) = self.search.users_next_url.clone() else {
                return;
            };
            self.search.users_status = LoadStatus::LoadingMore;
            (self.search.users_generation, Some(cursor))
        } else {
            self.search.users = Arc::from([]);
            self.search.users_next_url = None;
            self.search.users_status = LoadStatus::Loading;
            self.search.users_error = None;
            sync_list_rows(
                &self.search.users_scroll,
                1,
                &mut self.search.synced_user_rows,
                0,
                false,
            );
            self.search.users_scroll.scroll_to(ListOffset::default());
            (self.search.users_generation.bump(), None)
        };

        let client = self.client.clone();
        cx.notify();

        self.search.users_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let w = word.clone();
                let cursor = next_url.clone();
                async move {
                    client
                        .search_users_page(&token, &w, cursor.as_deref())
                        .await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.search.users_generation != generation {
                    return;
                }
                this.search.users_status = LoadStatus::Idle;
                match result {
                    Ok(page) => this.append_search_users_page(page, load_more),
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.search.users_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn append_search_users_page(&mut self, page: UserPreviewsPage, load_more: bool) {
        let mut combined: Vec<UserPreview> = if load_more {
            self.search.users.to_vec()
        } else {
            Vec::with_capacity(page.user_previews.len())
        };
        let mut seen: HashSet<i64> = combined.iter().map(|u| u.user.id).collect();
        for preview in page.user_previews {
            if seen.insert(preview.user.id) {
                combined.push(preview);
            }
        }
        self.search.users = Arc::from(combined);
        self.search.users_next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.search.users_error = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_follow_artist(
        &mut self,
        user_id: i64,
        name: String,
        account: String,
        profile_image_url: Option<String>,
        follow: bool,
        restrict: BookmarkRestrict,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        self.search.followed_overrides.insert(user_id, follow);
        let client = self.client.clone();
        let store = self.store.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move {
                    if follow {
                        client.follow_user(&token, user_id, restrict).await
                    } else {
                        client.unfollow_user(&token, user_id).await
                    }
                }
            })
            .await;

            if result.is_ok() {
                let _ = run_on_tokio(async move {
                    if follow {
                        let row = UpsertFollowedArtist {
                            user_id,
                            name,
                            account,
                            profile_image_url,
                            private: restrict.is_private(),
                            follow_order: 0,
                        };
                        let _ = store.upsert_followed_artist(&row).await;
                    } else {
                        let _ = store.delete_followed_artist(user_id).await;
                    }
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                match result {
                    Ok(()) => this.schedule_index_reload(cx),
                    Err(error) if error.requires_reauth() => {
                        this.search.followed_overrides.insert(user_id, !follow);
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(_) => {
                        this.search.followed_overrides.insert(user_id, !follow);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{AUTOCOMPLETE_MAX_VISIBLE, SearchState};
    use crate::pixiv::PixivTag;

    #[test]
    fn step_autocomplete_wraps_within_visible_suggestions() {
        let mut state = SearchState::default();
        assert_eq!(state.step_autocomplete(true), None);

        let tags: Vec<PixivTag> = (0..12)
            .map(|i| PixivTag {
                name: format!("tag-{i}"),
                translated_name: None,
            })
            .collect();
        state.autocomplete = Arc::from(tags);

        assert_eq!(state.step_autocomplete(true), Some(0));
        assert_eq!(state.step_autocomplete(true), Some(1));
        assert_eq!(state.step_autocomplete(false), Some(0));
        assert_eq!(
            state.step_autocomplete(false),
            Some(AUTOCOMPLETE_MAX_VISIBLE - 1)
        );
        assert_eq!(state.step_autocomplete(true), Some(0));
    }
}
