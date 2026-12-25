//! Shared include/exclude facet filter panel (active chip bar, virtualized searchable list,
//! and standardized include/exclude facet rows) used by Bookmarks' tag and artist panels.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::ScrollableMask;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    scroll::Scrollbar,
    v_flex,
};
use gpui_kit::{
    AnyElement, Axis, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, div, px,
    uniform_list,
};

use super::{BookmarksView, CHIP_ROW_HEIGHT_PX, truncate_chip_label};
use crate::db::TagFilterState;

const MAX_CHIP_CHARS: usize = 24;

pub(super) struct FacetChip<K> {
    pub id: SharedString,
    pub key: K,
    pub full_label: String,
}

pub(super) struct FacetRowSpec<'a> {
    pub id_prefix: &'static str,
    pub noun: &'static str,
    pub index: usize,
    pub display_name: &'a str,
    pub count: u64,
    pub state: TagFilterState,
}

pub(super) struct FacetPanelSpec<'a> {
    pub list_id: &'static str,
    pub mask_id: &'static str,
    pub count: usize,
    pub plural_noun: &'static str,
    pub empty_text: &'static str,
    pub search_input: &'a Entity<InputState>,
    pub scroll: &'a UniformListScrollHandle,
}

pub(super) fn render_active_filter_chips<K: 'static>(
    bar_id: &'static str,
    noun: &'static str,
    included: impl IntoIterator<Item = FacetChip<K>>,
    excluded: impl IntoIterator<Item = FacetChip<K>>,
    on_remove_inc: fn(&mut BookmarksView, &K, &mut Context<BookmarksView>),
    on_remove_exc: fn(&mut BookmarksView, &K, &mut Context<BookmarksView>),
    cx: &Context<BookmarksView>,
) -> AnyElement {
    let mut bar = h_flex()
        .id(bar_id)
        .w_full()
        .h(px(CHIP_ROW_HEIGHT_PX))
        .items_center()
        .gap_1p5()
        .overflow_x_scroll();

    for chip in included {
        let key = chip.key;
        let short = truncate_chip_label(&chip.full_label, MAX_CHIP_CHARS);
        bar = bar.child(
            div().flex_shrink_0().child(
                Button::new(chip.id)
                    .primary()
                    .xsmall()
                    .label(format!("+ {short}"))
                    .tooltip(format!("Remove included {noun} {}", chip.full_label))
                    .icon(IconName::Close)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_remove_inc(this, &key, cx);
                    })),
            ),
        );
    }

    for chip in excluded {
        let key = chip.key;
        let short = truncate_chip_label(&chip.full_label, MAX_CHIP_CHARS);
        bar = bar.child(
            div().flex_shrink_0().child(
                Button::new(chip.id)
                    .danger()
                    .xsmall()
                    .label(format!("- {short}"))
                    .tooltip(format!("Remove excluded {noun} {}", chip.full_label))
                    .icon(IconName::Close)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_remove_exc(this, &key, cx);
                    })),
            ),
        );
    }

    bar.into_any_element()
}

pub(super) fn render_facet_row(
    spec: &FacetRowSpec<'_>,
    leading: AnyElement,
    on_include: impl Fn(&mut BookmarksView, &mut Context<BookmarksView>) + 'static,
    on_exclude: impl Fn(&mut BookmarksView, &mut Context<BookmarksView>) + 'static,
    cx: &Context<BookmarksView>,
) -> AnyElement {
    let is_included = spec.state == TagFilterState::Included;
    let is_excluded = spec.state == TagFilterState::Excluded;
    let noun = spec.noun;
    let name = spec.display_name;

    let include_btn = if is_included {
        Button::new(SharedString::from(format!(
            "{}-inc-{}",
            spec.id_prefix, spec.index
        )))
        .primary()
        .xsmall()
        .icon(IconName::Plus)
        .tooltip(format!("Remove included {noun}"))
        .accessibility_label(format!("Remove included {noun} {name}"))
    } else {
        Button::new(SharedString::from(format!(
            "{}-inc-{}",
            spec.id_prefix, spec.index
        )))
        .ghost()
        .xsmall()
        .icon(IconName::Plus)
        .tooltip(format!("Include {noun}"))
        .accessibility_label(format!("Include {noun} {name}"))
    }
    .on_click(cx.listener(move |this, _, _, cx| on_include(this, cx)));

    let exclude_btn = if is_excluded {
        Button::new(SharedString::from(format!(
            "{}-exc-{}",
            spec.id_prefix, spec.index
        )))
        .danger()
        .xsmall()
        .icon(IconName::Minus)
        .tooltip(format!("Remove excluded {noun}"))
        .accessibility_label(format!("Remove excluded {noun} {name}"))
    } else {
        Button::new(SharedString::from(format!(
            "{}-exc-{}",
            spec.id_prefix, spec.index
        )))
        .ghost()
        .xsmall()
        .icon(IconName::Minus)
        .tooltip(format!("Exclude {noun}"))
        .accessibility_label(format!("Exclude {noun} {name}"))
    }
    .on_click(cx.listener(move |this, _, _, cx| on_exclude(this, cx)));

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
        .child(leading)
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
                        .child(spec.count.to_string()),
                )
                .child(include_btn)
                .child(exclude_btn),
        )
        .into_any_element()
}

pub(super) fn render_facet_panel(
    spec: &FacetPanelSpec<'_>,
    chips: AnyElement,
    render_rows: impl Fn(&mut BookmarksView, Range<usize>, &mut Context<BookmarksView>) -> Vec<AnyElement>
    + 'static,
    cx: &Context<BookmarksView>,
) -> AnyElement {
    let list_body = if spec.count == 0 {
        h_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(spec.empty_text)
            .into_any_element()
    } else {
        div()
            .relative()
            .size_full()
            .child(
                uniform_list(
                    spec.list_id,
                    spec.count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        render_rows(this, range, cx)
                    }),
                )
                .track_scroll(spec.scroll)
                .size_full(),
            )
            .child(ScrollableMask::new(Axis::Vertical, spec.scroll).id(spec.mask_id))
            .child(Scrollbar::vertical(spec.scroll))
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
                .child(chips)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(spec.search_input).cleanable(true)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{} {}", spec.count, spec.plural_noun)),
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
