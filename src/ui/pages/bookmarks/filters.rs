//! Bookmark visibility, AI classification, age-rating, and tag-source filter checkboxes.
use gpui_kit::component::{ActiveTheme, checkbox::Checkbox, h_flex};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use super::BookmarksView;
use crate::db::FilterState;

impl BookmarksView {
    fn filter_divider(cx: &Context<Self>) -> AnyElement {
        div()
            .w(px(1.))
            .h(px(16.))
            .bg(cx.theme().border)
            .into_any_element()
    }

    fn filter_checkbox(
        id: &'static str,
        label: &'static str,
        checked: bool,
        set: fn(&mut FilterState, bool),
        cx: &Context<Self>,
    ) -> AnyElement {
        Checkbox::new(id)
            .label(label)
            .checked(checked)
            .on_click(cx.listener(move |this, checked, _, cx| {
                set(&mut this.filter, *checked);
                this.on_filter_changed(cx);
            }))
            .into_any_element()
    }

    pub(super) fn render_filter_checkboxes(&self, cx: &Context<Self>) -> AnyElement {
        let f = &self.filter;

        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_4()
            .child(Self::filter_checkbox(
                "filter-public",
                "Public",
                f.show_public,
                |s, v| s.show_public = v,
                cx,
            ))
            .child(Self::filter_checkbox(
                "filter-private",
                "Private",
                f.show_private,
                |s, v| s.show_private = v,
                cx,
            ))
            .child(Self::filter_divider(cx))
            .child(Self::filter_checkbox(
                "filter-non-ai",
                "Non-AI",
                f.show_non_ai,
                |s, v| s.show_non_ai = v,
                cx,
            ))
            .child(Self::filter_checkbox(
                "filter-ai",
                "AI",
                f.show_ai,
                |s, v| s.show_ai = v,
                cx,
            ))
            .child(Self::filter_divider(cx))
            .child(Self::filter_checkbox(
                "filter-safe",
                "Safe",
                f.show_safe,
                |s, v| s.show_safe = v,
                cx,
            ))
            .child(Self::filter_checkbox(
                "filter-r18",
                "R-18",
                f.show_r18,
                |s, v| s.show_r18 = v,
                cx,
            ))
            .child(Self::filter_checkbox(
                "filter-r18g",
                "R-18G",
                f.show_r18g,
                |s, v| s.show_r18g = v,
                cx,
            ))
            .child(Self::filter_divider(cx))
            .child(Self::filter_checkbox(
                "filter-artist-tags",
                "Artist tags",
                f.show_artist_tags,
                |s, v| s.show_artist_tags = v,
                cx,
            ))
            .child(Self::filter_checkbox(
                "filter-user-tags",
                "User tags",
                f.show_user_tags,
                |s, v| s.show_user_tags = v,
                cx,
            ))
            .into_any_element()
    }
}
