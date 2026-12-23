//! Desktop UI workspace composed of isolated GPUI entities and domain-scoped feature modules.
mod async_state;
mod auth;
mod components;
mod events;
mod favorites_panel;
mod keyboard;
mod navigation;
mod pages;
mod projection;
mod services;
mod shell;
mod sync;

pub use self::keyboard::init_shortcuts;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Subscription, UniformListScrollHandle, Window,
};

use self::components::artist_row::ArtistRowActions;
use self::components::illust_card::CardActions;
use self::components::remote_feed::FeedKind;
use self::events::{AppEvent, NavEvent};
use self::favorites_panel::{BookmarkEditorEvent, BookmarkEditorView};
use self::keyboard::KeyboardNavigation;
use self::navigation::{NavigationHistory, NavigationSnapshot, Page};
use self::pages::artist_profile::ArtistProfileState;
use self::pages::bookmarks::BookmarksView;
use self::pages::feeds::FeedsView;
use self::pages::illust_detail::{ContextIllustItem, IllustDetailState};
use self::pages::search::{SearchControls, SearchState};
use self::services::AppServices;
use crate::db::BookmarkStore;
use crate::pixiv::{AuthSession, PixivClient, PixivIllust};

/// Left sidebar width (`w_56` = 14rem = 224px).
const LEFT_SIDEBAR_PX: f32 = 224.0;
/// Right favorites-editor sidebar width (`w_64` = 16rem = 256px).
const RIGHT_SIDEBAR_PX: f32 = 256.0;
/// Symmetric `px_4` left + right padding (16px each) inside the central pane.
const GRID_HORIZONTAL_PADDING_PX: f32 = 32.0;

