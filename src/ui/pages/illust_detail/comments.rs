//! Comments preview (last 3 + "See more") and full-panel paginated Comments view
//! for the right column of the Illustration Detail page.
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, list, px, rems,
};

use super::view::{DETAIL_RIGHT_PANEL_PX, format_short_date};
use super::{DetailRightPaneMode, IllustDetailView};
use crate::pixiv::IllustComment;
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;

impl IllustDetailView {
    pub(super) fn render_comment_item(comment: &IllustComment, cx: &Context<Self>) -> AnyElement {
        let user_id = comment.user.id;
        let stamp_url = comment
            .stamp
            .as_ref()
            .map(|s| s.stamp_url.as_str())
            .filter(|u| !u.is_empty());

        h_flex()
            .w_full()
            .items_start()
            .gap_2()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.4))
            .child(
                Avatar::new()
                    .size(rems(1.5))
                    .flex_shrink_0()
                    .name(comment.user.name.clone())
                    .placeholder(IconName::UserRound)
                    .when_some(
                        comment.user.profile_image_urls.medium.as_deref(),
                        |a, url| a.src(SharedString::from(url.to_owned())),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("cmt-user-{}", comment.id)))
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(NavEvent::OpenPage {
                                            page: Page::Artist(user_id),
                                            detail_context: None,
                                        });
                                    }))
                                    .child(comment.user.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format_short_date(&comment.date).to_owned()),
                            ),
                    )
                    .when(!comment.comment.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(comment.comment.clone()),
                        )
                    })
                    .when_some(stamp_url, |col, url| {
                        col.child(
                            div()
                                .size(px(72.))
                                .rounded(cx.theme().radius)
                                .overflow_hidden()
                                .child(
                                    img(SharedString::from(url.to_owned()))
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_comments_preview(&self, cx: &Context<Self>) -> AnyElement {
        let mut section = v_flex()
            .w_full()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child("Comments"),
                    )
                    .when(self.state.comments.is_loading(), |r| {
                        r.child(Spinner::new().small().color(cx.theme().primary))
                    }),
            );

        if self.state.comments.items.is_empty() && !self.state.comments.is_loading() {
            return section
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("No comments yet."),
                )
                .into_any_element();
        }

        for comment in self.state.comments.items.iter().take(3) {
            section = section.child(Self::render_comment_item(comment, cx));
        }

        if !self.state.comments.items.is_empty() {
            section = section.child(
                div().pt_1().child(
                    Button::new("detail-see-more-comments")
                        .outline()
                        .small()
                        .w_full()
                        .icon(IconName::MessageSquare)
                        .label("See more comments")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_right_mode(DetailRightPaneMode::Comments, cx);
                        })),
                ),
            );
        }

        section.into_any_element()
    }

    pub(super) fn render_detail_comments_pane(&self, cx: &Context<Self>) -> AnyElement {
        let scroll = self.state.comments.scroll.clone();
        v_flex()
            .w(px(DETAIL_RIGHT_PANEL_PX))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .w_full()
                    .p_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("detail-comments-back")
                            .ghost()
                            .small()
                            .icon(IconName::ChevronLeft)
                            .tooltip("Back to details")
                            .accessibility_label("Back to details")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_right_mode(DetailRightPaneMode::Metadata, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child("Comments"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        list(
                            scroll.clone(),
                            cx.processor(|this, idx: usize, _, cx| {
                                let total = this.state.comments.items.len();
                                if idx.saturating_add(4) >= total
                                    && this.state.comments.has_next_page()
                                    && !this.state.comments.is_busy()
                                {
                                    cx.spawn(async move |this, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            this.load_more_comments(cx);
                                        });
                                    })
                                    .detach();
                                }
                                let Some(comment) = this.state.comments.items.get(idx) else {
                                    return div().into_any_element();
                                };
                                let is_last = idx.saturating_add(1) == total;
                                v_flex()
                                    .w_full()
                                    .px_4()
                                    .child(Self::render_comment_item(comment, cx))
                                    .when(
                                        is_last && this.state.comments.is_loading_more(),
                                        |col| {
                                            col.child(
                                                h_flex().w_full().py_3().justify_center().child(
                                                    Spinner::new().color(cx.theme().primary),
                                                ),
                                            )
                                        },
                                    )
                                    .into_any_element()
                            }),
                        )
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&scroll)),
            )
            .into_any_element()
    }
}
