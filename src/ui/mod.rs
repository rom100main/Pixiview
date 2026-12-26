//! Desktop UI workspace shell composing isolated GPUI page/panel entities and shared services.
mod async_state;
mod auth;
mod autocomplete;
mod components;
mod events;
mod favorites_panel;
mod keyboard;
mod navigation;
mod pages;
mod projection;
mod remote_feed;
mod services;
mod shell;
mod sync;

pub use self::keyboard::init_shortcuts;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, Subscription, UniformListScrollHandle, Window,
};

use self::autocomplete::{AUTOCOMPLETE_DEBOUNCE, AutocompleteState};
use self::events::{AppEvent, NavEvent};
use self::favorites_panel::{BookmarkEditorEvent, BookmarkEditorView};
use self::keyboard::KeyboardNavigation;
use self::navigation::{NavigationHistory, NavigationSnapshot, Page};
use self::pages::artist_profile::ArtistProfileView;
use self::pages::bookmarks::BookmarksView;
use self::pages::feeds::FeedsView;
use self::pages::illust_detail::{ContextIllustItem, IllustDetailView, LightboxOverlayView};
use self::pages::search::SearchView;
use self::remote_feed::{FeedKind, fetch_with_session_refresh};
use self::services::AppServices;
use crate::db::BookmarkStore;
use crate::pixiv::{PixivClient, PixivIllust};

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

/// Root desktop shell coordinating top-level navigation, shortcuts, and child page entities.
pub struct WorkspaceView {
    services: Entity<AppServices>,
    nav: NavState,
    keyboard: KeyboardNavigation,
    autocomplete: AutocompleteState,
    feeds: Entity<FeedsView>,
    bookmarks: Entity<BookmarksView>,
    search: Entity<SearchView>,
    detail: Entity<IllustDetailView>,
    lightbox_overlay: Entity<LightboxOverlayView>,
    artist: Entity<ArtistProfileView>,
    editor: Entity<BookmarkEditorView>,
    update_control: Option<Entity<shell::UpdateControl>>,
    global_search_input: Entity<InputState>,
    following_scroll: UniformListScrollHandle,
    keyboard_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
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
        let search = cx.new(|cx| SearchView::new(services.clone(), window, cx));
        let search_sub = cx.subscribe_in(&search, window, Self::on_nav_event);
        let detail = cx.new(|cx| IllustDetailView::new(services.clone(), cx));
        let detail_sub = cx.subscribe_in(&detail, window, Self::on_nav_event);
        let lightbox_overlay = cx.new(|_| LightboxOverlayView::new(detail.clone()));
        let artist = cx.new(|cx| ArtistProfileView::new(services.clone(), cx));
        let artist_sub = cx.subscribe_in(&artist, window, Self::on_nav_event);
        let editor = cx.new(|cx| BookmarkEditorView::new(services.clone(), window, cx));
        let editor_sub = cx.subscribe_in(&editor, window, Self::on_editor_event);
        let update_control = crate::update::Updater::get(cx)
            .map(|updater| cx.new(|cx| shell::UpdateControl::new(updater, cx)));

