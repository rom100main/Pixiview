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
use std::time::Duration;

use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState,
    Subscription, Task, UniformListScrollHandle, Window, px,
};

use self::components::artist_row::ArtistRowActions;
use self::components::illust_card::CardActions;
use self::components::remote_feed::{FeedKind, RemoteFeeds};
use self::events::AppEvent;
use self::favorites_panel::{BookmarkEditorEvent, BookmarkEditorView};
use self::keyboard::KeyboardNavigation;
use self::navigation::{NavigationHistory, NavigationSnapshot, Page};
use self::pages::artist_profile::ArtistProfileState;
use self::pages::illust_detail::{ContextIllustItem, IllustDetailState};
use self::pages::search::{SearchControls, SearchState};
use self::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count, sync_list_rows};
use self::services::AppServices;
use crate::db::{BookmarkStore, FilterState, IndexedArtistEntry, IndexedTagEntry, SortOrder};
use crate::pixiv::{AuthSession, PixivClient, PixivIllust};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(30);
/// Left sidebar width (`w_56` = 14rem = 224px).
const LEFT_SIDEBAR_PX: f32 = 224.0;
/// Right favorites-editor sidebar width (`w_64` = 16rem = 256px).
const RIGHT_SIDEBAR_PX: f32 = 256.0;
/// Symmetric `px_4` left + right padding (16px each) inside the central pane.
const GRID_HORIZONTAL_PADDING_PX: f32 = 32.0;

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

struct BrowseState {
    filter: FilterState,
    illust_indices: Arc<[u32]>,
    unfiltered_tags: Arc<[IndexedTagEntry]>,
    visible_tags: Arc<[IndexedTagEntry]>,
    unfiltered_artists: Arc<[IndexedArtistEntry]>,
    visible_artists: Arc<[IndexedArtistEntry]>,
    total_count: usize,
    search_debounce_task: Option<Task<()>>,
}

