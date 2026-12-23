//! Local Bookmarks page: scrollable search/filter/tag/artist header (item 0)
//! paired with the 6-wide virtualized illustration grid (items `1..=row_count`).
mod artist_panel;
mod filters;
mod tag_panel;
mod toolbar;

use std::time::Instant;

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
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, list, px};

use crate::ui::WorkspaceView;
use crate::ui::components::illust_card::{CardData, CardOptions, render_illust_card};
use crate::ui::keyboard::KeyboardRegion;
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX, row_slice_range};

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

impl WorkspaceView {
    fn render_sync_status_line(&self, cx: &Context<Self>) -> AnyElement {
        let sync = &self.services.read(cx).sync;
        let status_summary = sync.toolbar_summary(self.browse.total_count, Instant::now());
        let status_color = if sync.retry.is_some() {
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
        let range = row_slice_range(row_index, self.browse.illust_indices.len());
        let start_idx = range.start;
        let rendered_count = range.len();
        let mut row = h_flex()
            .w_full()
            .px_4()
            .gap(px(GRID_GAP_PX))
            .pb(px(GRID_GAP_PX));

        if let (Some(index), Some(slice)) = (
            self.services.read(cx).index.as_ref(),
            self.browse.illust_indices.get(range),
        ) {
            for (offset, &illust_idx) in slice.iter().enumerate() {
                if let Some(illust) = index.illust(illust_idx) {
                    let data = CardData::from_local(illust);
                    let item_ix = start_idx.saturating_add(offset);
                    let opts = CardOptions {
                        focused: self.keyboard.is_focused(KeyboardRegion::Content, item_ix),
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
        if !self.browse.illust_indices.is_empty() {
            return None;
        }
        let sync = &self.services.read(cx).sync;
        if sync.syncing {
            let status_line = sync
                .live_status(Instant::now())
                .unwrap_or_else(|| "Syncing your Pixiv bookmarks…".to_owned());
            let detail_line = if sync.fetched_count > 0 {
                format!("{status_line} ({} fetched)", sync.fetched_count)
            } else {
                status_line
            };
            let retry_active = sync.retry.is_some();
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

    pub(in crate::ui) fn render_scrollable_workspace(&self, cx: &Context<Self>) -> AnyElement {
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
