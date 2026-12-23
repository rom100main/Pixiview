//! Search page: Illustrations (Pixpedia tag banner, tag suggestions, full filters,
//! non-premium Popular preview, 6-wide grid) and Users (`ArtistRow` list) + Trending landing.
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    alert::Alert,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    input::Input,
    scroll::Scrollbar,
    select::Select,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, list, px,
};

use super::{SearchTab, SearchView};
use crate::pixiv::{SearchDateRange, TrendingTag};
use crate::ui::central_available_width;
use crate::ui::components::artist_row::render_artist_row;
use crate::ui::components::illust_card::{CardData, CardOptions, render_illust_card};
use crate::ui::components::tag_chip::render_tag_chip;
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX, grid_row_count, row_slice_range};

impl SearchView {
    fn emit_open_tag(_this: &mut Self, tag: &str, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(NavEvent::OpenSearchTag(tag.to_owned()));
    }

    fn render_search_tabs(&self, cx: &Context<Self>) -> AnyElement {
        let illust_active = self.state.tab == SearchTab::Illustrations;
        let users_active = self.state.tab == SearchTab::Users;

        let illust_btn = Button::new("search-tab-illusts")
            .small()
            .icon(IconName::Image)
            .label("Illustrations")
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_tab(SearchTab::Illustrations, cx);
            }));
        let users_btn = Button::new("search-tab-users")
            .small()
            .icon(IconName::UserRound)
            .label("Users")
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_tab(SearchTab::Users, cx);
            }));

        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(if illust_active {
                illust_btn.primary()
            } else {
                illust_btn.ghost()
            })
            .child(if users_active {
                users_btn.primary()
            } else {
                users_btn.ghost()
            })
            .into_any_element()
    }

    fn render_pixpedia_banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let info = self.state.tag_info.as_ref()?;
        let pixpedia = info.pixpedia.as_ref()?;

        Some(
            v_flex()
                .w_full()
                .p_3()
                .gap_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.35))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .when_some(pixpedia.image_url.as_ref(), |row, url| {
                            row.child(
                                div()
                                    .size(px(64.))
                                    .flex_shrink_0()
                                    .rounded(cx.theme().radius)
                                    .overflow_hidden()
                                    .bg(cx.theme().muted)
                                    .child(
                                        img(SharedString::from(url.clone()))
                                            .size_full()
                                            .rounded(cx.theme().radius)
                                            .object_fit(ObjectFit::Cover),
                                    ),
                            )
                        })
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .text_base()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(format!("#{}", pixpedia.tag)),
                                )
                                .when_some(info.translated_name.as_ref(), |col, translated| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(translated.clone()),
                                    )
                                }),
                        ),
                )
                .when_some(pixpedia.abstract_text.as_ref(), |col, desc| {
                    col.child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc.clone()),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_tag_suggestions(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let mut pills: Vec<(String, Option<String>)> =
            self.state.tag_info.as_ref().map_or_default(|info| {
                info.related_tags
                    .iter()
                    .take(18)
                    .map(|t| (t.name.clone(), t.translated_name.clone()))
                    .collect()
            });

        if pills.is_empty() && !self.state.fallback_tags.is_empty() {
            pills = self
                .state
                .fallback_tags
                .iter()
                .take(12)
                .map(|t| (t.name.clone(), t.translated_name.clone()))
                .collect();
        }
        if pills.is_empty() {
            return None;
        }

        let mut row = h_flex().w_full().flex_wrap().items_center().gap_1p5();
        for (ix, (name, translated)) in pills.into_iter().enumerate() {
            row = row.child(render_tag_chip(
                SharedString::from(format!("related-tag-{ix}")),
                &name,
                translated.as_deref(),
                Self::emit_open_tag,
                cx,
            ));
        }
        Some(row.into_any_element())
    }

    fn render_search_filters(&self, cx: &Context<Self>) -> AnyElement {
        let is_custom = self.state.query.date_range == SearchDateRange::Custom;
        let mut bar = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(136.))
                    .child(Select::new(&self.controls.target_select)),
            )
            .child(
                div()
                    .w(px(124.))
                    .child(Select::new(&self.controls.work_type_select)),
            )
            .child(
                div()
                    .w(px(132.))
                    .child(Select::new(&self.controls.date_range_select)),
            )
            .child(
                div()
                    .w(px(116.))
                    .child(Select::new(&self.controls.rating_select)),
            )
            .child(
                div()
                    .w(px(144.))
                    .child(Select::new(&self.controls.popularity_select)),
            )
            .child(
                div()
                    .w(px(110.))
                    .child(Select::new(&self.controls.sort_select)),
            );

        if is_custom {
            bar = bar
                .child(
                    div()
                        .w(px(130.))
                        .child(Input::new(&self.controls.custom_start_input)),
                )
                .child(
                    div()
                        .w(px(130.))
                        .child(Input::new(&self.controls.custom_end_input)),
                )
                .child(
                    Button::new("search-apply-custom-dates")
                        .small()
                        .primary()
                        .label("Apply")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_search_illusts(false, cx);
                        })),
                );
        }

        v_flex()
            .w_full()
            .gap_1p5()
            .child(bar)
            .when(self.state.query.uses_popular_preview(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Showing Pixiv Popular preview (non-premium). Tip: pick a popularity tag like 1,000+ users with Newest sort for deeper browsing.",
                        ),
                )
            })
            .into_any_element()
    }

    fn render_trending_tag_card(
        ix: usize,
        trend: &TrendingTag,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tag = trend.tag.clone();
        let illust_id = trend.illust.id;
        let illust_tooltip = if trend.illust.title.trim().is_empty() {
            "Open illustration".to_owned()
        } else {
            format!("Open illustration: {}", trend.illust.title)
        };
        let thumb = if trend.illust.image_urls.square_medium.is_empty() {
            trend.illust.image_urls.medium.clone()
        } else {
            trend.illust.image_urls.square_medium.clone()
        };
        let radius = cx.theme().radius;
        let group_name = SharedString::from(format!("trending-card-{ix}"));
        let open_illust_btn = Button::new(SharedString::from(format!("trending-open-illust-{ix}")))
            .ghost()
            .xsmall()
            .rounded_full()
            .bg(cx.theme().background.opacity(0.82))
            .icon(IconName::Image)
            .tooltip(illust_tooltip)
            .accessibility_label("Open illustration")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                cx.emit(NavEvent::OpenPage {
                    page: Page::IllustDetail(illust_id),
                    detail_context: this.context_list_for(illust_id),
                });
            }));

        div()
            .id(SharedString::from(format!("trending-tag-{ix}")))
            .group(group_name.clone())
            .w(px(148.))
            .h(px(148.))
            .relative()
            .rounded(radius)
            .overflow_hidden()
            .bg(cx.theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(NavEvent::OpenSearchTag(tag.clone()));
            }))
            .child(
                img(SharedString::from(thumb))
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .top_1p5()
                    .right_1p5()
                    .opacity(0.0)
                    .group_hover(group_name, |style| style.opacity(1.0))
                    .child(open_illust_btn),
            )
            .child(
                v_flex()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .rounded_b(radius)
                    .px_2()
                    .py_1p5()
                    .bg(cx.theme().background.opacity(0.82))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(format!("#{}", trend.tag)),
                    )
                    .when_some(trend.translated_name.as_ref(), |col, en| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(en.clone()),
                        )
                    }),
            )
            .when(focused, |card| {
                card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .border_2()
                        .border_color(cx.theme().primary),
                )
            })
            .into_any_element()
    }

    fn render_trending_landing(&self, cx: &Context<Self>) -> AnyElement {
        let section = v_flex().w_full().gap_3().child(
            div()
                .text_base()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Trending tags"),
        );

        if self.state.trending_req.is_loading() && self.state.trending.is_empty() {
            return section
                .child(
                    h_flex()
                        .w_full()
                        .py_10()
                        .justify_center()
                        .gap_2()
                        .child(Spinner::new().color(cx.theme().primary))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Loading trending tags…"),
                        ),
                )
                .into_any_element();
        }

        let mut wrap = h_flex().w_full().flex_wrap().gap_2p5();
        for (ix, trend) in self.state.trending.iter().enumerate() {
            let focused = self.focused_index == Some(ix);
            wrap = wrap.child(Self::render_trending_tag_card(ix, trend, focused, cx));
        }

        section.child(wrap).into_any_element()
    }

    fn render_search_illusts_header(&self, cx: &Context<Self>) -> AnyElement {
        let mut header = v_flex()
            .w_full()
            .px_4()
            .pt_4()
            .pb_3()
            .gap_3()
            .child(self.render_search_tabs(cx));

        if self.state.query.word.trim().is_empty() {
            return header
                .child(self.render_trending_landing(cx))
                .into_any_element();
        }

        if let Some(error) = self.state.illusts.error() {
            header = header.child(Alert::error("search-illust-err", error.to_owned()));
        }
        if let Some(banner) = self.render_pixpedia_banner(cx) {
            header = header.child(banner);
        }
        if let Some(suggestions) = self.render_tag_suggestions(cx) {
            header = header.child(suggestions);
        }
        header = header.child(self.render_search_filters(cx));

        if self.state.illusts.is_loading() && self.state.illusts.items.is_empty() {
            header = header.child(
                v_flex()
                    .w_full()
                    .py_12()
                    .items_center()
                    .gap_3()
                    .child(Spinner::new().color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Searching illustrations…"),
                    ),
            );
        } else if !self.state.illusts.is_loading()
            && self.state.illusts.items.is_empty()
            && self.state.illusts.error().is_none()
        {
            header = header.child(
                v_flex().w_full().py_12().items_center().child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("No matching illustrations"))
                            .description(EmptyDescription::new().child(
                                "Try broadening your search filters or picking a related tag above.",
                            )),
                    ),
                ),
            );
        }

        header.into_any_element()
    }

    fn render_search_illust_row(&self, row_index: usize, cx: &Context<Self>) -> AnyElement {
        let tile_px = self.state.illusts.last_tile_px;
        let total = self.state.illusts.items.len();
        let total_rows = grid_row_count(total);

        if row_index.saturating_add(2) >= total_rows
            && self.state.illusts.has_next_page()
            && !self.state.illusts.is_busy()
        {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.run_search_illusts(true, cx);
                });
            })
            .detach();
        }

        let range = row_slice_range(row_index, total);
        let start_idx = range.start;
        let rendered_count = range.len();
        let mut row = h_flex()
            .w_full()
            .px_4()
            .gap(px(GRID_GAP_PX))
            .pb(px(GRID_GAP_PX));

        if let Some(slice) = self.state.illusts.items.get(range) {
            for (offset, illust) in slice.iter().enumerate() {
                let data = CardData::from_remote(illust);
                let item_ix = start_idx.saturating_add(offset);
                let opts = CardOptions {
                    focused: self.focused_index == Some(item_ix),
                    id_prefix: "search",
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
        for _ in 0..GRID_COLUMNS.saturating_sub(rendered_count) {
            row = row.child(div().flex_1().min_w_0());
        }

        let is_last = row_index.saturating_add(1) == total_rows;
        v_flex()
            .w_full()
            .child(row)
            .when(is_last && self.state.illusts.is_loading_more(), |col| {
                    col.child(
                        h_flex()
                            .w_full()
                            .py_4()
                            .justify_center()
                            .child(Spinner::new().color(cx.theme().primary)),
                    )
                },
            )
            .into_any_element()
    }

    fn render_search_users_header(&self, cx: &Context<Self>) -> AnyElement {
        let mut header = v_flex()
            .w_full()
            .px_4()
            .pt_4()
            .pb_3()
            .gap_3()
            .child(self.render_search_tabs(cx));

        if self.state.query.word.trim().is_empty() {
            return header
                .child(
                    Empty::new().p_6().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("Search for artists"))
                            .description(EmptyDescription::new().child(
                                "Type an artist name or handle in the top search bar and press Enter.",
                            )),
                    ),
                )
                .into_any_element();
        }

        if let Some(error) = self.state.users.error() {
            header = header.child(Alert::error("search-user-err", error.to_owned()));
        }

        if self.state.users.is_loading() && self.state.users.items.is_empty() {
            header = header.child(
                v_flex()
                    .w_full()
                    .py_12()
                    .items_center()
                    .gap_3()
                    .child(Spinner::new().color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Searching artists…"),
                    ),
            );
        } else if !self.state.users.is_loading()
            && self.state.users.items.is_empty()
            && self.state.users.error().is_none()
        {
            header = header.child(
                v_flex().w_full().py_12().items_center().child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("No matching artists"))
                            .description(EmptyDescription::new().child("Try a different name.")),
                    ),
                ),
            );
        }

        header.into_any_element()
    }

    fn render_search_user_row(&self, user_idx: usize, cx: &Context<Self>) -> AnyElement {
        let total = self.state.users.items.len();
        if user_idx.saturating_add(3) >= total
            && self.state.users.has_next_page()
            && !self.state.users.is_busy()
        {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.run_search_users(true, cx);
                });
            })
            .detach();
        }
        let Some(preview) = self.state.users.items.get(user_idx) else {
            return div().into_any_element();
        };
        let followed = self
            .services
            .read(cx)
            .is_artist_followed(preview.user.id, preview.user.is_followed);
        let focused = self.focused_index == Some(user_idx);
        let is_last = user_idx.saturating_add(1) == total;
        v_flex()
            .w_full()
            .child(render_artist_row(
                preview,
                followed,
                focused,
                self.state.users.last_tile_px,
                "search-u",
                Self::ARTIST_ROW_ACTIONS,
                cx,
            ))
            .when(is_last && self.state.users.is_loading_more(), |col| {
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

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.state.sync_lists(central_available_width(window));
        match self.state.tab {
            SearchTab::Illustrations => {
                let scroll = self.state.illusts.scroll.clone();
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(
                        list(
                            scroll.clone(),
                            cx.processor(|this, index: usize, _, cx| {
                                let Some(row_index) = index.checked_sub(1) else {
                                    return this.render_search_illusts_header(cx);
                                };
                                this.render_search_illust_row(row_index, cx)
                            }),
                        )
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&scroll))
                    .into_any_element()
            }
            SearchTab::Users => {
                let scroll = self.state.users.scroll.clone();
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(
                        list(
                            scroll.clone(),
                            cx.processor(|this, index: usize, _, cx| {
                                let Some(user_idx) = index.checked_sub(1) else {
                                    return this.render_search_users_header(cx);
                                };
                                this.render_search_user_row(user_idx, cx)
                            }),
                        )
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&scroll))
                    .into_any_element()
            }
        }
    }
}
