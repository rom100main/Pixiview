//! Home (Discovery), Rankings (14 regular + R-18 tabs), and Following Feed pages.
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Sizable,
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
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, list, px,
};

use crate::pixiv::{FollowRestrict, RankingMode};
use crate::ui::WorkspaceView;
use crate::ui::components::illust_card::{CardData, CardOptions, render_illust_card};
use crate::ui::components::remote_feed::FeedKind;
use crate::ui::keyboard::KeyboardRegion;
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX, grid_row_count, row_slice_range};

impl WorkspaceView {
    fn render_rankings_header(&self, refresh_btn: Button, cx: &Context<Self>) -> AnyElement {
        let is_r18 = self.feeds.ranking_r18;
        let modes = if is_r18 {
            RankingMode::R18
        } else {
            RankingMode::GENERAL
        };
        let mut tabs = h_flex().w_full().flex_wrap().items_center().gap_1p5();
        for &mode in modes {
            let selected = self.feeds.ranking_mode == mode;
            let btn = Button::new(SharedString::from(format!(
                "rank-tab-{}",
                mode.as_api_str()
            )))
            .small()
            .label(mode.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_ranking_mode(mode, cx);
            }));
            tabs = tabs.child(if selected { btn.primary() } else { btn.ghost() });
        }

        let general_btn = Button::new("rank-scope-general")
            .small()
            .label("All-ages")
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_ranking_r18(false, cx);
            }));
        let r18_btn = Button::new("rank-scope-r18")
            .small()
            .label("R-18")
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_ranking_r18(true, cx);
            }));

        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child("Rankings"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(if is_r18 {
                                        general_btn.ghost()
                                    } else {
                                        general_btn.primary()
                                    })
                                    .child(if is_r18 {
                                        r18_btn.primary()
                                    } else {
                                        r18_btn.ghost()
                                    }),
                            ),
                    )
                    .child(refresh_btn),
            )
            .child(tabs)
            .into_any_element()
    }

    fn render_follow_feed_header(&self, refresh_btn: Button, cx: &Context<Self>) -> AnyElement {
        let mut scopes = h_flex().items_center().gap_1();
        for &restrict in FollowRestrict::ALL {
            let selected = self.feeds.feed_restrict == restrict;
            let btn = Button::new(SharedString::from(format!(
                "feed-restrict-{}",
                restrict.as_api_str()
            )))
            .small()
            .label(restrict.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_feed_restrict(restrict, cx);
            }));
            scopes = scopes.child(if selected { btn.primary() } else { btn.ghost() });
        }

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child("Following Feed"),
                    )
                    .child(scopes),
            )
            .child(refresh_btn)
            .into_any_element()
    }

    fn render_feed_header(&self, kind: FeedKind, cx: &Context<Self>) -> AnyElement {
        let state = self.feeds.get(kind);
        let refresh_btn = Button::new(SharedString::from(format!("refresh-{kind:?}")))
            .outline()
            .small()
            .icon(IconName::RefreshCw)
            .disabled(state.is_loading())
            .tooltip("Refresh")
            .accessibility_label("Refresh")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.load_remote_feed(kind, false, cx);
            }));

        let mut header = v_flex().w_full().px_4().pt_4().pb_3().gap_3();

        if let Some(error) = state.error() {
            header = header.child(Alert::error(
                SharedString::from(format!("feed-err-{kind:?}")),
                error.to_owned(),
            ));
        }

        match kind {
            FeedKind::Home => {
                header = header.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_lg()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child("Discovery"),
                        )
                        .child(refresh_btn),
                );
            }
            FeedKind::Rankings => {
                header = header.child(self.render_rankings_header(refresh_btn, cx));
            }
            FeedKind::Feed => {
                header = header.child(self.render_follow_feed_header(refresh_btn, cx));
            }
        }

        if state.is_loading() && state.items.is_empty() {
            header = header.child(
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
                            .text_color(cx.theme().muted_foreground)
                            .child("Loading illustrations…"),
                    ),
            );
        } else if !state.is_loading() && state.items.is_empty() && state.error().is_none() {
            header = header.child(
                v_flex()
                    .w_full()
                    .py_12()
                    .items_center()
                    .justify_center()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .title(EmptyTitle::new().child("Nothing here yet"))
                                .description(
                                    EmptyDescription::new()
                                        .child("Try refreshing or selecting another category."),
                                ),
                        ),
                    ),
            );
        }

        header.into_any_element()
    }

    fn render_remote_grid_row(
        &self,
        kind: FeedKind,
        row_index: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = self.feeds.get(kind);
        let tile_px = state.last_tile_px;
        let total = state.items.len();
        let total_rows = grid_row_count(total);

        // Trigger infinite scroll when rendering within 2 rows of the bottom.
        if row_index.saturating_add(2) >= total_rows && state.has_next_page() && !state.is_busy() {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.load_remote_feed(kind, true, cx);
                });
            })
            .detach();
        }

        let range = row_slice_range(row_index, total);
        let start_idx = range.start;
        let rendered_count = range.len();
        let id_prefix = match kind {
            FeedKind::Home => "home",
            FeedKind::Rankings => "rank",
            FeedKind::Feed => "feed",
        };

        let mut row = h_flex()
            .w_full()
            .px_4()
            .gap(px(GRID_GAP_PX))
            .pb(px(GRID_GAP_PX));

        if let Some(slice) = state.items.get(range) {
            for (offset, illust) in slice.iter().enumerate() {
                let data = CardData::from_remote(illust);
                let item_ix = start_idx.saturating_add(offset);
                let rank_badge = (kind == FeedKind::Rankings).then(|| item_ix.saturating_add(1));
                let opts = CardOptions {
                    focused: self.keyboard.is_focused(KeyboardRegion::Content, item_ix),
                    rank_badge,
                    id_prefix,
                    ..CardOptions::BROWSE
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

        let trailing = GRID_COLUMNS.saturating_sub(rendered_count);
        for _ in 0..trailing {
            row = row.child(div().flex_1().min_w_0());
        }

        let is_last_row = row_index.saturating_add(1) == total_rows;
        v_flex()
            .w_full()
            .child(row)
            .when(is_last_row && state.is_loading_more(), |col| {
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

    pub fn render_remote_feed_page(&self, kind: FeedKind, cx: &Context<Self>) -> AnyElement {
        let scroll = self.feeds.get(kind).scroll.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                list(
                    scroll.clone(),
                    cx.processor(move |this, index: usize, _, cx| {
                        let Some(row_index) = index.checked_sub(1) else {
                            return this.render_feed_header(kind, cx);
                        };
                        this.render_remote_grid_row(kind, row_index, cx)
                    }),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
            .into_any_element()
    }
}