        let global_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search Pixiv illustrations or artists…")
        });
        let global_search_sub =
            cx.subscribe_in(&global_search_input, window, Self::on_global_search_event);

        Self {
            services,
            nav: NavState::default(),
            keyboard: KeyboardNavigation::default(),
            autocomplete: AutocompleteState::default(),
            feeds,
            bookmarks,
            search,
            detail,
            lightbox_overlay,
            artist,
            editor,
            update_control,
            global_search_input,
            following_scroll: UniformListScrollHandle::new(),
            keyboard_focus: cx.focus_handle(),
            _subscriptions: vec![
                services_sub,
                feeds_sub,
                bookmarks_sub,
                search_sub,
                detail_sub,
                artist_sub,
                editor_sub,
                global_search_sub,
            ],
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
                self.autocomplete.clear();
                self.nav.history.clear();
                cx.notify();
            }
            AppEvent::SessionUpdated
            | AppEvent::SyncUpdated
            | AppEvent::IndexReloaded
            | AppEvent::ArtistFollowMutated
            | AppEvent::BookmarkMutated { .. } => {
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
                    self.services.update(cx, |services, cx| {
                        services.notify_bookmark_mutated(*illust_id, true, cx);
                    });
                }
                self.editor.update(cx, |editor, cx| {
                    editor.load(*illust_id, cached, *add_if_unbookmarked, cx);
                });
            }
            NavEvent::LightboxChanged {
                restore_shell_focus,
            } => {
                if *restore_shell_focus {
                    window.focus(&self.keyboard_focus, cx);
                }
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

    fn find_cached_illust(&self, illust_id: i64, cx: &Context<Self>) -> Option<PixivIllust> {
        self.detail
            .read(cx)
            .find_cached_illust(illust_id)
            .or_else(|| self.feeds.read(cx).find_cached_illust(illust_id))
            .or_else(|| self.search.read(cx).find_cached_illust(illust_id))
            .or_else(|| self.artist.read(cx).find_cached_illust(illust_id))
            .or_else(|| {
                self.services
                    .read(cx)
                    .read_cache
                    .illusts
                    .get(&illust_id)
                    .cloned()
            })
    }

    fn capture_detail_context_for_active_page(
        &self,
        illust_id: i64,
        cx: &Context<Self>,
    ) -> Option<Arc<[ContextIllustItem]>> {
        match self.nav.page {
            Page::Bookmarks => self.bookmarks.read(cx).capture_context(illust_id, cx),
            Page::Home => Some(self.feeds.read(cx).context_list(FeedKind::Home)),
            Page::Rankings => Some(self.feeds.read(cx).context_list(FeedKind::Rankings)),
            Page::Feed => Some(self.feeds.read(cx).context_list(FeedKind::Feed)),
            Page::Search => self.search.read(cx).context_list_for(illust_id),
            Page::Artist(_) => self.artist.read(cx).context_list_for(illust_id),
            Page::IllustDetail(_) => self.detail.read(cx).related_context_for(illust_id),
        }
    }

    pub(in crate::ui) fn open_illust_from_active_list(
        &mut self,
        illust_id: i64,
        cx: &mut Context<Self>,
    ) {
        let next_context = match self.capture_detail_context_for_active_page(illust_id, cx) {
            Some(list) if list.iter().any(|item| item.id == illust_id) => Some(list),
            _ if self.detail.read(cx).contains_in_context(illust_id) => None,
            _ => Some(Arc::from([])),
        };
        self.navigate_to_with_detail_context(Page::IllustDetail(illust_id), next_context, cx);
    }

    pub(in crate::ui) fn open_bookmark_editor_by_id(&self, illust_id: i64, cx: &mut Context<Self>) {
        let cached = self.find_cached_illust(illust_id, cx);
        self.editor
            .update(cx, |editor, cx| editor.load(illust_id, cached, false, cx));
    }

    pub(in crate::ui) fn on_card_favorite_clicked(&self, illust_id: i64, cx: &mut Context<Self>) {
        let cached = self.find_cached_illust(illust_id, cx);
        let needs_add = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
        if needs_add {
            self.services.update(cx, |services, cx| {
                services.notify_bookmark_mutated(illust_id, true, cx);
            });
        }
        self.editor.update(cx, |editor, cx| {
            editor.load(illust_id, cached, needs_add, cx);
        });
    }

    pub fn open_search_tag(&mut self, term: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, _| search.switch_to_illustrations_tab());
        self.open_search_query(term, window, cx);
    }

    pub(in crate::ui) fn dismiss_autocomplete(&mut self, cx: &mut Context<Self>) {
        if self.autocomplete.dismiss() {
            cx.notify();
        }
    }

    fn schedule_autocomplete(&mut self, term: &str, cx: &mut Context<Self>) {
        let trimmed = term.trim().to_owned();
        if trimmed.is_empty() {
            self.autocomplete.clear();
            cx.notify();
            return;
        }
        let cache_key = trimmed.to_lowercase();
        let (cached_tags, session, client) = {
            let services = self.services.read(cx);
            let cached = services.read_cache.autocomplete.get(&cache_key).cloned();
            let Some(session) = services.session_cloned() else {
                return;
            };
            (cached, session, services.client.clone())
        };
        if let Some(tags) = cached_tags {
            self.autocomplete.request.clear();
            self.autocomplete.open = !tags.is_empty();
            self.autocomplete.index = None;
            self.autocomplete.items = tags;
            cx.notify();
            return;
        }
        let generation = self.autocomplete.request.begin();

        self.autocomplete.request.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOCOMPLETE_DEBOUNCE).await;
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let word = trimmed.clone();
                async move { client.search_autocomplete(&token, &word).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.autocomplete.request.is_current(generation) {
                    return;
                }
                this.autocomplete.request.finish_ok();
                if let Ok(tags) = result {
                    let tags_arc: Arc<[crate::pixiv::PixivTag]> = Arc::from(tags);
                    this.services.update(cx, |services, _| {
                        services
                            .read_cache
                            .autocomplete
                            .insert(cache_key.clone(), tags_arc.clone());
                    });
                    this.autocomplete.open = !tags_arc.is_empty();
                    this.autocomplete.index = None;
                    this.autocomplete.items = tags_arc;
                    cx.notify();
                }
            });
        }));
    }

    pub fn restore_saved_session(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        self.services.update(cx, |services, cx| {
            services.restore_saved_session(window, cx)
        })
    }

    pub fn start_login(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.start_login(window, cx));
    }

    pub fn sign_out(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.sign_out(window, cx));
    }

    fn current_snapshot(&self, cx: &Context<Self>) -> NavigationSnapshot {
        let detail_context = if matches!(self.nav.page, Page::IllustDetail(_)) {
            self.detail.read(cx).context_list()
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
        let snapshot = self.current_snapshot(cx);
        self.nav.history.push(snapshot);
        if let Some(list) = detail_context {
            self.detail
                .update(cx, |detail, _| detail.set_context_list(list));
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
        self.detail
            .update(cx, |detail, cx| detail.close_lightbox(false, cx));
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
                let query = self.nav.global_query.trim().to_owned();
                let fallback = self.autocomplete.items.clone();
                if query.is_empty() {
                    self.search.update(cx, SearchView::ensure_trending_loaded);
                } else if self.search.read(cx).query_word() != query {
                    self.autocomplete.dismiss();
                    self.search.update(cx, |search, cx| {
                        search.execute_query(&query, fallback, cx);
                    });
                }
            }
            Page::IllustDetail(illust_id) => {
                let cached = self.find_cached_illust(illust_id, cx);
                self.detail
                    .update(cx, |detail, cx| detail.load_illust(illust_id, cached, cx));
            }
            Page::Artist(artist_id) => self
                .artist
                .update(cx, |artist, cx| artist.load_artist(artist_id, cx)),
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
            let snapshot = self.current_snapshot(cx);
            self.nav.history.push(snapshot);
        }
        self.nav.global_query.clone_from(&trimmed);
        self.global_search_input
            .update(cx, |input, cx| input.set_value(trimmed.clone(), window, cx));
        self.nav.page = Page::Search;
        self.autocomplete.dismiss();
        let fallback = self.autocomplete.items.clone();
        self.search.update(cx, |search, cx| {
            search.execute_query(&trimmed, fallback, cx);
        });
        cx.notify();
    }

    pub(super) fn history_step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_snapshot(cx);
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
        let context_list = target.detail_context;
        self.detail
            .update(cx, |detail, _| detail.set_context_list(context_list));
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
                self.autocomplete.dismiss();
                self.open_search_query(&query, window, cx);
                window.focus(&self.keyboard_focus, cx);
            }
            _ => {}
        }
    }
}
