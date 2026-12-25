//! Shared virtualized scrollable list shells, multi-column illustration grid rows,
//! and infinite-scroll prefetch + loading-more footer helpers.
use gpui_kit::component::{ActiveTheme, h_flex, scroll::Scrollbar, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, IntoElement, ListState, ParentElement, Styled, Window, div, list, px,
};

use super::illust_card::{CardActions, CardData, CardOptions, render_illust_card};
use crate::pixiv::PixivIllust;
use crate::ui::async_state::PaginatedList;
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX};

/// Layout configuration for a single multi-column illustration grid row.
#[derive(Clone, Copy, Debug)]
pub struct GridRowSpec {
    pub columns: usize,
    pub gap_px: f32,
    pub tile_px: f32,
    pub focused_index: Option<usize>,
}

impl GridRowSpec {
    /// Standard 6-wide grid row using Pixiview's default column count and gap.
    #[must_use]
    pub const fn six_wide(tile_px: f32, focused_index: Option<usize>) -> Self {
        Self {
            columns: GRID_COLUMNS,
            gap_px: GRID_GAP_PX,
            tile_px,
            focused_index,
        }
    }
}

/// Renders a full-bleed virtualized `list` paired with a vertical [`Scrollbar`].
pub fn render_scrollable_list<V: 'static>(
    scroll: &ListState,
    render_item: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> AnyElement + 'static,
    cx: &Context<V>,
) -> AnyElement {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .size_full()
        .child(list(scroll.clone(), cx.processor(render_item)).size_full())
        .child(Scrollbar::vertical(scroll))
        .into_any_element()
}

/// Renders a virtualized `list` where item `0` is a sticky/scrollable page header
/// and items `1..` map to `row_index = index - 1`.
pub fn render_header_list<V: 'static>(
    scroll: &ListState,
    render_header: impl Fn(&mut V, &mut Window, &mut Context<V>) -> AnyElement + 'static,
    render_row: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> AnyElement + 'static,
    cx: &Context<V>,
) -> AnyElement {
    render_scrollable_list(
        scroll,
        move |this, index, window, cx| {
            let Some(row_index) = index.checked_sub(1) else {
                return render_header(this, window, cx);
            };
            render_row(this, row_index, window, cx)
        },
        cx,
    )
}

/// Spawns `load_more` on the next tick when `row_index` enters the lookahead window of a
/// [`PaginatedList`] that has more pages and is not already busy.
pub fn trigger_prefetch_if_needed<V: 'static, T>(
    row_index: usize,
    total_rows: usize,
    lookahead: usize,
    list: &PaginatedList<T>,
    load_more: impl FnOnce(&mut V, &mut Context<V>) + 'static,
    cx: &Context<V>,
) {
    if row_index.saturating_add(lookahead) >= total_rows && list.has_next_page() && !list.is_busy()
    {
        cx.spawn(async move |this, cx| {
            let _ = this.update(cx, |this, cx| load_more(this, cx));
        })
        .detach();
    }
}

/// Wraps a list row and appends a centered loading spinner below it when it is the last row
/// and a subsequent page is currently loading.
pub fn wrap_load_more_footer<V: 'static>(
    content: AnyElement,
    is_last_row: bool,
    is_loading_more: bool,
    cx: &Context<V>,
) -> AnyElement {
    v_flex()
        .w_full()
        .child(content)
        .when(is_last_row && is_loading_more, |col| {
            col.child(
                h_flex()
                    .w_full()
                    .py_4()
                    .justify_center()
                    .child(Spinner::new().color(cx.theme().primary)),
            )
        })
        .into_any_element()
}

/// Renders one multi-column row of pre-normalized `(item_index, CardData)` entries,
/// padding incomplete trailing rows with equal-flex spacers.
pub fn render_card_data_row<V: 'static>(
    cards: impl IntoIterator<Item = (usize, CardData)>,
    spec: GridRowSpec,
    base_options: CardOptions,
    show_rank: bool,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let mut row = h_flex()
        .w_full()
        .px_4()
        .gap(px(spec.gap_px))
        .pb(px(spec.gap_px));

    let mut rendered = 0_usize;
    for (item_ix, data) in cards {
        rendered = rendered.saturating_add(1);
        let opts = CardOptions {
            focused: spec.focused_index == Some(item_ix),
            rank_badge: show_rank.then(|| item_ix.saturating_add(1)),
            ..base_options
        };
        row = row.child(render_illust_card(&data, spec.tile_px, opts, actions, cx));
    }

    for _ in 0..spec.columns.saturating_sub(rendered) {
        row = row.child(div().flex_1().min_w_0().h(px(spec.tile_px)));
    }

    row.into_any_element()
}

/// Renders one multi-column row from a slice of remote [`PixivIllust`] items.
pub fn render_illust_grid_row<V: 'static>(
    items: &[PixivIllust],
    row_index: usize,
    spec: GridRowSpec,
    base_options: CardOptions,
    show_rank: bool,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let start = row_index.saturating_mul(spec.columns);
    let end = start.saturating_add(spec.columns).min(items.len());
    let slice = items.get(start..end).unwrap_or(&[]);
    let cards = slice
        .iter()
        .enumerate()
        .map(|(offset, illust)| (start.saturating_add(offset), CardData::from_remote(illust)));
    render_card_data_row(cards, spec, base_options, show_rank, actions, cx)
}