pub(in crate::ui) fn central_available_width(window: &Window) -> f32 {
    let viewport_width: f32 = window.viewport_size().width.into();
    (viewport_width - LEFT_SIDEBAR_PX - RIGHT_SIDEBAR_PX - GRID_HORIZONTAL_PADDING_PX).max(0.0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Generation(pub u64);

impl Generation {
    #[must_use]
    pub const fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }

    pub const fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}

struct NavState {
    pub page: Page,
    pub global_query: String,
    pub history: NavigationHistory<NavigationSnapshot>,
}

impl Default for NavState {
    fn default() -> Self {
        Self {
            page: Page::Home,
            global_query: String::new(),
            history: NavigationHistory::default(),
        }
    }
}

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    services: Entity<AppServices>,
    nav: NavState,
    keyboard: KeyboardNavigation,
    feeds: Entity<FeedsView>,
    bookmarks: Entity<BookmarksView>,
    search: SearchState,
    search_controls: SearchControls,
    detail: IllustDetailState,
    artist: ArtistProfileState,
    editor: Entity<BookmarkEditorView>,
    global_search_input: Entity<InputState>,
    following_scroll: UniformListScrollHandle,
    keyboard_focus: FocusHandle,
    lightbox_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
    pub(in crate::ui) const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, id, _, cx| this.open_illust_from_active_list(id, cx),
        open_artist: |this, id, _, cx| this.navigate_to(Page::Artist(id), cx),
        favorite: |this, id, _, cx| this.on_card_favorite_clicked(id, cx),
        edit: |this, id, _, cx| this.open_bookmark_editor_by_id(id, cx),
    };

    pub(in crate::ui) const ARTIST_ROW_ACTIONS: ArtistRowActions<Self> = ArtistRowActions {
        open_artist: |this, id, _, cx| this.navigate_to(Page::Artist(id), cx),
        open_illust: |this, id, _, cx| this.open_illust_from_active_list(id, cx),
        toggle_follow: |this, user, follow, restrict, _, cx| {
            this.toggle_follow_artist(
                user.id,
                user.name,
                user.account,
                user.profile_image_urls.medium,
                follow,
                restrict,
                cx,
            );
        },
    };

    #[must_use]
    pub fn new(
        client: PixivClient,
        store: BookmarkStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let window_handle = window.window_handle();
        let services = cx.new(|_| AppServices::new(client, store, window_handle));
        let services_sub = cx.subscribe(&services, Self::on_app_event);
        let feeds = cx.new(|cx| FeedsView::new(services.clone(), cx));
        let feeds_sub = cx.subscribe_in(&feeds, window, Self::on_nav_event);
        let bookmarks = cx.new(|cx| BookmarksView::new(services.clone(), window, cx));
        let bookmarks_sub = cx.subscribe_in(&bookmarks, window, Self::on_nav_event);
        let editor = cx.new(|cx| BookmarkEditorView::new(services.clone(), window, cx));
        let editor_sub = cx.subscribe_in(&editor, window, Self::on_editor_event);

        let global_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search Pixiv illustrations or artists…")
        });
        let global_search_sub =
            cx.subscribe_in(&global_search_input, window, Self::on_global_search_event);
        let (search_controls, search_subs) = SearchControls::new(window, cx);
        let mut subscriptions = vec![
            services_sub,
            feeds_sub,
            bookmarks_sub,
            editor_sub,
            global_search_sub,
        ];
        subscriptions.extend(search_subs);

        Self {
            services,
            nav: NavState::default(),
            keyboard: KeyboardNavigation::default(),
            feeds,
            bookmarks,
            search: SearchState::default(),
            search_controls,
            detail: IllustDetailState::default(),
            artist: ArtistProfileState::default(),
            editor,
            global_search_input,
            following_scroll: UniformListScrollHandle::new(),
            keyboard_focus: cx.focus_handle(),
            lightbox_focus: cx.focus_handle(),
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
            AppEvent::SessionAuthenticated => {
                self.on_page_entered(cx);
                cx.notify();
            }
            AppEvent::SessionSignedOut => {
                self.search.clear();
                self.detail.clear();
                self.artist.clear();
                self.nav.history.clear();
                cx.notify();
            }
            AppEvent::SessionUpdated
            | AppEvent::SyncUpdated
            | AppEvent::IndexReloaded
            | AppEvent::ArtistFollowMutated => {
                cx.notify();
            }
            AppEvent::BookmarkMutated {
                illust_id,
                bookmarked,
            } => {
                self.set_remote_bookmarked_flag(*illust_id, *bookmarked);
                cx.notify();
            }
        }
    }

    fn on_nav_event<V: 'static>(
        &mut self,
        _source: &Entity<V>,
        event: &NavEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            NavEvent::OpenPage {
                page,
                detail_context,
            } => {
                self.navigate_to_with_detail_context(page.clone(), detail_context.clone(), cx);
            }
            NavEvent::OpenSearchTag(tag) => {
                self.open_search_tag(tag, window, cx);
            }
            NavEvent::OpenBookmarkEditor {
                illust_id,
                cached,
                add_if_unbookmarked,
            } => {
                let cached = cached
                    .as_deref()
                    .cloned()
                    .or_else(|| self.find_cached_illust(*illust_id, cx));
                if *add_if_unbookmarked {
                    self.set_remote_bookmarked_flag(*illust_id, true);
                }
                self.editor.update(cx, |editor, cx| {
                    editor.load(*illust_id, cached, *add_if_unbookmarked, cx);
                });
            }
            NavEvent::FocusShellKeyboard => {
                window.focus(&self.keyboard_focus, cx);
            }
        }
    }

    fn on_editor_event(
        &mut self,
        _editor: &Entity<BookmarkEditorView>,
        event: &BookmarkEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BookmarkEditorEvent::OpenIllust(illust_id) => {
                self.open_illust_from_active_list(*illust_id, cx);
            }
            BookmarkEditorEvent::OpenArtist(artist_id) => {
                self.navigate_to(Page::Artist(*artist_id), cx);
            }
            BookmarkEditorEvent::StepTagCursorFromInput { down } => {
                self.step_editor_cursor_from_input(*down, window, cx);
            }
        }
    }

    #[must_use]
    pub fn is_illust_bookmarked(
        &self,
        illust_id: i64,
        api_hint: bool,
        cx: &Context<Self>,
    ) -> bool {
        self.editor
            .read(cx)
            .is_illust_bookmarked(illust_id, api_hint)
    }

    fn find_cached_illust(&self, illust_id: i64, cx: &Context<Self>) -> Option<PixivIllust> {
        if let Some(detail) = &self.detail.illust
            && detail.id == illust_id
        {
            return Some(detail.clone());
        }
        if let Some(found) = self.feeds.read(cx).find_cached_illust(illust_id) {
            return Some(found);
        }
        for slice in [
            &self.search.illusts.items,
            &self.detail.related.items,
            &self.artist.illusts.items,
            &self.artist.manga.items,
            &self.artist.bookmarks.items,
        ] {
            if let Some(found) = slice.iter().find(|i| i.id == illust_id) {
                return Some(found.clone());
            }
        }
        None
    }

    fn set_remote_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) {
        if let Some(detail) = &mut self.detail.illust
            && detail.id == illust_id
        {
            detail.is_bookmarked = bookmarked;
        }
        for feed in [
            &mut self.artist.illusts,
            &mut self.artist.manga,
            &mut self.artist.bookmarks,
            &mut self.detail.related,
        ] {
            feed.set_bookmarked_flag(illust_id, bookmarked);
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
    pub(in crate::ui) fn open_bookmark_editor_by_id(
        &self,
        illust_id: i64,
        cx: &mut Context<Self>,
    ) {
        let cached = self.find_cached_illust(illust_id, cx);
        self.editor
            .update(cx, |editor, cx| editor.load(illust_id, cached, false, cx));
    }

    /// Handles clicking the heart button on a card: if unbookmarked, adds the bookmark first
    /// and opens it in the right sidebar; if already bookmarked, opens it directly in the editor.
    pub(in crate::ui) fn on_card_favorite_clicked(
        &mut self,
        illust_id: i64,
        cx: &mut Context<Self>,
    ) {
        let cached = self.find_cached_illust(illust_id, cx);
        let needs_add = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
        if needs_add {
            self.set_remote_bookmarked_flag(illust_id, true);
            self.feeds.update(cx, |feeds, cx| {
                if feeds.set_bookmarked_flag(illust_id, true) {
                    cx.notify();
                }
            });
        }
        self.editor.update(cx, |editor, cx| {
            editor.load(illust_id, cached, needs_add, cx);
        });
    }

    pub fn restore_saved_session(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        self.services
            .update(cx, |services, cx| services.restore_saved_session(window, cx))
    }

    pub fn start_login(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.start_login(window, cx));
    }

    pub fn sign_out(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.sign_out(window, cx));
    }

    pub(in crate::ui) fn session(&self, cx: &Context<Self>) -> Option<AuthSession> {
        self.services.read(cx).session_cloned()
    }

    pub(in crate::ui) fn client(&self, cx: &Context<Self>) -> PixivClient {
        self.services.read(cx).client.clone()
    }

    pub(in crate::ui) fn persist_refreshed_session(
        &self,
        fresh: AuthSession,
        cx: &mut Context<Self>,
    ) {
        self.services
            .update(cx, |services, cx| services.persist_refreshed_session(fresh, cx));
    }

    pub(in crate::ui) fn request_reconnect(&self, reason: String, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.request_reconnect(reason, cx));
    }

    fn current_snapshot(&self) -> NavigationSnapshot {
        let detail_context = if matches!(self.nav.page, Page::IllustDetail(_)) {
            self.detail.context_list.clone()
        } else {
            Arc::from([])
        };
        NavigationSnapshot {
            page: self.nav.page.clone(),
            global_query: self.nav.global_query.clone(),
            detail_context,
        }
    }

    pub(super) fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        self.navigate_to_with_detail_context(page, None, cx);
    }

    pub(super) fn navigate_to_with_detail_context(
        &mut self,
        page: Page,
        detail_context: Option<Arc<[ContextIllustItem]>>,
        cx: &mut Context<Self>,
    ) {
        if self.nav.page == page {
            return;
        }
        let snapshot = self.current_snapshot();
        self.nav.history.push(snapshot);
        if let Some(list) = detail_context {
            self.detail.context_list = list;
        }
        self.nav.page = page;
        self.on_page_entered(cx);
        cx.notify();
    }

    pub fn focus_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.keyboard_focus, cx);
    }

    pub(super) fn on_page_entered(&mut self, cx: &mut Context<Self>) {
        self.dismiss_autocomplete(cx);
        self.close_detail_lightbox(cx);
        self.keyboard.clear_content_cursor();
        self.sync_child_focus(cx);
        match self.nav.page {
            Page::Home => self
                .feeds
                .update(cx, |feeds, cx| feeds.activate(FeedKind::Home, cx)),
            Page::Rankings => self
                .feeds
                .update(cx, |feeds, cx| feeds.activate(FeedKind::Rankings, cx)),
            Page::Feed => self
                .feeds
                .update(cx, |feeds, cx| feeds.activate(FeedKind::Feed, cx)),
            Page::Search => {
                if self.nav.global_query.trim().is_empty() {
                    self.ensure_trending_loaded(cx);
                } else if self.search.query.word != self.nav.global_query.trim() {
                    self.execute_current_search(cx);
                }
            }
            Page::IllustDetail(illust_id) => self.load_illust_detail(illust_id, cx),
            Page::Artist(artist_id) => self.load_artist_profile(artist_id, cx),
            Page::Bookmarks => {}
        }
    }

    pub(super) fn open_search_query(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = query.trim().to_owned();
        if self.nav.page != Page::Search || self.nav.global_query != trimmed {
            let snapshot = self.current_snapshot();
            self.nav.history.push(snapshot);
        }
        self.nav.global_query.clone_from(&trimmed);
        self.global_search_input
            .update(cx, |input, cx| input.set_value(trimmed, window, cx));
        self.nav.page = Page::Search;
        self.execute_current_search(cx);
        cx.notify();
    }

    pub(super) fn history_step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_snapshot();
        let target = if back {
            self.nav.history.step_back(current)
        } else {
            self.nav.history.step_forward(current)
        };
        let Some(target) = target else {
            return;
        };
        self.nav.page = target.page;
        self.nav.global_query.clone_from(&target.global_query);
        self.detail.context_list = target.detail_context;
        self.global_search_input.update(cx, |input, cx| {
            input.set_value(target.global_query, window, cx);
        });
        self.on_page_entered(cx);
        cx.notify();
    }

    fn on_global_search_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => self.schedule_autocomplete(&query, cx),
            InputEvent::PressEnter { .. } => {
                self.search.autocomplete.dismiss();
                self.open_search_query(&query, window, cx);
                window.focus(&self.keyboard_focus, cx);
            }
            _ => {}
        }
    }

    pub(super) fn central_available_width(window: &Window) -> f32 {
        central_available_width(window)
    }
}
