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
    AnyElement, Axis, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};

use super::{CHIP_ROW_HEIGHT_PX, truncate_chip_label};
use crate::db::{IndexedTagEntry, IndexedTagMeta, TagFilterState};
use crate::ui::WorkspaceView;

const MAX_TAG_CHIP_CHARS: usize = 24;

impl WorkspaceView {
    fn render_active_tag_chips(&self, cx: &Context<Self>) -> AnyElement {
        let include = &self.browse.filter.include_tags;
        let exclude = &self.browse.filter.exclude_tags;

        let mut bar = h_flex()
            .id("active-tag-chips-bar")
            .w_full()
            .h(px(CHIP_ROW_HEIGHT_PX))
            .items_center()
            .gap_1p5()
            .overflow_x_scroll();
        for tag in include {
            let tag_name = tag.clone();
            let short = truncate_chip_label(tag, MAX_TAG_CHIP_CHARS);
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(SharedString::from(format!("active-inc-{tag}")))
                        .primary()
                        .xsmall()
                        .label(format!("+ {short}"))
                        .tooltip(format!("Remove included tag {tag}"))
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_include_tag(&tag_name, cx);
                        })),
                ),
            );
        }
        for tag in exclude {
            let tag_name = tag.clone();
            let short = truncate_chip_label(tag, MAX_TAG_CHIP_CHARS);
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(SharedString::from(format!("active-exc-{tag}")))
                        .danger()
                        .xsmall()
                        .label(format!("- {short}"))
                        .tooltip(format!("Remove excluded tag {tag}"))
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_exclude_tag(&tag_name, cx);
                        })),
                ),
            );
        }
        bar.into_any_element()
    }

    fn render_tag_row(
        index: usize,
        meta: &IndexedTagMeta,
        entry: IndexedTagEntry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let include_name = meta.name.clone();
        let exclude_name = meta.name.clone();
        let is_included = entry.state == TagFilterState::Included;
        let is_excluded = entry.state == TagFilterState::Excluded;

        let include_btn = if is_included {
            Button::new(SharedString::from(format!("tag-inc-{index}")))
                .primary()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Remove included tag")
                .accessibility_label(format!("Remove included tag {}", meta.name))
        } else {
            Button::new(SharedString::from(format!("tag-inc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Include tag")
                .accessibility_label(format!("Include tag {}", meta.name))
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
                .accessibility_label(format!("Remove excluded tag {}", meta.name))
        } else {
            Button::new(SharedString::from(format!("tag-exc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Minus)
                .tooltip("Exclude tag")
                .accessibility_label(format!("Exclude tag {}", meta.name))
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
            .pl_3()
            .pr_4()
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
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(meta.name.clone()),
                    )
                    .when_some(meta.translated_name.as_ref(), |row, translated| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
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
                            .child(entry.count.to_string()),
                    )
                    .child(include_btn)
                    .child(exclude_btn),
            )
            .into_any_element()
    }

    pub(super) fn render_tag_panel(&self, cx: &Context<Self>) -> AnyElement {
        let tag_count = self.browse.visible_tags.len();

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
                            let Some(index) = this.services.read(cx).index.clone() else {
                                return Vec::new();
                            };
                            range
                                .filter_map(|ix| {
                                    let entry = *this.browse.visible_tags.get(ix)?;
                                    let meta = index.tag(entry.tag_idx)?;
                                    Some(Self::render_tag_row(ix, meta, entry, cx))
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
            .min_w_0()
            .gap_2()
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(self.render_active_tag_chips(cx))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.tag_search_input).cleanable(true)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{tag_count} tags")),
                            ),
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
