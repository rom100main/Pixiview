//! Artist Profile page: background banner, avatar/name, public + private follow buttons,
//! stats, clickable social links, cleaned description, tabs (`Illustrations`, `Manga`, `Bookmarks`
//! on left; `Similar artist` on right), 6-wide grid without artist footer, and shared `ArtistRow` list.
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{ActiveTheme, alert::Alert, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, IntoElement, ObjectFit, ParentElement, Render, SharedString, Styled,
    StyledImage, Window, div, img, px, rems,
};

use std::collections::HashSet;

use super::{ArtistProfileView, ArtistTab};
use crate::pixiv::{SocialLink, UserDetail, extract_artist_social_links, social_url_dedup_key};
use crate::ui::central_available_width;
use crate::ui::components::artist_row::render_artist_row;
use crate::ui::components::avatar::render_user_avatar;
use crate::ui::components::follow_button::render_follow_controls;
use crate::ui::components::html_text::{clean_pixiv_html, render_external_links_row};
use crate::ui::components::illust_card::CardOptions;
use crate::ui::components::page_status::render_paginated_status;
use crate::ui::components::paginated_grid::{
    GridRowSpec, render_header_list, render_illust_grid_row, trigger_prefetch_if_needed,
    wrap_load_more_footer,
};
use crate::ui::components::pill_tabs::{PillTab, render_pill_tab, render_pill_tabs};
use crate::ui::projection::grid_row_count;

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
        render_follow_controls(
            self.state.follow_state,
            |this, clicked_private, _, cx| this.click_follow(clicked_private, cx),
            cx,
        )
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
                    .child(render_user_avatar(
                        &detail.user.name,
                        detail.user.profile_image_urls.medium.as_deref(),
                        rems(3.5),
                    ))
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
                                    .truncate()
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
        let links_row = render_external_links_row(
            "artist-social",
            socials
                .iter()
                .map(|link| (link.label.as_str(), link.url.as_str())),
            true,
            cx,
        );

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
        let left_group = render_pill_tabs(
            ArtistTab::LEFT_TABS.iter().map(|&(tab, label)| {
                PillTab::new(
                    format!("artist-tab-{label}"),
                    tab,
                    label,
                    self.state.tab == tab,
                )
            }),
            false,
            |this, tab, _, cx| this.set_tab(tab, cx),
            cx,
        );
        let similar_btn = render_pill_tab(
            PillTab::new(
                "artist-tab-similar",
                ArtistTab::Similar,
                "Similar artist",
                self.state.tab == ArtistTab::Similar,
            )
            .icon(IconName::UserRound),
            |this, tab, _, cx| this.set_tab(tab, cx),
            cx,
        );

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
                if let Some(status) = render_paginated_status(
                    &self.state.similar,
                    None,
                    "No similar artists found",
                    "Pixiv did not return related artists for this profile.",
                    cx,
                ) {
                    header = header.child(status);
                }
            }
            tab => {
                if let Some(feed) = self.state.works_feed(tab) {
                    if let Some(err) = feed.error() {
                        header = header.child(Alert::error("artist-tab-err", err.to_owned()));
                    }
                    if let Some(status) = render_paginated_status(
                        feed,
                        None,
                        "Nothing here yet",
                        "This artist has no public works in this tab.",
                        cx,
                    ) {
                        header = header.child(status);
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
        let total_rows = grid_row_count(feed.items.len());
        trigger_prefetch_if_needed(
            row_index,
            total_rows,
            2,
            feed,
            move |this, cx| this.load_works_tab(tab, true, cx),
            cx,
        );

        let row = render_illust_grid_row(
            &feed.items,
            row_index,
            GridRowSpec::six_wide(feed.last_tile_px, self.focused_index),
            CardOptions::ARTIST_WORK,
            false,
            Self::CARD_ACTIONS,
            cx,
        );
        let is_last = row_index.saturating_add(1) == total_rows;
        wrap_load_more_footer(row, is_last, feed.is_loading_more(), cx)
    }

    fn render_artist_similar_row(&self, sim_idx: usize, cx: &Context<Self>) -> AnyElement {
        let total = self.state.similar.items.len();
        trigger_prefetch_if_needed(
            sim_idx,
            total,
            3,
            &self.state.similar,
            |this, cx| this.load_similar(true, cx),
            cx,
        );
        let Some(preview) = self.state.similar.items.get(sim_idx) else {
            return div().into_any_element();
        };
        let followed = self
            .services
            .read(cx)
            .is_artist_followed(preview.user.id, preview.user.is_followed);
        let focused = self.focused_index == Some(sim_idx);
        let is_last = sim_idx.saturating_add(1) == total;
        let row = render_artist_row(
            preview,
            followed,
            focused,
            self.state.similar.last_tile_px,
            "artist-sim",
            Self::ARTIST_ROW_ACTIONS,
            cx,
        );
        wrap_load_more_footer(row, is_last, self.state.similar.is_loading_more(), cx)
    }
}

impl Render for ArtistProfileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.state.sync_lists(central_available_width(window));
        let tab = self.state.tab;
        if tab == ArtistTab::Similar {
            let scroll = self.state.similar.scroll.clone();
            return render_header_list(
                &scroll,
                |this, _, cx| this.render_artist_header(cx),
                |this, sim_idx, _, cx| this.render_artist_similar_row(sim_idx, cx),
                cx,
            );
        }

        let Some(feed) = self.state.works_feed(tab) else {
            return div().into_any_element();
        };
        let scroll = feed.scroll.clone();
        render_header_list(
            &scroll,
            |this, _, cx| this.render_artist_header(cx),
            move |this, row_index, _, cx| this.render_artist_work_row(tab, row_index, cx),
            cx,
        )
    }
}
