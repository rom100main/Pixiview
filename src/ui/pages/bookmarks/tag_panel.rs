//! Stacked tag search box, active include/exclude chips, and virtualized tag list
//! with Japanese + greyed English translations, dynamic usage counts, and include/exclude toggles.
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};

use super::BookmarksView;
use super::facet_panel::{
    FacetChip, FacetPanelSpec, FacetRowSpec, render_active_filter_chips, render_facet_panel,
    render_facet_row,
};
use crate::db::{IndexedTagEntry, IndexedTagMeta};

impl BookmarksView {
    fn render_tag_row(
        index: usize,
        meta: &IndexedTagMeta,
        entry: IndexedTagEntry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let include_name = meta.name.clone();
        let exclude_name = meta.name.clone();
        let leading = h_flex()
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
                    .truncate()
                    .child(meta.name.clone()),
            )
            .when_some(meta.translated_name.as_ref(), |row, translated| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(translated.clone()),
                )
            })
            .into_any_element();

        render_facet_row(
            &FacetRowSpec {
                id_prefix: "tag",
                noun: "tag",
                index,
                display_name: &meta.name,
                count: entry.count,
                state: entry.state,
            },
            leading,
            move |this, cx| this.toggle_include_tag(&include_name, cx),
            move |this, cx| this.toggle_exclude_tag(&exclude_name, cx),
            cx,
        )
    }

    pub(super) fn render_tag_panel(&self, cx: &Context<Self>) -> AnyElement {
        let chips = render_active_filter_chips(
            "active-tag-chips-bar",
            "tag",
            self.filter.include_tags.iter().map(|tag| FacetChip {
                id: SharedString::from(format!("active-inc-{tag}")),
                key: tag.clone(),
                full_label: tag.clone(),
            }),
            self.filter.exclude_tags.iter().map(|tag| FacetChip {
                id: SharedString::from(format!("active-exc-{tag}")),
                key: tag.clone(),
                full_label: tag.clone(),
            }),
            |this, tag, cx| this.toggle_include_tag(tag, cx),
            |this, tag, cx| this.toggle_exclude_tag(tag, cx),
            cx,
        );

        render_facet_panel(
            &FacetPanelSpec {
                list_id: "tag-list",
                mask_id: "tag-list-scroll-mask",
                count: self.visible_tags.len(),
                plural_noun: "tags",
                empty_text: "No tags match the current filter.",
                search_input: &self.tag_search_input,
                scroll: &self.tag_list_scroll,
            },
            chips,
            |this, range, cx| {
                let Some(index) = this.services.read(cx).index.clone() else {
                    return Vec::new();
                };
                range
                    .filter_map(|ix| {
                        let entry = *this.visible_tags.get(ix)?;
                        let meta = index.tag(entry.tag_idx)?;
                        Some(Self::render_tag_row(ix, meta, entry, cx))
                    })
                    .collect()
            },
            cx,
        )
    }
}