impl Default for BrowseState {
    fn default() -> Self {
        Self {
            filter: FilterState::default(),
            illust_indices: Arc::from([]),
            unfiltered_tags: Arc::from([]),
            visible_tags: Arc::from([]),
            unfiltered_artists: Arc::from([]),
            visible_artists: Arc::from([]),
            total_count: 0,
            search_debounce_task: None,
        }
    }
}

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    services: Entity<AppServices>,
    nav: NavState,
    keyboard: KeyboardNavigation,
    browse: BrowseState,
    feeds: RemoteFeeds,
    search: SearchState,
    search_controls: SearchControls,
    detail: IllustDetailState,
    artist: ArtistProfileState,
    editor: Entity<BookmarkEditorView>,
    global_search_input: Entity<InputState>,
    search_input: Entity<InputState>,
    tag_search_input: Entity<InputState>,
    artist_search_input: Entity<InputState>,
    sort_select: Entity<SelectState<Vec<&'static str>>>,
    following_scroll: UniformListScrollHandle,
    tag_list_scroll: UniformListScrollHandle,
    artist_list_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    keyboard_focus: FocusHandle,
    lightbox_focus: FocusHandle,
    synced_grid_rows: usize,
    last_tile_px: f32,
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
        let editor = cx.new(|cx| BookmarkEditorView::new(services.clone(), window, cx));
        let editor_sub = cx.subscribe_in(&editor, window, Self::on_editor_event);

        let global_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search Pixiv illustrations or artists…")
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search bookmarks (title, artist, caption, tags)…")
        });
        let tag_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter tags (Japanese or English)…")
        });
        let artist_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter artists…"));

        let sort_labels: Vec<&'static str> =
            SortOrder::ALL.iter().map(|sort| sort.label()).collect();
        let sort_select =
            cx.new(|cx| SelectState::new(sort_labels, Some(IndexPath::default()), window, cx));

        let global_search_sub =
            cx.subscribe_in(&global_search_input, window, Self::on_global_search_event);
        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_input_event);
        let tag_search_sub =
            cx.subscribe_in(&tag_search_input, window, Self::on_tag_search_input_event);
        let artist_search_sub = cx.subscribe_in(
            &artist_search_input,
            window,
            Self::on_artist_search_input_event,
        );
        let sort_sub = cx.subscribe_in(&sort_select, window, Self::on_sort_select_event);
        let (search_controls, search_subs) = SearchControls::new(window, cx);
        let mut subscriptions = vec![
            services_sub,
            editor_sub,
            global_search_sub,
            search_sub,
            tag_search_sub,
            artist_search_sub,
            sort_sub,
        ];
        subscriptions.extend(search_subs);

        Self {
            services,
            nav: NavState::default(),
            keyboard: KeyboardNavigation::default(),
            browse: BrowseState::default(),
            feeds: RemoteFeeds::default(),
            search: SearchState::default(),
            search_controls,
            detail: IllustDetailState::default(),
            artist: ArtistProfileState::default(),
            editor,
            global_search_input,
            search_input,
            tag_search_input,
            artist_search_input,
            sort_select,
            following_scroll: UniformListScrollHandle::new(),
            tag_list_scroll: UniformListScrollHandle::new(),
            artist_list_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            keyboard_focus: cx.focus_handle(),
            lightbox_focus: cx.focus_handle(),
            synced_grid_rows: 0,
            last_tile_px: 150.0,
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
                self.browse.search_debounce_task = None;
                self.feeds.clear_all();
                self.search.clear();
                self.detail.clear();
                self.artist.clear();
                self.nav.history.clear();
                cx.notify();
            }
            AppEvent::SessionUpdated | AppEvent::SyncUpdated | AppEvent::ArtistFollowMutated => {
                cx.notify();
            }
            AppEvent::IndexReloaded => {
                self.apply_grid_filter(false, cx);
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

    fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        if let Some(detail) = &self.detail.illust
            && detail.id == illust_id
        {
            return Some(detail.clone());
        }
        for slice in [
            &self.feeds.home.items,
            &self.feeds.rankings.items,
            &self.feeds.feed.items,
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
            &mut self.feeds.home,
            &mut self.feeds.rankings,
            &mut self.feeds.feed,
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
        let cached = self.find_cached_illust(illust_id);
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
        let cached = self.find_cached_illust(illust_id);
        let needs_add = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
        if needs_add {
            self.set_remote_bookmarked_flag(illust_id, true);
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

    pub fn start_sync(&self, cx: &mut Context<Self>) {
        self.services.update(cx, AppServices::start_sync);
    }

    pub fn schedule_index_reload(&self, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.schedule_index_reload(cx));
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
        match self.nav.page {
            Page::Home => self.ensure_feed_loaded(FeedKind::Home, cx),
            Page::Rankings => self.ensure_feed_loaded(FeedKind::Rankings, cx),
            Page::Feed => self.ensure_feed_loaded(FeedKind::Feed, cx),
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

    fn on_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => {
                self.browse.search_debounce_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.browse.filter.search_query != value {
                            this.browse.filter.search_query = value;
                            this.on_filter_changed(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => {
                self.browse.search_debounce_task = None;
                if self.browse.filter.search_query != value {
                    self.browse.filter.search_query = value;
                    self.on_filter_changed(cx);
                }
            }
            _ => {}
        }
    }

    fn on_tag_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
            let value = input.read(cx).value().to_string();
            if self.browse.filter.tag_search_query != value {
                self.browse.filter.tag_search_query = value;
                self.apply_tag_search(cx);
            }
        }
    }

    fn on_artist_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
            let value = input.read(cx).value().to_string();
            if self.browse.filter.artist_search_query != value {
                self.browse.filter.artist_search_query = value;
                self.apply_artist_search(cx);
            }
        }
    }

    fn on_sort_select_event(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&sort) = SortOrder::ALL.iter().find(|sort| sort.label() == *label)
            && self.browse.filter.sort != sort
        {
            self.browse.filter.sort = sort;
            self.apply_sort_only(cx);
        }
    }

    pub(super) fn central_available_width(window: &Window) -> f32 {
        let viewport_width: f32 = window.viewport_size().width.into();
        (viewport_width - LEFT_SIDEBAR_PX - RIGHT_SIDEBAR_PX - GRID_HORIZONTAL_PADDING_PX).max(0.0)
    }

    pub(super) fn sync_content_list(&mut self, window: &Window) {
        let available_width = Self::central_available_width(window);
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.browse.illust_indices.len());
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;

        sync_list_rows(
            &self.content_scroll,
            1,
            &mut self.synced_grid_rows,
            row_count,
            tile_changed,
        );
        if tile_changed {
            self.last_tile_px = tile_px;
        }
    }

    pub(super) fn apply_tag_search(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.browse.visible_tags = index.filter_tags(
                &self.browse.unfiltered_tags,
                &self.browse.filter.tag_search_query,
            );
        }
        cx.notify();
    }

    pub(super) fn apply_artist_search(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.browse.visible_artists = index.filter_artists(
                &self.browse.unfiltered_artists,
                &self.browse.filter.artist_search_query,
            );
        }
        cx.notify();
    }

    pub(super) fn apply_sort_only(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.browse.illust_indices = index.query_illusts_only(&self.browse.filter);
            self.browse.total_count = self.browse.illust_indices.len();
            self.content_scroll.scroll_to(ListOffset::default());
        } else {
            self.schedule_index_reload(cx);
        }
        cx.notify();
    }

    pub(super) fn apply_grid_filter(&mut self, reset_scroll: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            let result = index.query(&self.browse.filter);
            self.browse.illust_indices = result.illust_indices;
            self.browse.total_count = self.browse.illust_indices.len();
            self.browse.unfiltered_tags = result.unfiltered_tags;
            self.browse.visible_tags = index.filter_tags(
                &self.browse.unfiltered_tags,
                &self.browse.filter.tag_search_query,
            );
            self.browse.unfiltered_artists = result.unfiltered_artists;
            self.browse.visible_artists = index.filter_artists(
                &self.browse.unfiltered_artists,
                &self.browse.filter.artist_search_query,
            );
            if reset_scroll {
                self.content_scroll.scroll_to(ListOffset::default());
            }
        } else {
            self.schedule_index_reload(cx);
        }
        cx.notify();
    }

    pub(super) fn on_filter_changed(&mut self, cx: &mut Context<Self>) {
        self.apply_grid_filter(true, cx);
    }

    pub(super) fn toggle_include_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_include_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_exclude_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_include_artist(&mut self, user_id: i64, cx: &mut Context<Self>) {
        self.browse.filter.toggle_include_artist(user_id);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_artist(&mut self, user_id: i64, cx: &mut Context<Self>) {
        self.browse.filter.toggle_exclude_artist(user_id);
        self.on_filter_changed(cx);
    }

    /// Resets all search, sort, checkbox, tag, and artist filters back to defaults.
    pub fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse.search_debounce_task = None;
        self.browse.filter.reset();
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tag_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.artist_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.sort_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::default()), window, cx);
        });
        self.on_filter_changed(cx);
    }
}
