//! Stacked tag search box and virtualized tag list
//! with Japanese + greyed English translations, dynamic usage counts, and include/exclude toggles.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::ScrollableMask;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    scroll::Scrollbar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Axis, Context, IntoElement, ParentElement, SharedString, Styled, div, px,
    uniform_list,
};

use super::WorkspaceView;
use crate::db::{TagFilterState, TagRow};

impl WorkspaceView {
    fn render_active_tag_chips(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let include = &self.browse.filter.include_tags;
        let exclude = &self.browse.filter.exclude_tags;
        if include.is_empty() && exclude.is_empty() {
            return None;
        }

        let mut bar = h_flex().flex_wrap().items_center().gap_1p5();
        for tag in include {
            let tag_name = tag.clone();
            bar = bar.child(
                Button::new(SharedString::from(format!("active-inc-{tag}")))
                    .primary()
                    .xsmall()
                    .label(format!("+ {tag}"))
                    .icon(IconName::Close)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_include_tag(&tag_name, cx);
                    })),
            );
        }
        for tag in exclude {
            let tag_name = tag.clone();
            bar = bar.child(
                Button::new(SharedString::from(format!("active-exc-{tag}")))
                    .danger()
                    .xsmall()
                    .label(format!("- {tag}"))
                    .icon(IconName::Close)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_exclude_tag(&tag_name, cx);
                    })),
            );
        }
        Some(bar.into_any_element())
    }

    fn render_tag_row(index: usize, tag: &TagRow, cx: &Context<Self>) -> AnyElement {
        let include_name = tag.name.clone();
        let exclude_name = tag.name.clone();
        let is_included = tag.state == TagFilterState::Included;
        let is_excluded = tag.state == TagFilterState::Excluded;

        let include_btn = if is_included {
            Button::new(SharedString::from(format!("tag-inc-{index}")))
                .primary()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Remove included tag")
                .accessibility_label(format!("Remove included tag {}", tag.name))
        } else {
            Button::new(SharedString::from(format!("tag-inc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Include tag")
                .accessibility_label(format!("Include tag {}", tag.name))
        }
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_include_tag(&include_name, cx);
        }));

        let exclude_btn = if is_excluded {
            Button::new(SharedString::from(format!("tag-exc-{index}")))
                .danger()
                .xsmall()
                .icon(IconName::Minus)
                .tooltip("Remove excluded tag")
                .accessibility_label(format!("Remove excluded tag {}", tag.name))
        } else {
            Button::new(SharedString::from(format!("tag-exc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Minus)
                .tooltip("Exclude tag")
                .accessibility_label(format!("Exclude tag {}", tag.name))
        }
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_exclude_tag(&exclude_name, cx);
        }));

        h_flex()
            .w_full()
            .h(px(32.))
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.45))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(tag.name.clone()),
                    )
                    .when_some(tag.translated_name.as_ref(), |row, translated| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(translated.clone()),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .px_1()
                            .child(tag.count.to_string()),
                    )
                    .child(include_btn)
                    .child(exclude_btn),
            )
            .into_any_element()
    }

    pub(super) fn render_tag_panel(&self, cx: &Context<Self>) -> AnyElement {
        let tag_count = self.browse.tags.len();

        let list_body = if tag_count == 0 {
            h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No tags match the current filter.")
                .into_any_element()
        } else {
            div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "tag-list",
                        tag_count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|ix| {
                                    let tag = this.browse.tags.get(ix)?;
                                    Some(Self::render_tag_row(ix, tag, cx))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.tag_list_scroll)
                    .size_full(),
                )
                .child(
                    ScrollableMask::new(Axis::Vertical, &self.tag_list_scroll)
                        .id("tag-list-scroll-mask"),
                )
                .child(Scrollbar::vertical(&self.tag_list_scroll))
                .into_any_element()
        };

        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w_80()
                            .max_w_full()
                            .child(Input::new(&self.tag_search_input).cleanable(true)),
                    )
                    .when_some(self.render_active_tag_chips(cx), |row, chips| {
                        row.child(div().flex_1().min_w_0().child(chips))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{tag_count} tags")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(164.))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .overflow_hidden()
                    .child(list_body),
            )
            .into_any_element()
    }
}
