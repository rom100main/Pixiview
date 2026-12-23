//! Search page state, autocomplete, trending tags, Pixpedia tag info, and artist follow actions.
mod controls;
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{Context, Window};

pub use self::controls::SearchControls;
use crate::db::UpsertFollowedArtist;
use crate::pixiv::{
    BookmarkPage, BookmarkRestrict, PixivIllust, PixivTag, SearchIllustQuery, TrendingTag,
    UserPreview, WebTagSearchInfo, illust_matches_search_filters, run_on_tokio,
};
use crate::ui::WorkspaceView;
use crate::ui::async_state::{AsyncSlot, PaginatedList};
use crate::ui::components::remote_feed::fetch_with_session_refresh;

const AUTOCOMPLETE_DEBOUNCE: Duration = Duration::from_millis(200);
pub const AUTOCOMPLETE_MAX_VISIBLE: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTab {
    #[default]
    Illustrations,
    Users,
}

#[derive(Default)]
pub struct AutocompleteState {
    pub items: Arc<[PixivTag]>,
    pub open: bool,
    pub index: Option<usize>,
    pub request: AsyncSlot,
}

impl AutocompleteState {
    pub fn step(&mut self, down: bool) -> Option<usize> {
        let visible = self.items.len().min(AUTOCOMPLETE_MAX_VISIBLE);
        let last = visible.checked_sub(1)?;
        let next = match self.index {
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
        self.index = Some(next);
        Some(next)
    }

    pub const fn dismiss(&mut self) -> bool {
        let changed = self.open || self.index.is_some();
        self.open = false;
        self.index = None;
        changed
    }

    pub fn clear(&mut self) {
        self.request.clear();
        self.items = Arc::from([]);
        self.open = false;
        self.index = None;
    }
}

pub struct SearchState {
    pub tab: SearchTab,
    pub query: SearchIllustQuery,
    pub raw_illusts: Vec<PixivIllust>,
    pub illusts: PaginatedList<PixivIllust>,
    pub users: PaginatedList<UserPreview>,
    pub trending: Arc<[TrendingTag]>,
    pub trending_loaded: bool,
    pub trending_req: AsyncSlot,
    pub tag_info: Option<WebTagSearchInfo>,
    pub tag_info_req: AsyncSlot,
    pub autocomplete: AutocompleteState,
    pub followed_overrides: HashMap<i64, bool>,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            tab: SearchTab::Illustrations,
            query: SearchIllustQuery::default(),
            raw_illusts: Vec::new(),
            illusts: PaginatedList::illust_grid(),
            users: PaginatedList::artist_rows(),
            trending: Arc::from([]),
            trending_loaded: false,
            trending_req: AsyncSlot::default(),
            tag_info: None,
            tag_info_req: AsyncSlot::default(),
            autocomplete: AutocompleteState::default(),
            followed_overrides: HashMap::new(),
        }
    }
}

impl SearchState {
    pub fn recompute_visible_illusts(&mut self) {
        let work_type = self.query.work_type;
        let rating = self.query.rating;
        let filtered: Vec<PixivIllust> = self
            .raw_illusts
            .iter()
            .filter(|i| illust_matches_search_filters(i, work_type, rating))
            .cloned()
            .collect();
        self.illusts.items = Arc::from(filtered);
    }

    pub fn sync_lists(&mut self, available_width: f32) {
        self.illusts.sync_illust_grid(available_width);
        self.users.sync_artist_rows(available_width);
    }

    pub fn clear(&mut self) {
        self.raw_illusts.clear();
        self.illusts.clear();
        self.users.clear();
        self.trending = Arc::from([]);
        self.trending_loaded = false;
        self.trending_req.clear();
        self.tag_info = None;
        self.tag_info_req.clear();
        self.autocomplete.clear();
        self.followed_overrides.clear();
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
        if self.search.autocomplete.dismiss() {
            cx.notify();
        }
    }

