//! 6-wide virtualized illustration grid with square rounded artwork cards.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    AnyElement, Context, IntoElement, ObjectFit, ParentElement, SharedString, Styled, StyledImage,
    Window, div, img, px, uniform_list,
};

use super::WorkspaceView;
use super::projection::{
    GRID_COLUMNS, GRID_GAP_PX, compute_tile_px, grid_row_count, row_slice_range,
};
use crate::db::IllustCard;

/// Horizontal padding (`p_4` left + right = 32px) plus vertical scrollbar gutter (16px).
const GRID_CHROME_WIDTH_PX: f32 = 48.0;

impl WorkspaceView {
    fn render_illust_card(illust: &IllustCard, tile_px: f32, cx: &Context<Self>) -> AnyElement {
        let image_url = SharedString::from(illust.square_medium_url.clone());

        div()
            .relative()
            .size(px(tile_px))
            .flex_shrink_0()
            .rounded_lg()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .child(
                h_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().muted_foreground.opacity(0.45))
                    .child(IconName::Image),
            )
            .child(
                img(image_url)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    }

    fn render_grid_row(&self, row_index: usize, tile_px: f32, cx: &Context<Self>) -> AnyElement {
        let range = row_slice_range(row_index, self.browse.illusts.len());
        let rendered_count = range.len();
        let mut row = h_flex().w_full().gap(px(GRID_GAP_PX)).pb(px(GRID_GAP_PX));

        if let Some(slice) = self.browse.illusts.get(range) {
            for illust in slice {
                row = row.child(Self::render_illust_card(illust, tile_px, cx));
            }
        }

        let trailing_spacers = GRID_COLUMNS.saturating_sub(rendered_count);
        for _ in 0..trailing_spacers {
            row = row.child(div().size(px(tile_px)).flex_shrink_0());
        }

        row.into_any_element()
    }

    pub(super) fn render_illust_grid(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let total = self.browse.illusts.len();
        if total == 0 {
            if self.sync.syncing {
                return v_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(Spinner::new().color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "Syncing your Pixiv bookmarks… ({} fetched)",
                                self.sync.fetched_count
                            )),
                    )
                    .into_any_element();
            }

            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("No bookmarks match your filters"))
                            .description(EmptyDescription::new().child(
                                "Adjust your search, checkboxes, or tag filters to see results.",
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
                .into_any_element();
        }

        let viewport_width: f32 = window.viewport_size().width.into();
        let available_width = (viewport_width - GRID_CHROME_WIDTH_PX).max(0.0);
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(total);

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                uniform_list(
                    "illust-grid",
                    row_count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .map(|row_index| this.render_grid_row(row_index, tile_px, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.grid_scroll)
                .size_full(),
            )
            .child(Scrollbar::vertical(&self.grid_scroll))
            .into_any_element()
    }
}
