//! Bookmark visibility, AI classification, age-rating, and tag-source filter checkboxes.
use gpui_kit::component::{ActiveTheme, checkbox::Checkbox, h_flex};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use crate::ui::WorkspaceView;

impl WorkspaceView {
    fn filter_divider(cx: &Context<Self>) -> AnyElement {
        div()
            .w(px(1.))
            .h(px(16.))
            .bg(cx.theme().border)
            .into_any_element()
    }

    pub(super) fn render_filter_checkboxes(&self, cx: &Context<Self>) -> AnyElement {
        let filter = &self.browse.filter;

        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_4()
            .child(
                Checkbox::new("filter-public")
                    .label("Public")
                    .checked(filter.show_public)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_public = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(
                Checkbox::new("filter-private")
                    .label("Private")
                    .checked(filter.show_private)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_private = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(Self::filter_divider(cx))
            .child(
                Checkbox::new("filter-non-ai")
                    .label("Non-AI")
                    .checked(filter.show_non_ai)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_non_ai = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(
                Checkbox::new("filter-ai")
                    .label("AI")
                    .checked(filter.show_ai)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_ai = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(Self::filter_divider(cx))
            .child(
                Checkbox::new("filter-safe")
                    .label("Safe")
                    .checked(filter.show_safe)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_safe = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(
                Checkbox::new("filter-r18")
                    .label("R-18")
                    .checked(filter.show_r18)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_r18 = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(
                Checkbox::new("filter-r18g")
                    .label("R-18G")
                    .checked(filter.show_r18g)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_r18g = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(Self::filter_divider(cx))
            .child(
                Checkbox::new("filter-artist-tags")
                    .label("Artist tags")
                    .checked(filter.show_artist_tags)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_artist_tags = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .child(
                Checkbox::new("filter-user-tags")
                    .label("User tags")
                    .checked(filter.show_user_tags)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.browse.filter.show_user_tags = *checked;
                        this.on_filter_changed(cx);
                    })),
            )
            .into_any_element()
    }
}
