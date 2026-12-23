//! Two-column Illustration Detail page: left scrollable multi-page artwork viewer,
//! right Metadata mode (actions, title, clickable tags, stats, description, artist,
//! prev/current/next artist works, last 3 comments + See more) and full-panel Comments mode.
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Sizable,
    alert::Alert,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, black, div, img, list,
    px, rems,
};

use super::{ContextIllustItem, DetailRightPaneMode, IllustDetailView, LikeStatus, SaveStatus};
use crate::pixiv::{BookmarkRestrict, PixivIllust};
use crate::ui::central_available_width;
use crate::ui::components::html_text::clean_pixiv_html;
use crate::ui::components::illust_card::{CardData, CardOptions, render_illust_card};
use crate::ui::components::tag_chip::render_tag_chip;
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;

pub const DETAIL_RIGHT_PANEL_PX: f32 = 360.0;
const NEIGHBOR_TILE_PX: f32 = 104.0;
const RELATED_TILE_PX: f32 = 156.0;

pub(super) fn format_short_date(raw: &str) -> &str {
    raw.get(..10).unwrap_or(raw)
}

impl IllustDetailView {
    fn emit_open_tag(_this: &mut Self, tag: &str, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(NavEvent::OpenSearchTag(tag.to_owned()));
    }
    fn render_detail_image_viewer(&self, cx: &Context<Self>) -> AnyElement {
        let total = self.state.page_urls.len();
        if self.state.detail_req.is_loading() && total == 0 {
            return v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(Spinner::new().color(cx.theme().primary))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Loading illustration…"),
                )
                .into_any_element();
        }