    pub(in crate::ui) fn schedule_autocomplete(&mut self, term: &str, cx: &mut Context<Self>) {
        let trimmed = term.trim().to_owned();
        if trimmed.is_empty() {
            self.search.autocomplete.clear();
            cx.notify();
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let generation = self.search.autocomplete.request.begin();
        let client = self.client.clone();

        self.search.autocomplete.request.task = Some(cx.spawn(async move |this, cx| {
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
                if !this.search.autocomplete.request.is_current(generation) {
                    return;
                }
                this.search.autocomplete.request.finish_ok();
                if let Ok(tags) = result {
                    this.search.autocomplete.open = !tags.is_empty();
                    this.search.autocomplete.index = None;
                    this.search.autocomplete.items = Arc::from(tags);
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::ui) fn ensure_trending_loaded(&mut self, cx: &mut Context<Self>) {
        if self.search.trending_loaded || self.search.trending_req.is_loading() {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let generation = self.search.trending_req.begin();
        let client = self.client.clone();
        cx.notify();

        self.search.trending_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.trending_tags_illust(&token).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if !this.search.trending_req.is_current(generation) {
                    return;
                }
                this.search.trending_req.finish_ok();
                if let Ok(tags) = result {
                    this.search.trending = Arc::from(tags);
                    this.search.trending_loaded = true;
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
                    if self.search.raw_illusts.is_empty() && !self.search.illusts.is_busy() =>
                {
                    self.run_search_illusts(false, cx);
                }
                SearchTab::Users
                    if self.search.users.items.is_empty() && !self.search.users.is_busy() =>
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
        self.search.autocomplete.dismiss();

        if trimmed.is_empty() {
            self.search.raw_illusts.clear();
            self.search.illusts.items = Arc::from([]);
            self.search.users.items = Arc::from([]);
            self.search.tag_info = None;
            self.ensure_trending_loaded(cx);
            cx.notify();
            return;
        }

        self.load_web_tag_info(&trimmed, cx);
        match self.search.tab {
            SearchTab::Illustrations => {
                self.search.users.items = Arc::from([]);
                self.search.users.next_url = None;
                self.run_search_illusts(false, cx);
            }
            SearchTab::Users => {
                self.search.raw_illusts.clear();
                self.search.illusts.items = Arc::from([]);
                self.search.illusts.next_url = None;
                self.run_search_users(false, cx);
            }
        }
    }

    fn load_web_tag_info(&mut self, word: &str, cx: &Context<Self>) {
        let generation = self.search.tag_info_req.begin();
        self.search.tag_info = None;
        let client = self.client.clone();
        let cookie = self
            .auth
            .session
            .as_ref()
            .and_then(|s| s.php_session_id.clone());
        let word_owned = word.to_owned();

        self.search.tag_info_req.task = Some(cx.spawn(async move |this, cx| {
            let result = client
                .web_search_tag_info(cookie.as_ref(), &word_owned)
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.search.tag_info_req.is_current(generation) {
                    return;
                }
                this.search.tag_info_req.finish_ok();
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
            let Some((generation, cursor)) = self.search.illusts.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            self.search.raw_illusts.clear();
            (self.search.illusts.reset_for_reload(), None)
        };

        let query = self.search.query.clone();
        let client = self.client.clone();
        cx.notify();

        self.search.illusts.request.task = Some(cx.spawn(async move |this, cx| {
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
                if !this.search.illusts.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => this.append_search_illusts_page(page, load_more),
                    Err(error) if error.requires_reauth() => {
                        this.search.illusts.request.finish_ok();
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.search.illusts.request.finish_err(error.to_string());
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
        self.search.illusts.next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.search.illusts.loaded_once = true;
        self.search.illusts.request.finish_ok();
        self.search.recompute_visible_illusts();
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
            let Some((generation, cursor)) = self.search.users.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (self.search.users.reset_for_reload(), None)
        };

        let client = self.client.clone();
        cx.notify();

        self.search.users.request.task = Some(cx.spawn(async move |this, cx| {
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
                if !this.search.users.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => {
                        this.search.users.apply_page(
                            page.user_previews,
                            page.next_url,
                            !load_more,
                            |u| u.user.id,
                        );
                    }
                    Err(error) if error.requires_reauth() => {
                        this.search.users.request.finish_ok();
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.search.users.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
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
        assert_eq!(state.autocomplete.step(true), None);

        let tags: Vec<PixivTag> = (0..12)
            .map(|i| PixivTag {
                name: format!("tag-{i}"),
                translated_name: None,
            })
            .collect();
        state.autocomplete.items = Arc::from(tags);

        assert_eq!(state.autocomplete.step(true), Some(0));
        assert_eq!(state.autocomplete.step(true), Some(1));
        assert_eq!(state.autocomplete.step(false), Some(0));
        assert_eq!(
            state.autocomplete.step(false),
            Some(AUTOCOMPLETE_MAX_VISIBLE - 1)
        );
        assert_eq!(state.autocomplete.step(true), Some(0));
    }
}
