//! Trending tags landing section and square trending-tag cards for [`SearchView`].
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};

use super::SearchView;
use crate::pixiv::TrendingTag;
use crate::ui::components::illust_card::pixiv_thumb_url;
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;

impl SearchView {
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
        let thumb = pixiv_thumb_url(&trend.illust.image_urls).to_owned();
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
                            .truncate()
                            .child(format!("#{}", trend.tag)),
                    )
                    .when_some(trend.translated_name.as_ref(), |col, en| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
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

    pub(super) fn render_trending_landing(&self, cx: &Context<Self>) -> AnyElement {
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
}
