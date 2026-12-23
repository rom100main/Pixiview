//! Search page GPUI entity: trending tags, Pixpedia tag info, illustration/user search,
//! and filter controls.
mod controls;
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{Context, Entity, EventEmitter, Subscription, Window};

pub use self::controls::SearchControls;
use crate::pixiv::{
    BookmarkPage, PixivIllust, PixivTag, SearchIllustQuery, TrendingTag, UserPreview,
    WebTagSearchInfo, illust_matches_search_filters,
};
use crate::ui::async_state::{AsyncSlot, PaginatedList};
use crate::ui::components::artist_row::ArtistRowActions;
use crate::ui::components::illust_card::CardActions;
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::events::{AppEvent, NavEvent};
use crate::ui::keyboard::ContentLayout;
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;
use crate::ui::projection::GRID_COLUMNS;
use crate::ui::services::AppServices;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTab {
    #[default]
    Illustrations,
    Users,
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
    pub fallback_tags: Arc<[PixivTag]>,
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
            fallback_tags: Arc::from([]),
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
        self.fallback_tags = Arc::from([]);
    }
}

/// Standalone GPUI entity managing Pixiv illustration & artist search.
pub struct SearchView {
    pub(super) services: Entity<AppServices>,
    pub(super) state: SearchState,
    pub(super) controls: SearchControls,
    pub(super) focused_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavEvent> for SearchView {}

impl SearchView {
    pub(super) const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, illust_id, _, cx| {
            let context = this.context_list_for(illust_id);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: context,
            });
        },
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        favorite: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            let add_if_unbookmarked = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
            if add_if_unbookmarked {
                this.set_bookmarked_flag(illust_id, true);
                cx.notify();
            }
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked,
            });
        },
        edit: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked: false,
            });
        },
    };

    pub(super) const ARTIST_ROW_ACTIONS: ArtistRowActions<Self> = ArtistRowActions {
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        open_illust: |this, illust_id, _, cx| {
            let context = this.context_list_for(illust_id);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: context,
            });
        },
        toggle_follow: |this, user, follow, restrict, _, cx| {
            this.services.update(cx, |services, cx| {
                services.toggle_follow_artist(
                    user.id,
                    user.name,
                    user.account,
                    user.profile_image_urls.medium,
                    follow,
                    restrict,
                    cx,
                );
            });
        },
    };

    #[must_use]
    pub fn new(
        services: Entity<AppServices>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let services_sub = cx.subscribe(&services, Self::on_app_event);
        let (controls, mut subscriptions) = SearchControls::new(window, cx);
        subscriptions.push(services_sub);

        Self {
            services,
            state: SearchState::default(),
            controls,
            focused_index: None,
            _subscriptions: subscriptions,
        }
    }

    fn on_app_event(
        &mut self,
        _services: Entity<AppServices>,
        event: &AppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            AppEvent::SessionSignedOut => {
                self.state.clear();
                self.focused_index = None;
                cx.notify();
            }
            AppEvent::BookmarkMutated {
                illust_id,
                bookmarked,
            } if self.set_bookmarked_flag(*illust_id, *bookmarked) => {
                cx.notify();
            }
            AppEvent::ArtistFollowMutated | AppEvent::IndexReloaded => {
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn set_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) -> bool {
        if !self.state.raw_illusts.iter().any(|i| i.id == illust_id) {
            return false;
        }
        for item in &mut self.state.raw_illusts {
            if item.id == illust_id {
                item.is_bookmarked = bookmarked;
            }
        }
        self.state.recompute_visible_illusts();
        true
    }

    pub fn set_focused_index(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_index != index {
            self.focused_index = index;
            cx.notify();
        }
    }

    pub fn reveal_index(&self, index: usize) {
        match self.state.tab {
            SearchTab::Illustrations if !self.state.query.word.trim().is_empty() => {
                let row = index / GRID_COLUMNS;
                self.state
                    .illusts
                    .scroll
                    .scroll_to_reveal_item(row.saturating_add(1));
            }
            SearchTab::Users => {
                self.state
                    .users
                    .scroll
                    .scroll_to_reveal_item(index.saturating_add(1));
            }
            SearchTab::Illustrations => {}
        }
    }

    #[must_use]
    pub const fn tab(&self) -> SearchTab {
        self.state.tab
    }

    #[must_use]
    pub fn query_word(&self) -> &str {
        &self.state.query.word
    }

    #[must_use]
    pub fn is_trending_mode(&self) -> bool {
        self.state.tab == SearchTab::Illustrations && self.state.query.word.trim().is_empty()
    }

    #[must_use]
    pub fn trending_columns(&self) -> usize {
        // Trending card is 148px + 10px gap; compute approximate columns from last grid tile size.
        let approx_width = self.state.illusts.last_tile_px.mul_add(6.0, 60.0);
        let mut cols = 1_usize;
        for candidate in 2_u16..=12 {
            if f32::from(candidate) * 158.0 <= approx_width {
                cols = usize::from(candidate);
            } else {
                break;
            }
        }
        cols
    }

    #[must_use]
    pub fn content_layout(&self) -> ContentLayout {
        match self.state.tab {
            SearchTab::Illustrations if self.state.query.word.trim().is_empty() => {
                ContentLayout::Grid {
                    count: self.state.trending.len(),
                    columns: self.trending_columns(),
                }
            }
            SearchTab::Illustrations => ContentLayout::Grid {
                count: self.state.illusts.items.len(),
                columns: GRID_COLUMNS,
            },
            SearchTab::Users => ContentLayout::List {
                count: self.state.users.items.len(),
            },
        }
    }

    #[must_use]
    pub fn illust_at(&self, index: usize) -> Option<&PixivIllust> {
        if self.state.tab != SearchTab::Illustrations {
            return None;
        }
        if self.state.query.word.trim().is_empty() {
            self.state.trending.get(index).map(|t| &t.illust)
        } else {
            self.state.illusts.items.get(index)
        }
    }

    #[must_use]
    pub fn trending_tag_at(&self, index: usize) -> Option<&str> {
        self.state.trending.get(index).map(|t| t.tag.as_str())
    }

    #[must_use]
    pub fn user_at(&self, index: usize) -> Option<&UserPreview> {
        self.state.users.items.get(index)
    }

    #[must_use]
    pub fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        if let Some(found) = self
            .state
            .illusts
            .items
            .iter()
            .find(|i| i.id == illust_id)
            .cloned()
        {
            return Some(found);
        }
        self.state
            .trending
            .iter()
            .find(|t| t.illust.id == illust_id)
            .map(|t| t.illust.clone())
    }

    #[must_use]
    pub fn context_list_for(&self, illust_id: i64) -> Option<Arc<[ContextIllustItem]>> {
        match self.state.tab {
            SearchTab::Illustrations => {
                if self.state.query.word.trim().is_empty() {
                    Some(Arc::from(
                        self.state
                            .trending
                            .iter()
                            .map(|trend| ContextIllustItem::from_remote(&trend.illust))
                            .collect::<Vec<_>>(),
                    ))
                } else {
                    Some(Arc::from(
                        self.state
                            .illusts
                            .items
                            .iter()
                            .map(ContextIllustItem::from_remote)
                            .collect::<Vec<_>>(),
                    ))
                }
            }
            SearchTab::Users => self
                .state
                .users
                .items
                .iter()
                .find(|p| p.illusts.iter().any(|i| i.id == illust_id))
                .map(|p| {
                    Arc::from(
                        p.illusts
                            .iter()
                            .map(ContextIllustItem::from_remote)
                            .collect::<Vec<_>>(),
                    )
                }),
        }
    }

    pub const fn switch_to_illustrations_tab(&mut self) {
        self.state.tab = SearchTab::Illustrations;
    }

    pub fn ensure_trending_loaded(&mut self, cx: &mut Context<Self>) {
        if self.state.trending_loaded || self.state.trending_req.is_loading() {
            return;
        }
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };
        let generation = self.state.trending_req.begin();
        cx.notify();

        self.state.trending_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.trending_tags_illust(&token).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.trending_req.is_current(generation) {
                    return;
                }
                this.state.trending_req.finish_ok();
                if let Ok(tags) = result {
                    this.state.trending = Arc::from(tags);
                    this.state.trending_loaded = true;
                }
                cx.notify();
            });
        }));
    }

    pub fn set_tab(&mut self, tab: SearchTab, cx: &mut Context<Self>) {
        if self.state.tab == tab {
            return;
        }
        self.state.tab = tab;
        if !self.state.query.word.trim().is_empty() {
            match tab {
                SearchTab::Illustrations
                    if self.state.raw_illusts.is_empty() && !self.state.illusts.is_busy() =>
                {
                    self.run_search_illusts(false, cx);
                }
                SearchTab::Users
                    if self.state.users.items.is_empty() && !self.state.users.is_busy() =>
                {
                    self.run_search_users(false, cx);
                }
                SearchTab::Illustrations | SearchTab::Users => {}
            }
        }
        cx.notify();
    }

    pub fn execute_query(
        &mut self,
        raw_query: &str,
        fallback_tags: Arc<[PixivTag]>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw_query.trim().to_owned();
        self.state.query.word.clone_from(&trimmed);
        self.state.query.is_premium = self
            .services
            .read(cx)
            .session()
            .is_some_and(|s| s.user.is_premium);
        self.state.fallback_tags = fallback_tags;

        if trimmed.is_empty() {
            self.state.raw_illusts.clear();
            self.state.illusts.items = Arc::from([]);
            self.state.users.items = Arc::from([]);
            self.state.tag_info = None;
            self.ensure_trending_loaded(cx);
            cx.notify();
            return;
        }

        self.load_web_tag_info(&trimmed, cx);
        match self.state.tab {
            SearchTab::Illustrations => {
                self.state.users.items = Arc::from([]);
                self.state.users.next_url = None;
                self.run_search_illusts(false, cx);
            }
            SearchTab::Users => {
                self.state.raw_illusts.clear();
                self.state.illusts.items = Arc::from([]);
                self.state.illusts.next_url = None;
                self.run_search_users(false, cx);
            }
        }
    }

    fn load_web_tag_info(&mut self, word: &str, cx: &Context<Self>) {
        let generation = self.state.tag_info_req.begin();
        self.state.tag_info = None;
        let (client, cookie) = {
            let services = self.services.read(cx);
            (
                services.client.clone(),
                services
                    .session()
                    .and_then(|s| s.php_session_id.clone()),
            )
        };
        let word_owned = word.to_owned();

        self.state.tag_info_req.task = Some(cx.spawn(async move |this, cx| {
            let result = client
                .web_search_tag_info(cookie.as_ref(), &word_owned)
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.state.tag_info_req.is_current(generation) {
                    return;
                }
                this.state.tag_info_req.finish_ok();
                if let Ok(info) = result {
                    this.state.tag_info = Some(info);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn run_search_illusts(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };
        if self.state.query.word.trim().is_empty() {
            return;
        }
        self.state.query.is_premium = session.user.is_premium;

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = self.state.illusts.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            self.state.raw_illusts.clear();
            (self.state.illusts.reset_for_reload(), None)
        };

        let query = self.state.query.clone();
        cx.notify();

        self.state.illusts.request.task = Some(cx.spawn(async move |this, cx| {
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
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.illusts.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => this.append_search_illusts_page(page, load_more),
                    Err(error) if error.requires_reauth() => {
                        this.state.illusts.request.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        this.state.illusts.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn append_search_illusts_page(&mut self, page: BookmarkPage, load_more: bool) {
        if !load_more {
            self.state.raw_illusts.clear();
        }
        let mut seen: HashSet<i64> = self.state.raw_illusts.iter().map(|i| i.id).collect();
        for illust in page.illusts {
            if seen.insert(illust.id) {
                self.state.raw_illusts.push(illust);
            }
        }
        self.state.illusts.next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.state.illusts.loaded_once = true;
        self.state.illusts.request.finish_ok();
        self.state.recompute_visible_illusts();
    }

    pub(super) fn run_search_users(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };
        let word = self.state.query.word.trim().to_owned();
        if word.is_empty() {
            return;
        }

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = self.state.users.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (self.state.users.reset_for_reload(), None)
        };

        cx.notify();

        self.state.users.request.task = Some(cx.spawn(async move |this, cx| {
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
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.users.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => {
                        this.state.users.apply_page(
                            page.user_previews,
                            page.next_url,
                            !load_more,
                            |u| u.user.id,
                        );
                    }
                    Err(error) if error.requires_reauth() => {
                        this.state.users.request.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        this.state.users.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }
}
