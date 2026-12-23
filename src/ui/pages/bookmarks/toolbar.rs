//! Top workspace toolbar: main bookmark search input, sort dropdown, and sync button.
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable;
use gpui_kit::component::{
    ActiveTheme, button::Button, h_flex, input::Input, select::Select, spinner::Spinner,
};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use super::BookmarksView;
use crate::ui::services::AppServices;

impl BookmarksView {
    pub(super) fn render_toolbar(&self, cx: &Context<Self>) -> AnyElement {
        let sync_snapshot = {
            let sync = &self.services.read(cx).sync;
            if sync.syncing {
                Ok(sync
                    .live_status(Instant::now())
                    .unwrap_or_else(|| "Syncing bookmarks…".to_owned()))
            } else {
                Err(sync
                    .last_status
                    .clone()
                    .unwrap_or_else(|| "Sync bookmarks".to_owned()))
            }
        };
        let sync_button = match sync_snapshot {
            Ok(tooltip) => Button::new("sync-bookmarks")
                .outline()
                .disabled(true)
                .tooltip(tooltip)
                .accessibility_label("Syncing bookmarks")
                .child(
                    Spinner::new()
                        .icon(IconName::RefreshCw)
                        .color(cx.theme().primary),
                ),
            Err(tooltip) => Button::new("sync-bookmarks")
                .outline()
                .icon(IconName::RefreshCw)
                .tooltip(tooltip)
                .accessibility_label("Sync bookmarks")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.services.update(cx, AppServices::start_sync);
                })),
        };

        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.search_input).cleanable(true)),
            )
            .child(
                div()
                    .w(px(180.))
                    .flex_shrink_0()
                    .child(Select::new(&self.sort_select)),
            )
            .child(div().flex_shrink_0().child(sync_button))
            .into_any_element()
    }
}