        let scroll = self.state.images_scroll.clone();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(cx.theme().secondary.opacity(0.2))
            .child(
                list(
                    scroll.clone(),
                    cx.processor(move |this, index: usize, _, cx| {
                        let Some(url) = this.state.page_urls.get(index) else {
                            return div().into_any_element();
                        };
                        let page_num = index.saturating_add(1);
                        let page_total = this.state.page_urls.len();
                        let viewer_w = this.state.last_viewer_width;
                        let radius = cx.theme().radius;
                        let spinner_color = cx.theme().primary;
                        let loading_bg = cx.theme().muted;
                        v_flex()
                            .w_full()
                            .px_4()
                            .py_3()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("detail-page-{index}")))
                                    .relative()
                                    .w(px(viewer_w))
                                    .rounded(radius)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_lightbox(index, window, cx);
                                    }))
                                    .child(
                                        // Use explicit absolute pixel width with Auto height so GPUI
                                        // computes the exact aspect-ratio height instead of using the
                                        // raw full-resolution pixel height of the original image.
                                        img(SharedString::from(url.clone()))
                                            .w(px(viewer_w))
                                            .rounded(radius)
                                            .object_fit(ObjectFit::Contain)
                                            .with_loading(move || {
                                                h_flex()
                                                    .w(px(viewer_w))
                                                    .h(px(240.))
                                                    .rounded(radius)
                                                    .bg(loading_bg)
                                                    .items_center()
                                                    .justify_center()
                                                    .child(Spinner::new().color(spinner_color))
                                                    .into_any_element()
                                            }),
                                    )
                                    .when(page_total > 1, |frame| {
                                        frame.child(
                                            div()
                                                .absolute()
                                                .top_2()
                                                .right_2()
                                                .px_2()
                                                .py_0p5()
                                                .rounded(radius)
                                                .bg(cx.theme().background.opacity(0.8))
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(format!("{page_num} / {page_total}")),
                                        )
                                    }),
                            )
                            .into_any_element()
                    }),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
            .into_any_element()
    }

    fn render_detail_save_button(&self, cx: &Context<Self>) -> Button {
        let page_count = self.state.page_urls.len();
        let (icon, label, tooltip, disabled) = match self.state.save_status {
            SaveStatus::Idle => (
                IconName::Download,
                "Save".to_owned(),
                if page_count > 1 {
                    format!("Save all {page_count} images to Downloads")
                } else {
                    "Save image to Downloads".to_owned()
                },
                page_count == 0,
            ),
            SaveStatus::Saving => (
                IconName::Download,
                "Saving…".to_owned(),
                "Saving to Downloads…".to_owned(),
                true,
            ),
            SaveStatus::Saved(n) => (
                IconName::Check,
                if n > 1 {
                    format!("Saved ({n})")
                } else {
                    "Saved".to_owned()
                },
                "Saved to Downloads".to_owned(),
                false,
            ),
        };
        Button::new("detail-save-btn")
            .outline()
            .small()
            .icon(icon)
            .label(label)
            .disabled(disabled)
            .tooltip(tooltip)
            .accessibility_label("Save image to Downloads")
            .on_click(cx.listener(|this, _, _, cx| {
                this.save_current(cx);
            }))
    }

    fn render_detail_action_bar(&self, illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let illust_id = illust.id;
        let has_cookie = self
            .services
            .read(cx)
            .session()
            .is_some_and(|s| s.php_session_id.is_some());
        let is_liked = self.state.liked_ids.contains(&illust_id);
        let like_busy = self.state.like_status == LikeStatus::Sending;
        let is_bookmarked = illust.is_bookmarked;

        let like_label = if is_liked {
            "Liked"
        } else if like_busy {
            "Liking…"
        } else {
            "Like"
        };
        let like_btn = Button::new("detail-like-btn")
            .outline()
            .small()
            .icon(if is_liked {
                IconName::Check
            } else {
                IconName::ThumbsUp
            })
            .label(like_label)
            .disabled(!has_cookie || like_busy)
            .tooltip(if is_liked {
                "Liked"
            } else if has_cookie {
                "Send Like (いいね)"
            } else {
                "Sign in with web session to Like"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.like_current(cx);
            }));

        let fav_btn = Button::new("detail-fav-btn")
            .small()
            .icon(IconName::Heart)
            .label(if is_bookmarked {
                "Favorited"
            } else {
                "Favorite"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.emit_favorite_click(illust_id, cx);
            }));
        let fav_btn = if is_bookmarked {
            fav_btn.primary()
        } else {
            fav_btn.outline()
        };

        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(like_btn)
                    .child(fav_btn),
            )
            .child(self.render_detail_save_button(cx))
            .into_any_element()
    }

    fn render_detail_tags(illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let mut wrap = h_flex().w_full().flex_wrap().gap_1p5();
        for (ix, tag) in illust.tags.iter().enumerate() {
            wrap = wrap.child(render_tag_chip(
                SharedString::from(format!("detail-tag-{ix}")),
                &tag.name,
                tag.translated_name.as_deref(),
                Self::emit_open_tag,
                cx,
            ));
        }
        wrap.into_any_element()
    }

    fn render_detail_stats(illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{} views", illust.total_view))
            .child(format!("{} favorites", illust.total_bookmarks))
            .child(format!("{}×{}", illust.width, illust.height))
            .when(illust.page_count > 1, |r| {
                r.child(format!("{} pages", illust.page_count))
            })
            .when(!illust.create_date.is_empty(), |r| {
                r.child(format_short_date(&illust.create_date).to_owned())
            });

        if illust.x_restrict > 0 {
            row = row.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().danger)
                    .text_color(cx.theme().danger_foreground)
                    .text_xs()
                    .font_semibold()
                    .child(if illust.x_restrict >= 2 {
                        "R-18G"
                    } else {
                        "R-18"
                    }),
            );
        }
        if illust.illust_ai_type == 2 {
            row = row.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().warning)
                    .text_color(cx.theme().warning_foreground)
                    .text_xs()
                    .font_semibold()
                    .child("AI"),
            );
        }
        row.into_any_element()
    }

    fn render_detail_artist_row(&self, illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let user = &illust.user;
        let artist_id = user.id;
        let is_followed = self
            .services
            .read(cx)
            .is_artist_followed(artist_id, user.is_followed);
        let follow_name = user.name.clone();
        let follow_account = user.account.clone();
        let follow_avatar = user.profile_image_urls.medium.clone();

        let follow_btn = Button::new("detail-follow-artist")
            .small()
            .icon(if is_followed {
                IconName::UserCheck
            } else {
                IconName::UserPlus
            })
            .label(if is_followed { "Following" } else { "Follow" })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.services.update(cx, |services, cx| {
                    services.toggle_follow_artist(
                        artist_id,
                        follow_name.clone(),
                        follow_account.clone(),
                        follow_avatar.clone(),
                        !is_followed,
                        BookmarkRestrict::Public,
                        cx,
                    );
                });
            }));
        let follow_btn = if is_followed {
            follow_btn.outline()
        } else {
            follow_btn.primary()
        };

        h_flex()
            .w_full()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .id("detail-artist-link")
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(NavEvent::OpenPage {
                            page: Page::Artist(artist_id),
                            detail_context: None,
                        });
                    }))
                    .child(
                        Avatar::new()
                            .size(rems(2.0))
                            .flex_shrink_0()
                            .name(user.name.clone())
                            .placeholder(IconName::UserRound)
                            .when_some(user.profile_image_urls.medium.as_deref(), |a, url| {
                                a.src(SharedString::from(url.to_owned()))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(user.name.clone()),
                    ),
            )
            .child(follow_btn)
            .into_any_element()
    }

    fn render_neighbor_slot(
        slot_id: &'static str,
        work: Option<&ContextIllustItem>,
        is_current: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(item) = work else {
            return div()
                .size(px(NEIGHBOR_TILE_PX))
                .flex_shrink_0()
                .into_any_element();
        };
        let target_id = item.id;
        let radius = cx.theme().radius;

        let mut tile = div()
            .id(SharedString::from(format!(
                "neighbor-{slot_id}-{target_id}"
            )))
            .size(px(NEIGHBOR_TILE_PX))
            .flex_shrink_0()
            .relative()
            .rounded(radius)
            .overflow_hidden()
            .bg(cx.theme().muted)
            .border_2()
            .border_color(if is_current {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .child(
                img(SharedString::from(item.thumb_url.clone()))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            );

        if is_current {
            tile = tile.child(div().absolute().inset_0().bg(black().opacity(0.5)));
        } else {
            tile = tile.cursor_pointer().on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(NavEvent::OpenPage {
                    page: Page::IllustDetail(target_id),
                    detail_context: None,
                });
            }));
        }
        tile.into_any_element()
    }

    fn render_neighbors_strip(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let n = &self.state.neighbors;
        if n.previous.is_none() && n.next.is_none() {
            return None;
        }
        Some(
            h_flex()
                .w_full()
                .flex_shrink_0()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .gap_2()
                .child(Self::render_neighbor_slot(
                    "prev",
                    n.previous.as_ref(),
                    false,
                    cx,
                ))
                .child(Self::render_neighbor_slot(
                    "current",
                    n.current.as_ref(),
                    true,
                    cx,
                ))
                .child(Self::render_neighbor_slot(
                    "next",
                    n.next.as_ref(),
                    false,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn render_related_header(&self, cx: &Context<Self>) -> AnyElement {
        let mut section = v_flex()
            .w_full()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child("Recommended"),
            );

        if self.state.related.is_loading() && self.state.related.items.is_empty() {
            section = section.child(
                h_flex()
                    .w_full()
                    .py_4()
                    .justify_center()
                    .child(Spinner::new().small().color(cx.theme().primary)),
            );
        } else if self.state.related.items.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("No recommendations available."),
            );
        }

        section.into_any_element()
    }

    fn render_detail_metadata_header(&self, cx: &Context<Self>) -> AnyElement {
        let Some(illust) = self.state.illust.as_ref() else {
            return div().into_any_element();
        };
        let caption = clean_pixiv_html(&illust.caption);
        let mut col = v_flex()
            .w_full()
            .px_4()
            .pt_4()
            .pb_2()
            .gap_3()
            .child(self.render_detail_action_bar(illust, cx))
            .when_some(self.state.detail_req.error.as_ref(), |c, err| {
                c.child(Alert::error("detail-action-error", err.clone()))
            })
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(illust.title.clone()),
            )
            .child(Self::render_detail_tags(illust, cx))
            .child(Self::render_detail_stats(illust, cx));

        if !caption.text.is_empty() {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(caption.text),
            );
        }
        if !caption.links.is_empty() {
            let mut links_row = h_flex().w_full().flex_wrap().gap_1p5();
            for (ix, link) in caption.links.into_iter().enumerate() {
                let target = link.url;
                links_row = links_row.child(
                    Button::new(SharedString::from(format!("caption-link-{ix}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ExternalLink)
                        .label(link.label)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.open_url(&target);
                        })),
                );
            }
            col = col.child(links_row);
        }

        col = col.child(self.render_detail_artist_row(illust, cx));
        if let Some(strip) = self.render_neighbors_strip(cx) {
            col = col.child(strip);
        }
        col.child(self.render_comments_preview(cx))
            .child(self.render_related_header(cx))
            .into_any_element()
    }

    fn render_related_row(&self, row_index: usize, cx: &Context<Self>) -> AnyElement {
        let total = self.state.related.items.len();
        let total_rows = total.div_ceil(2);

        if row_index.saturating_add(2) >= total_rows
            && self.state.related.has_next_page()
            && !self.state.related.is_busy()
        {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.load_more_related(cx);
                });
            })
            .detach();
        }

        let start = row_index.saturating_mul(2);
        let end = start.saturating_add(2).min(total);
        let mut row = h_flex().w_full().px_4().gap_2().pb_2();
        let mut rendered = 0_usize;
        if let Some(slice) = self.state.related.items.get(start..end) {
            for (offset, item) in slice.iter().enumerate() {
                rendered = rendered.saturating_add(1);
                let data = CardData::from_remote(item);
                let item_ix = start.saturating_add(offset);
                let opts = CardOptions {
                    focused: self.focused_index == Some(item_ix),
                    ..CardOptions::RELATED
                };
                row = row.child(render_illust_card(
                    &data,
                    RELATED_TILE_PX,
                    opts,
                    Self::CARD_ACTIONS,
                    cx,
                ));
            }
        }
        if rendered < 2 {
            row = row.child(div().flex_1().min_w_0());
        }

        let is_last = row_index.saturating_add(1) == total_rows;
        v_flex()
            .w_full()
            .child(row)
            .when(is_last && self.state.related.is_loading_more(), |c| {
                c.child(
                    h_flex()
                        .w_full()
                        .py_3()
                        .justify_center()
                        .child(Spinner::new().small().color(cx.theme().primary)),
                )
            })
            .when(is_last, Styled::pb_2)
            .into_any_element()
    }

    fn render_detail_metadata_pane(&self, cx: &Context<Self>) -> AnyElement {
        let scroll = self.state.related.scroll.clone();
        div()
            .relative()
            .w(px(DETAIL_RIGHT_PANEL_PX))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                list(
                    scroll.clone(),
                    cx.processor(|this, index: usize, _, cx| {
                        let Some(row_index) = index.checked_sub(1) else {
                            return this.render_detail_metadata_header(cx);
                        };
                        this.render_related_row(row_index, cx)
                    }),
                )
                .size_full(),
            )
            .child(Scrollbar::vertical(&scroll))
            .into_any_element()
    }
}

impl Render for IllustDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewer_width = (central_available_width(window) - DETAIL_RIGHT_PANEL_PX).max(200.0);
        self.state.sync_lists(viewer_width);

        if let Some(error) = &self.state.detail_req.error
            && self.state.illust.is_none()
        {
            return v_flex()
                .flex_1()
                .p_6()
                .gap_3()
                .child(Alert::error("detail-load-error", error.clone()))
                .into_any_element();
        }

        let right_pane = match self.state.right_mode {
            DetailRightPaneMode::Comments => self.render_detail_comments_pane(cx),
            DetailRightPaneMode::Metadata => self.state.illust.as_ref().map_or_else(
                || {
                    v_flex()
                        .w(px(DETAIL_RIGHT_PANEL_PX))
                        .h_full()
                        .flex_shrink_0()
                        .border_l_1()
                        .border_color(cx.theme().border)
                        .items_center()
                        .justify_center()
                        .child(Spinner::new().color(cx.theme().primary))
                        .into_any_element()
                },
                |_| self.render_detail_metadata_pane(cx),
            ),
        };

        h_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(self.render_detail_image_viewer(cx))
            .child(right_pane)
            .into_any_element()
    }
}
