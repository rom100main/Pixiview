//! Artist Profile page: background banner, avatar/name, public + private follow buttons,
//! stats, clickable social links, cleaned description, tabs (`Illustrations`, `Manga`, `Bookmarks`
//! on left; `Similar artist` on right), 6-wide grid without artist footer, and shared `ArtistRow` list.
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    alert::Alert,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, IntoElement, ObjectFit, ParentElement, Render, SharedString, Styled,
    StyledImage, Window, div, img, list, px, rems,
};

use std::collections::HashSet;

use super::{ArtistProfileView, ArtistTab};
use crate::pixiv::{SocialLink, UserDetail, extract_artist_social_links, social_url_dedup_key};
use crate::ui::central_available_width;
use crate::ui::components::artist_row::render_artist_row;
use crate::ui::components::html_text::clean_pixiv_html;
use crate::ui::components::illust_card::{CardData, CardOptions, render_illust_card};
use crate::ui::projection::{GRID_COLUMNS, GRID_GAP_PX, grid_row_count, row_slice_range};

const ARTIST_BANNER_HEIGHT_PX: f32 = 164.0;

impl ArtistProfileView {
    fn render_artist_banner(detail: &UserDetail, cx: &Context<Self>) -> AnyElement {
        let banner_url = detail
            .profile
            .background_image_url
            .as_deref()
            .filter(|u| !u.is_empty());

        let radius = cx.theme().radius;
        div()
            .relative()
            .w_full()
            .h(px(ARTIST_BANNER_HEIGHT_PX))
            .flex_shrink_0()
            .rounded(radius)
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.45))
            .when_some(banner_url, |frame, url| {
                frame.child(
                    img(SharedString::from(url.to_owned()))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Cover),
                )
            })
            .into_any_element()
    }

    fn render_artist_loading_header(cx: &Context<Self>) -> AnyElement {
        let radius = cx.theme().radius;
        let muted_fill = cx.theme().secondary.opacity(0.45);
        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .h(px(ARTIST_BANNER_HEIGHT_PX))
                    .flex_shrink_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(muted_fill)
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(Spinner::new().color(cx.theme().primary))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Loading artist profile…"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(rems(3.5))
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(rems(3.5))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(muted_fill),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(div().w(px(180.)).h_5().rounded_sm().bg(muted_fill))
                            .child(div().w(px(110.)).h_3().rounded_sm().bg(muted_fill)),
                    ),
            )
            .child(div().w(px(280.)).h_4().rounded_sm().bg(muted_fill))
            .into_any_element()
    }

    fn render_artist_follow_controls(&self, cx: &Context<Self>) -> AnyElement {
        let state = self.state.follow_state;
        let follow_btn = Button::new("artist-follow-public")
            .small()
            .icon(if state.is_followed() {
                IconName::UserCheck
            } else {
                IconName::UserPlus
            })
            .label(if state.is_followed() {
                "Following"
            } else {
                "Follow"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.click_follow(false, cx);
            }));
        let follow_btn = if state.is_followed() {
            follow_btn.outline()
        } else {
            follow_btn.primary()
        };

        let (vis_icon, vis_label, vis_tooltip) = match state {
            crate::pixiv::FollowState::Private => (
                IconName::Lock,
                "Private",
                "Private follow (click to switch to Public)",
            ),
            crate::pixiv::FollowState::Public => (
                IconName::LockOpen,
                "Public",
                "Public follow (click to switch to Private)",
            ),
            crate::pixiv::FollowState::NotFollowed => {
                (IconName::Lock, "Private", "Follow privately")
            }
        };
        let private_btn = Button::new("artist-follow-private")
            .small()
            .outline()
            .icon(vis_icon)
            .label(vis_label)
            .tooltip(vis_tooltip)
            .on_click(cx.listener(|this, _, _, cx| {
                this.click_follow(true, cx);
            }));

        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .child(follow_btn)
            .child(private_btn)
            .into_any_element()
    }

    fn render_artist_identity_row(&self, detail: &UserDetail, cx: &Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .child(
                        Avatar::new()
                            .size(rems(3.5))
                            .flex_shrink_0()
                            .name(detail.user.name.clone())
                            .placeholder(IconName::UserRound)
                            .when_some(
                                detail.user.profile_image_urls.medium.as_deref(),
                                |a, url| a.src(SharedString::from(url.to_owned())),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(detail.user.name.clone()),
                            )
                            .when(!detail.user.account.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("@{}", detail.user.account)),
                                )
                            }),
                    ),
            )
            .child(self.render_artist_follow_controls(cx))
            .into_any_element()
    }

    fn collect_artist_social_links(
        &self,
        detail: &UserDetail,
        bio_links: &[crate::ui::components::html_text::CaptionLink],
    ) -> Vec<SocialLink> {
        let mut combined = Vec::new();
        let mut seen = HashSet::new();

        for link in extract_artist_social_links(&detail.profile)
            .into_iter()
            .chain(self.state.web_socials.iter().cloned())
        {
            if seen.insert(social_url_dedup_key(&link.url)) {
                combined.push(link);
            }
        }
        for link in bio_links {
            if seen.insert(social_url_dedup_key(&link.url)) {
                combined.push(SocialLink {
                    label: link.label.clone(),
                    url: link.url.clone(),
                });
            }
        }
        combined
    }

    fn render_artist_stats_and_links(&self, detail: &UserDetail, cx: &Context<Self>) -> AnyElement {
        let p = &detail.profile;
        let stats = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{} Illustrations", p.total_illusts))
            .child(format!("{} Manga", p.total_manga))
            .child(format!("{} Bookmarks", p.total_illust_bookmarks_public))
            .child(format!("{} Following", p.total_follow_users))
            .when(p.total_mypixiv_users > 0, |row| {
                row.child(format!("{} MyPixiv", p.total_mypixiv_users))
            });

        let bio = clean_pixiv_html(&detail.user.comment);
        let socials = self.collect_artist_social_links(detail, &bio.links);
        let mut links_row = h_flex().w_full().flex_wrap().items_center().gap_1p5();
        for (ix, link) in socials.iter().enumerate() {
            let target = link.url.clone();
            links_row = links_row.child(
                Button::new(SharedString::from(format!("artist-social-{ix}")))
                    .outline()
                    .xsmall()
                    .icon(IconName::ExternalLink)
                    .label(link.label.clone())
                    .tooltip(link.url.clone())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.open_url(&target);
                    })),
            );
        }

        v_flex()
            .w_full()
            .gap_2()
            .child(stats)
            .when(!socials.is_empty(), |col| col.child(links_row))
            .when(!bio.text.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(bio.text),
                )
            })
            .into_any_element()
    }

    fn render_artist_tabs(&self, cx: &Context<Self>) -> AnyElement {
        let mut left_group = h_flex().items_center().gap_1p5();
        for &(tab, label) in ArtistTab::LEFT_TABS {
            let active = self.state.tab == tab;
            let btn = Button::new(SharedString::from(format!("artist-tab-{label}")))
                .small()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_tab(tab, cx);
                }));
            left_group = left_group.child(if active { btn.primary() } else { btn.ghost() });
        }

        let similar_active = self.state.tab == ArtistTab::Similar;
        let similar_btn = Button::new("artist-tab-similar")
            .small()
            .icon(IconName::UserRound)
            .label("Similar artist")
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_tab(ArtistTab::Similar, cx);
            }));
        let similar_btn = if similar_active {
            similar_btn.primary()
        } else {
            similar_btn.ghost()
        };

        h_flex()
            .w_full()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_3()
            .child(left_group)
            .child(similar_btn)
            .into_any_element()
    }

    fn render_artist_header(&self, cx: &Context<Self>) -> AnyElement {
        let mut header = v_flex().w_full().px_4().pt_4().pb_3().gap_3();

        if let Some(error) = self.state.detail_req.error.as_deref() {
            header = header.child(Alert::error("artist-detail-err", error.to_owned()));
        }

        if let Some(detail) = &self.state.detail {
            header = header
                .child(Self::render_artist_banner(detail, cx))
                .child(self.render_artist_identity_row(detail, cx))
                .child(self.render_artist_stats_and_links(detail, cx));
        } else if self.state.detail_req.is_loading() {
            header = header.child(Self::render_artist_loading_header(cx));
        }

        header = header.child(self.render_artist_tabs(cx));

        match self.state.tab {
            ArtistTab::Similar => {
                if let Some(err) = self.state.similar.error() {
                    header = header.child(Alert::error("artist-sim-err", err.to_owned()));
                }
                if self.state.similar.is_loading() && self.state.similar.items.is_empty() {
                    header = header.child(
                        h_flex()
                            .w_full()
                            .py_10()
                            .justify_center()
                            .child(Spinner::new().color(cx.theme().primary)),
                    );
                } else if !self.state.similar.is_loading()
                    && self.state.similar.items.is_empty()
                    && self.state.similar.error().is_none()
                {
                    header = header.child(
                        Empty::new().p_6().header(
                            EmptyHeader::new()
                                .title(EmptyTitle::new().child("No similar artists found"))
                                .description(EmptyDescription::new().child(
                                    "Pixiv did not return related artists for this profile.",
                                )),
                        ),
                    );
                }
            }
            tab => {
                if let Some(feed) = self.state.works_feed(tab) {
                    if let Some(err) = feed.error() {
                        header = header.child(Alert::error("artist-tab-err", err.to_owned()));
                    }
                    if feed.is_loading() && feed.items.is_empty() {
                        header = header.child(
                            h_flex()
                                .w_full()
                                .py_10()
                                .justify_center()
                                .child(Spinner::new().color(cx.theme().primary)),
                        );
                    } else if !feed.is_loading()
                        && feed.items.is_empty()
                        && feed.error().is_none()
                    {
                        header = header.child(
                            Empty::new().p_6().header(
                                EmptyHeader::new()
                                    .title(EmptyTitle::new().child("Nothing here yet"))
                                    .description(
                                        EmptyDescription::new()
                                            .child("This artist has no public works in this tab."),
                                    ),
                            ),
                        );
                    }
                }
            }
        }

        header.into_any_element()
    }

    fn render_artist_work_row(
        &self,
        tab: ArtistTab,
        row_index: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(feed) = self.state.works_feed(tab) else {
            return div().into_any_element();
        };
        let tile_px = feed.last_tile_px;
        let total = feed.items.len();
        let total_rows = grid_row_count(total);

        if row_index.saturating_add(2) >= total_rows && feed.has_next_page() && !feed.is_busy() {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.load_works_tab(tab, true, cx);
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

        if let Some(slice) = feed.items.get(range) {
            for (offset, illust) in slice.iter().enumerate() {
                let data = CardData::from_remote(illust);
                let item_ix = start_idx.saturating_add(offset);
                let opts = CardOptions {
                    focused: self.focused_index == Some(item_ix),
                    ..CardOptions::ARTIST_WORK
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
            .when(is_last && feed.is_loading_more(), |col| {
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

    fn render_artist_similar_row(&self, sim_idx: usize, cx: &Context<Self>) -> AnyElement {
        let total = self.state.similar.items.len();
        if sim_idx.saturating_add(3) >= total
            && self.state.similar.has_next_page()
            && !self.state.similar.is_busy()
        {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.load_similar(true, cx);
                });
            })
            .detach();
        }
        let Some(preview) = self.state.similar.items.get(sim_idx) else {
            return div().into_any_element();
        };
        let followed = self
            .services
            .read(cx)
            .is_artist_followed(preview.user.id, preview.user.is_followed);
        let focused = self.focused_index == Some(sim_idx);
        let is_last = sim_idx.saturating_add(1) == total;
        v_flex()
            .w_full()
            .child(render_artist_row(
                preview,
                followed,
                focused,
                self.state.similar.last_tile_px,
                "artist-sim",
                Self::ARTIST_ROW_ACTIONS,
                cx,
            ))
            .when(is_last && self.state.similar.is_loading_more(), |col| {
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

impl Render for ArtistProfileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.state.sync_lists(central_available_width(window));
        let tab = self.state.tab;
        if tab == ArtistTab::Similar {
            let scroll = self.state.similar.scroll.clone();
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(
                    list(
                        scroll.clone(),
                        cx.processor(|this, index: usize, _, cx| {
                            let Some(sim_idx) = index.checked_sub(1) else {
                                return this.render_artist_header(cx);
                            };
                            this.render_artist_similar_row(sim_idx, cx)
                        }),
                    )
                    .size_full(),
                )
                .child(Scrollbar::vertical(&scroll))
                .into_any_element();
        }

        let Some(feed) = self.state.works_feed(tab) else {
            return div().into_any_element();
        };
        let scroll = feed.scroll.clone();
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
                            return this.render_artist_header(cx);
                        };
                        this.render_artist_work_row(tab, row_index, cx)
                    }),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
            .into_any_element()
    }
}
