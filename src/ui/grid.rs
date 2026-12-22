//! Scrollable workspace content list combining the top search/filter/tag controls (item 0)
//! with the 6-wide virtualized illustration grid rows (items `1..=row_count`).
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme,
    alert::Alert,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, list, px,
};

use super::WorkspaceView;
use super::navigation::Page;
use super::projection::{GRID_COLUMNS, GRID_GAP_PX, row_slice_range};
use crate::db::IllustCard;

impl WorkspaceView {
    fn render_illust_card(illust: &IllustCard, tile_px: f32, cx: &Context<Self>) -> AnyElement {
        let image_url = SharedString::from(illust.square_medium_url.clone());
        let illust_id = illust.id;
        let radius = cx.theme().radius;

        div()
            .id(SharedString::from(format!("bookmark-card-{illust_id}")))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(tile_px))
            .rounded(radius)
            .overflow_hidden()
            .bg(cx.theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.navigate_to(Page::IllustDetail(illust_id), cx);
            }))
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
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    }

    fn render_grid_row(&self, row_index: usize, tile_px: f32, cx: &Context<Self>) -> AnyElement {
        let range = row_slice_range(row_index, self.browse.illust_indices.len());
        let rendered_count = range.len();
        let mut row = h_flex()
            .w_full()
            .px_4()
            .gap(px(GRID_GAP_PX))
            .pb(px(GRID_GAP_PX));

        if let (Some(index), Some(slice)) = (
            self.browse.index.as_ref(),
            self.browse.illust_indices.get(range),
        ) {
            for &illust_idx in slice {
                if let Some(illust) = index.illust(illust_idx) {
                    row = row.child(Self::render_illust_card(illust, tile_px, cx));
                }
            }
        }

        let trailing_spacers = GRID_COLUMNS.saturating_sub(rendered_count);
        for _ in 0..trailing_spacers {
            row = row.child(div().flex_1().min_w_0().h(px(tile_px)));
        }

        row.into_any_element()
    }

    fn render_controls_header(&self, cx: &Context<Self>) -> AnyElement {
        let banner_error = self
            .auth
            .status
            .as_ref()
            .or(self.sync.status.as_ref())
            .or(self.browse.status.as_ref())
            .cloned();

        let empty_section = if self.browse.illust_indices.is_empty() {
            if self.sync.syncing {
                let status_line = self
                    .sync
                    .live_status(Instant::now())
                    .unwrap_or_else(|| "Syncing your Pixiv bookmarks…".to_owned());
                let detail_line = if self.sync.fetched_count > 0 {
                    format!("{status_line} ({} fetched)", self.sync.fetched_count)
                } else {
                    status_line
                };
                Some(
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
                                .text_color(if self.sync.retry.is_some() {
                                    cx.theme().warning
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(detail_line),
                        )
                        .into_any_element(),
                )
            } else {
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
                                    .title(
                                        EmptyTitle::new().child("No bookmarks match your filters"),
                                    )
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
                        .into_any_element(),
                )
            }
        } else {
            None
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
            .child(self.render_toolbar(cx))
            .child(self.render_filter_checkboxes(cx))
            .child(self.render_tag_panel(cx))
            .when_some(empty_section, ParentElement::child)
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

    pub(super) fn render_scrollable_workspace(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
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
            .into_any_element()
    }
}
