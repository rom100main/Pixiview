//! Local Bookmarks page GPUI entity: scrollable search/filter/tag/artist header (item 0)
//! paired with the 6-wide virtualized illustration grid (items `1..=row_count`).
mod artist_panel;
mod filters;
mod tag_panel;
mod toolbar;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme, IndexPath,
    alert::Alert,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    input::{InputEvent, InputState},
    scroll::Scrollbar,
    select::{SelectEvent, SelectState},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, IntoElement,
    ListAlignment, ListOffset, ListState, ParentElement, Render, Styled, Subscription, Task,
    UniformListScrollHandle, Window, div, list, px,
};

use crate::db::{FilterState, IndexedArtistEntry, IndexedTagEntry, SortOrder};
use crate::ui::central_available_width;
use crate::ui::components::illust_card::{CardActions, CardData, CardOptions, render_illust_card};
use crate::ui::events::{AppEvent, NavEvent};
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;
use crate::ui::projection::{
    GRID_COLUMNS, GRID_GAP_PX, compute_tile_px, grid_row_count, row_slice_range, sync_list_rows,
};
use crate::ui::services::AppServices;

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(30);
pub(super) const CHIP_ROW_HEIGHT_PX: f32 = 28.0;

pub(super) fn truncate_chip_label(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

/// Standalone GPUI entity managing the local Bookmarks workspace.
pub struct BookmarksView {
    pub(super) services: Entity<AppServices>,
    pub(super) filter: FilterState,
    pub(super) illust_indices: Arc<[u32]>,
    pub(super) unfiltered_tags: Arc<[IndexedTagEntry]>,
    pub(super) visible_tags: Arc<[IndexedTagEntry]>,
    pub(super) unfiltered_artists: Arc<[IndexedArtistEntry]>,
    pub(super) visible_artists: Arc<[IndexedArtistEntry]>,
    total_count: usize,
    search_debounce_task: Option<Task<()>>,
    pub(super) search_input: Entity<InputState>,
    pub(super) tag_search_input: Entity<InputState>,
    pub(super) artist_search_input: Entity<InputState>,
    pub(super) sort_select: Entity<SelectState<Vec<&'static str>>>,
    pub(super) tag_list_scroll: UniformListScrollHandle,
    pub(super) artist_list_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    synced_grid_rows: usize,
    last_tile_px: f32,
    focused_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavEvent> for BookmarksView {}

impl BookmarksView {
    const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, illust_id, _, cx| {
            let context = this.capture_context(illust_id, cx);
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
        favorite: |_, illust_id, _, cx| {
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: None,
                add_if_unbookmarked: false,
            });
        },
        edit: |_, illust_id, _, cx| {
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: None,
                add_if_unbookmarked: false,
            });
        },
    };

    #[must_use]
    pub fn new(
        services: Entity<AppServices>,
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
        let artist_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter artists…"));

        let sort_labels: Vec<&'static str> =
            SortOrder::ALL.iter().map(|sort| sort.label()).collect();
        let sort_select =
            cx.new(|cx| SelectState::new(sort_labels, Some(IndexPath::default()), window, cx));

        let services_sub = cx.subscribe(&services, Self::on_app_event);
        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_input_event);
        let tag_search_sub =
            cx.subscribe_in(&tag_search_input, window, Self::on_tag_search_input_event);
        let artist_search_sub = cx.subscribe_in(
            &artist_search_input,
            window,
            Self::on_artist_search_input_event,
        );
        let sort_sub = cx.subscribe_in(&sort_select, window, Self::on_sort_select_event);

        Self {
            services,
            filter: FilterState::default(),
            illust_indices: Arc::from([]),
            unfiltered_tags: Arc::from([]),
            visible_tags: Arc::from([]),
            unfiltered_artists: Arc::from([]),
            visible_artists: Arc::from([]),
            total_count: 0,
            search_debounce_task: None,
            search_input,
            tag_search_input,
            artist_search_input,
            sort_select,
            tag_list_scroll: UniformListScrollHandle::new(),
            artist_list_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_grid_rows: 0,
            last_tile_px: 150.0,
            focused_index: None,
            _subscriptions: vec![
                services_sub,
                search_sub,
                tag_search_sub,
                artist_search_sub,
                sort_sub,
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
            AppEvent::IndexReloaded => self.apply_grid_filter(false, cx),
            AppEvent::SyncUpdated | AppEvent::SessionUpdated => cx.notify(),
            AppEvent::SessionSignedOut => {
                self.search_debounce_task = None;
                self.focused_index = None;
                cx.notify();
            }
            _ => {}
        }
    }

    #[must_use]
    pub const fn total_count(&self) -> usize {
        self.total_count
    }

    #[must_use]
    pub fn illust_count(&self) -> usize {
        self.illust_indices.len()
    }

    #[must_use]
    pub const fn last_tile_px(&self) -> f32 {
        self.last_tile_px
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }

    pub fn set_focused_index(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_index != index {
            self.focused_index = index;
            cx.notify();
        }
    }

    pub fn reveal_index(&self, index: usize) {
        let row = index / GRID_COLUMNS;
        self.content_scroll
            .scroll_to_reveal_item(row.saturating_add(1));
    }

    #[must_use]
    pub fn illust_id_at(&self, index: usize, cx: &App) -> Option<i64> {
        let illust_idx = *self.illust_indices.get(index)?;
        self.services
            .read(cx)
            .index
            .as_ref()?
            .illust(illust_idx)
            .map(|c| c.id)
    }

    #[must_use]
    pub fn artist_id_at(&self, index: usize, cx: &App) -> Option<i64> {
        let illust_idx = *self.illust_indices.get(index)?;
        self.services
            .read(cx)
            .index
            .as_ref()?
            .illust(illust_idx)
            .map(|c| c.user_id)
    }

    #[must_use]
    pub fn capture_context(&self, illust_id: i64, cx: &App) -> Option<Arc<[ContextIllustItem]>> {
        let index = self.services.read(cx).index.clone()?;
        let indices = &self.illust_indices;
        let pos = indices
            .iter()
            .position(|&idx| index.illust(idx).is_some_and(|c| c.id == illust_id))?;
        let start = pos.saturating_sub(500);
        let end = pos.saturating_add(501).min(indices.len());
        let slice = indices.get(start..end)?;
        let items: Vec<ContextIllustItem> = slice
            .iter()
            .filter_map(|&idx| {
                let card = index.illust(idx)?;
                Some(ContextIllustItem {
                    id: card.id,
                    thumb_url: card.square_medium_url.clone(),
                })
            })
            .collect();
        Some(Arc::from(items))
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
                self.search_debounce_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.filter.search_query != value {
                            this.filter.search_query = value;
                            this.on_filter_changed(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => {
                self.search_debounce_task = None;
                if self.filter.search_query != value {
                    self.filter.search_query = value;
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
            if self.filter.tag_search_query != value {
                self.filter.tag_search_query = value;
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
            if self.filter.artist_search_query != value {
                self.filter.artist_search_query = value;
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
            && self.filter.sort != sort
        {
            self.filter.sort = sort;
            self.apply_sort_only(cx);
        }
    }

    fn apply_tag_search(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.visible_tags =
                index.filter_tags(&self.unfiltered_tags, &self.filter.tag_search_query);
        }
        cx.notify();
    }

    fn apply_artist_search(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.visible_artists =
                index.filter_artists(&self.unfiltered_artists, &self.filter.artist_search_query);
        }
        cx.notify();
    }

    fn apply_sort_only(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            self.illust_indices = index.query_illusts_only(&self.filter);
            self.total_count = self.illust_indices.len();
            self.content_scroll.scroll_to(ListOffset::default());
        } else {
            self.services
                .update(cx, |services, cx| services.schedule_index_reload(cx));
        }
        cx.notify();
    }

    fn apply_grid_filter(&mut self, reset_scroll: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.services.read(cx).index.clone() {
            let result = index.query(&self.filter);
            self.illust_indices = result.illust_indices;
            self.total_count = self.illust_indices.len();
            self.unfiltered_tags = result.unfiltered_tags;
            self.visible_tags =
                index.filter_tags(&self.unfiltered_tags, &self.filter.tag_search_query);
            self.unfiltered_artists = result.unfiltered_artists;
            self.visible_artists =
                index.filter_artists(&self.unfiltered_artists, &self.filter.artist_search_query);
            if reset_scroll {
                self.content_scroll.scroll_to(ListOffset::default());
            }
        } else {
            self.services
                .update(cx, |services, cx| services.schedule_index_reload(cx));
        }
        cx.notify();
    }

    pub(super) fn on_filter_changed(&mut self, cx: &mut Context<Self>) {
        self.apply_grid_filter(true, cx);
    }

    pub(super) fn toggle_include_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.filter.toggle_include_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.filter.toggle_exclude_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_include_artist(&mut self, user_id: i64, cx: &mut Context<Self>) {
        self.filter.toggle_include_artist(user_id);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_artist(&mut self, user_id: i64, cx: &mut Context<Self>) {
        self.filter.toggle_exclude_artist(user_id);
        self.on_filter_changed(cx);
    }

    /// Resets all search, sort, checkbox, tag, and artist filters back to defaults.
    pub fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_debounce_task = None;
        self.filter.reset();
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

    fn sync_content_list(&mut self, window: &Window) {
        let available_width = central_available_width(window);
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.illust_indices.len());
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

    fn render_sync_status_line(&self, cx: &Context<Self>) -> AnyElement {
        let (status_summary, has_retry) = {
            let sync = &self.services.read(cx).sync;
            (
                sync.toolbar_summary(self.total_count, Instant::now()),
                sync.retry.is_some(),
            )
        };
        let status_color = if has_retry {
            cx.theme().warning
        } else {
            cx.theme().muted_foreground
        };

        div()
            .w_full()
            .min_w_0()
            .text_xs()
            .text_color(status_color)
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .child(status_summary)
            .into_any_element()
    }

    fn render_grid_row(&self, row_index: usize, tile_px: f32, cx: &Context<Self>) -> AnyElement {
        let range = row_slice_range(row_index, self.illust_indices.len());
        let start_idx = range.start;
        let rendered_count = range.len();
        let mut row = h_flex()
            .w_full()
            .px_4()
            .gap(px(GRID_GAP_PX))
            .pb(px(GRID_GAP_PX));

        let index = self.services.read(cx).index.clone();
        if let (Some(index), Some(slice)) = (index.as_ref(), self.illust_indices.get(range)) {
            for (offset, &illust_idx) in slice.iter().enumerate() {
                if let Some(illust) = index.illust(illust_idx) {
                    let data = CardData::from_local(illust);
                    let item_ix = start_idx.saturating_add(offset);
                    let opts = CardOptions {
                        focused: self.focused_index == Some(item_ix),
                        ..CardOptions::BOOKMARKS
                    };
                    row = row.child(render_illust_card(
                        &data,
                        tile_px,
                        opts,
                        Self::CARD_ACTIONS,
                        cx,
                    ));
                }
            }
        }

        let trailing_spacers = GRID_COLUMNS.saturating_sub(rendered_count);
        for _ in 0..trailing_spacers {
            row = row.child(div().flex_1().min_w_0().h(px(tile_px)));
        }

        row.into_any_element()
    }

    fn render_empty_bookmarks_section(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.illust_indices.is_empty() {
            return None;
        }
        let syncing_snapshot = {
            let sync = &self.services.read(cx).sync;
            sync.syncing.then(|| {
                let status_line = sync
                    .live_status(Instant::now())
                    .unwrap_or_else(|| "Syncing your Pixiv bookmarks…".to_owned());
                let detail_line = if sync.fetched_count > 0 {
                    format!("{status_line} ({} fetched)", sync.fetched_count)
                } else {
                    status_line
                };
                (detail_line, sync.retry.is_some())
            })
        };
        if let Some((detail_line, retry_active)) = syncing_snapshot {
            return Some(
                v_flex()
                    .w_full()
                    .py_12()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(Spinner::new().color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if retry_active {
                                cx.theme().warning
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(detail_line),
                    )
                    .into_any_element(),
            );
        }

        Some(
            v_flex()
                .w_full()
                .py_12()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("No bookmarks match your filters"))
                            .description(EmptyDescription::new().child(
                                "Adjust your search, checkboxes, tag, or artist filters to see results.",
                            )),
                    ),
                )
                .child(
                    Button::new("reset-filters")
                        .primary()
                        .label("Reset filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_filters(window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_controls_header(&self, cx: &Context<Self>) -> AnyElement {
        let banner_error = {
            let services = self.services.read(cx);
            services
                .auth
                .status
                .as_ref()
                .or(services.sync.status.as_ref())
                .or(services.index_status.as_ref())
                .cloned()
        };

        v_flex()
            .w_full()
            .px_4()
            .pt_4()
            .pb_3()
            .gap_3()
            .when_some(banner_error, |col, status| {
                col.child(Alert::error("workspace-status", status))
            })
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1p5()
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap_1()
                                    .child(self.render_sync_status_line(cx))
                                    .child(self.render_toolbar(cx)),
                            )
                            .child(self.render_filter_checkboxes(cx)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap_3()
                            .child(div().flex_1().min_w_0().child(self.render_tag_panel(cx)))
                            .child(div().flex_1().min_w_0().child(self.render_artist_panel(cx))),
                    ),
            )
            .when_some(
                self.render_empty_bookmarks_section(cx),
                ParentElement::child,
            )
            .into_any_element()
    }

    fn render_content_item(
        &self,
        index: usize,
        _window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(row_index) = index.checked_sub(1) else {
            return self.render_controls_header(cx);
        };
        self.render_grid_row(row_index, self.last_tile_px, cx)
    }
}

impl Render for BookmarksView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_content_list(window);

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                list(
                    self.content_scroll.clone(),
                    cx.processor(|this, index, window, cx| {
                        this.render_content_item(index, window, cx)
                    }),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.content_scroll))
    }
}
