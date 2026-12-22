//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
mod auth;
mod filters;
mod grid;
mod projection;
mod shell;
mod sync;
mod tag_panel;
mod toolbar;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, ListAlignment, ListState, Subscription,
    Task, UniformListScrollHandle, Window, px,
};

use self::auth::AuthState;
use self::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count};
use self::sync::SyncState;
use crate::db::{BookmarkStore, FilterState, IllustCard, SortOrder, TagRow};
use crate::pixiv::PixivClient;

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(160);
const TAG_SEARCH_DEBOUNCE: Duration = Duration::from_millis(160);
/// Symmetric `px_4` left + right padding (16px each) matching the header controls.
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

struct BrowseState {
    filter: FilterState,
    illusts: Arc<[IllustCard]>,
    tags: Arc<[TagRow]>,
    total_count: usize,
    query_generation: Generation,
    query_task: Option<Task<()>>,
    search_debounce_task: Option<Task<()>>,
    tag_search_debounce_task: Option<Task<()>>,
    status: Option<String>,
}

impl Default for BrowseState {
    fn default() -> Self {
        Self {
            filter: FilterState::default(),
            illusts: Arc::from([]),
            tags: Arc::from([]),
            total_count: 0,
            query_generation: Generation::default(),
            query_task: None,
            search_debounce_task: None,
            tag_search_debounce_task: None,
            status: None,
        }
    }
}

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    client: PixivClient,
    store: BookmarkStore,
    window_handle: AnyWindowHandle,
    auth: AuthState,
    sync: SyncState,
    browse: BrowseState,
    search_input: Entity<InputState>,
    tag_search_input: Entity<InputState>,
    sort_select: Entity<SelectState<Vec<&'static str>>>,
    tag_list_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    synced_grid_rows: usize,
    last_tile_px: f32,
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
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search bookmarks (title, artist, caption, tags)…")
        });
        let tag_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter tags (Japanese or English)…")
        });

        let sort_labels: Vec<&'static str> =
            SortOrder::ALL.iter().map(|sort| sort.label()).collect();
        let sort_select =
            cx.new(|cx| SelectState::new(sort_labels, Some(IndexPath::default()), window, cx));

        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_input_event);
        let tag_search_sub =
            cx.subscribe_in(&tag_search_input, window, Self::on_tag_search_input_event);
        let sort_sub = cx.subscribe_in(&sort_select, window, Self::on_sort_select_event);

        Self {
            client,
            store,
            window_handle: window.window_handle(),
            auth: AuthState::default(),
            sync: SyncState::default(),
            browse: BrowseState::default(),
            search_input,
            tag_search_input,
            sort_select,
            tag_list_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_grid_rows: 0,
            last_tile_px: 180.0,
            _subscriptions: vec![search_sub, tag_search_sub, sort_sub],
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
        let value = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => {
                self.browse.tag_search_debounce_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TAG_SEARCH_DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.browse.filter.tag_search_query != value {
                            this.browse.filter.tag_search_query = value;
                            this.on_filter_changed(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => {
                self.browse.tag_search_debounce_task = None;
                if self.browse.filter.tag_search_query != value {
                    self.browse.filter.tag_search_query = value;
                    self.on_filter_changed(cx);
                }
            }
            _ => {}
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
            self.on_filter_changed(cx);
        }
    }

    pub(super) fn sync_content_list(&mut self, window: &Window) {
        let viewport_width: f32 = window.viewport_size().width.into();
        let available_width = (viewport_width - GRID_HORIZONTAL_PADDING_PX).max(0.0);
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.browse.illusts.len());
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;

        if row_count != self.synced_grid_rows || tile_changed {
            let old_end = 1_usize.saturating_add(self.synced_grid_rows);
            self.content_scroll.splice(1..old_end, row_count);
            self.synced_grid_rows = row_count;
            self.last_tile_px = tile_px;
        }
    }

    pub(super) fn on_filter_changed(&mut self, cx: &mut Context<Self>) {
        self.schedule_query(cx);
        cx.notify();
    }

    pub(super) fn toggle_include_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_include_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_exclude_tag(name);
        self.on_filter_changed(cx);
    }

    /// Resets all search, sort, checkbox, and tag filters back to v1 defaults.
    pub fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse.search_debounce_task = None;
        self.browse.tag_search_debounce_task = None;
        self.browse.filter.reset();
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tag_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.sort_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::default()), window, cx);
        });
        self.on_filter_changed(cx);
    }
}
