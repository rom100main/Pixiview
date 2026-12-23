//! Home (Discovery), Rankings (14 regular + R-18 tabs), and Following Feed GPUI entity.
use std::sync::Arc;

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
    AnyElement, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div, list, px,
};

use crate::pixiv::{FollowRestrict, PixivIllust, RankingMode};
use crate::ui::central_available_width;
use crate::ui::components::illust_card::{CardActions, CardData, CardOptions, render_illust_card};
use crate::ui::components::remote_feed::{FeedKind, RemoteFeeds, fetch_with_session_refresh};
use crate::ui::events::{AppEvent, NavEvent};
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX, grid_row_count, row_slice_range};
use crate::ui::services::AppServices;

/// Standalone GPUI entity managing Home, Rankings, and Following feeds.
pub struct FeedsView {
    services: Entity<AppServices>,
    active_kind: FeedKind,
    feeds: RemoteFeeds,
    focused_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavEvent> for FeedsView {}

impl FeedsView {
    const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, illust_id, _, cx| {
            let context = this.context_list(this.active_kind);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: Some(context),
            });
        },
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        favorite: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            let add_if_unbookmarked = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
            if add_if_unbookmarked {
                this.set_bookmarked_flag(illust_id, true);
                cx.notify();
            }
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked,
            });
        },
        edit: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked: false,
            });
        },
    };

    #[must_use]
    pub fn new(services: Entity<AppServices>, cx: &mut Context<Self>) -> Self {
        let services_sub = cx.subscribe(&services, Self::on_app_event);
        Self {
            services,
            active_kind: FeedKind::Home,
            feeds: RemoteFeeds::default(),
            focused_index: None,
            _subscriptions: vec![services_sub],
        }
    }

    fn on_app_event(
        &mut self,
        _services: Entity<AppServices>,
        event: &AppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            AppEvent::SessionSignedOut => {
                self.feeds.clear_all();
                self.focused_index = None;
                cx.notify();
            }
            AppEvent::BookmarkMutated {
                illust_id,
                bookmarked,
            } if self.set_bookmarked_flag(*illust_id, *bookmarked) => {
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn set_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) -> bool {
        let a = self.feeds.home.set_bookmarked_flag(illust_id, bookmarked);
        let b = self
            .feeds
            .rankings
            .set_bookmarked_flag(illust_id, bookmarked);
        let c = self.feeds.feed.set_bookmarked_flag(illust_id, bookmarked);
        a || b || c
    }

    pub fn activate(&mut self, kind: FeedKind, cx: &mut Context<Self>) {
        self.active_kind = kind;
        self.ensure_loaded(kind, cx);
        cx.notify();
    }

    pub fn ensure_loaded(&mut self, kind: FeedKind, cx: &mut Context<Self>) {
        let state = self.feeds.get(kind);
        if state.loaded_once || state.is_loading() {
            return;
        }
        self.load_feed(kind, false, cx);
    }

    pub fn set_focused_index(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_index != index {
            self.focused_index = index;
            cx.notify();
        }
    }

    pub fn reveal_index(&self, kind: FeedKind, index: usize) {
        let row = index / GRID_COLUMNS;
        self.feeds
            .get(kind)
            .scroll
            .scroll_to_reveal_item(row.saturating_add(1));
    }

    #[must_use]
    pub fn item_count(&self, kind: FeedKind) -> usize {
        self.feeds.get(kind).items.len()
    }

    #[must_use]
    pub fn illust_at(&self, kind: FeedKind, index: usize) -> Option<&PixivIllust> {
        self.feeds.get(kind).items.get(index)
    }

    #[must_use]
    pub fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        for slice in [
            &self.feeds.home.items,
            &self.feeds.rankings.items,
            &self.feeds.feed.items,
        ] {
            if let Some(found) = slice.iter().find(|i| i.id == illust_id) {
                return Some(found.clone());
            }
        }
        None
    }

    #[must_use]
    pub fn context_list(&self, kind: FeedKind) -> Arc<[ContextIllustItem]> {
        Arc::from(
            self.feeds
                .get(kind)
                .items
                .iter()
                .map(ContextIllustItem::from_remote)
                .collect::<Vec<_>>(),
        )
    }

    #[must_use]
    pub const fn ranking_r18(&self) -> bool {
        self.feeds.ranking_r18
    }

    #[must_use]
    pub const fn ranking_mode(&self) -> RankingMode {
        self.feeds.ranking_mode
    }

    #[must_use]
    pub const fn feed_restrict(&self) -> FollowRestrict {
        self.feeds.feed_restrict
    }

    pub fn load_feed(&mut self, kind: FeedKind, load_more: bool, cx: &mut Context<Self>) {
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };

        let ranking_mode = self.feeds.ranking_mode;
        let feed_restrict = self.feeds.feed_restrict;
        let state = self.feeds.get_mut(kind);

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = state.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (state.reset_for_reload(), None)
        };

        cx.notify();

        state.request.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let cursor = next_url.clone();
                let client = client.clone();
                async move {
                    match kind {
                        FeedKind::Home => {
                            client
                                .recommended_illusts_page(&token, cursor.as_deref())
                                .await
                        }
                        FeedKind::Rankings => {
                            client
                                .ranking_illusts_page(&token, ranking_mode, None, cursor.as_deref())
                                .await
                        }
                        FeedKind::Feed => {
                            client
                                .follow_illusts_page(&token, feed_restrict, cursor.as_deref())
                                .await
                        }
                    }
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                let state = this.feeds.get_mut(kind);
                if !state.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => state.apply_page(page.illusts, page.next_url, !load_more, |i| i.id),
                    Err(error) if error.requires_reauth() => {
                        state.request.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        state.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn select_ranking_mode(&mut self, mode: RankingMode, cx: &mut Context<Self>) {
        if self.feeds.ranking_mode == mode && self.feeds.rankings.loaded_once {
            return;
        }
        self.feeds.ranking_mode = mode;
        self.load_feed(FeedKind::Rankings, false, cx);
    }

    pub fn select_ranking_scope_and_mode(
        &mut self,
        r18: bool,
        mode: RankingMode,
        cx: &mut Context<Self>,
    ) {
        if self.feeds.ranking_r18 == r18
            && self.feeds.ranking_mode == mode
            && self.feeds.rankings.loaded_once
        {
            return;
        }
        self.feeds.ranking_r18 = r18;
        self.feeds.ranking_mode = mode;
        self.load_feed(FeedKind::Rankings, false, cx);
    }

    pub fn select_ranking_r18(&mut self, r18: bool, cx: &mut Context<Self>) {
        if self.feeds.ranking_r18 == r18 {
            return;
        }
        self.feeds.ranking_r18 = r18;
        let default_mode = if r18 {
            RankingMode::DayR18
        } else {
            RankingMode::Day
        };
        self.feeds.ranking_mode = default_mode;
        self.load_feed(FeedKind::Rankings, false, cx);
    }

    pub fn select_feed_restrict(&mut self, restrict: FollowRestrict, cx: &mut Context<Self>) {
        if self.feeds.feed_restrict == restrict && self.feeds.feed.loaded_once {
            return;
        }
        self.feeds.feed_restrict = restrict;
        self.load_feed(FeedKind::Feed, false, cx);
    }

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
                this.load_feed(kind, false, cx);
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
                    this.load_feed(kind, true, cx);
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
                    focused: self.focused_index == Some(item_ix),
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
}

impl Render for FeedsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = central_available_width(window);
        let kind = self.active_kind;
        self.feeds.get_mut(kind).sync_illust_grid(width);
        let scroll = self.feeds.get(kind).scroll.clone();

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .size_full()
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
    }
}
