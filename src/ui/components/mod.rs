//! Shared reusable UI components (avatars, badges, follow controls, tabs, cards, artist rows, HTML links, tag chips).
pub mod artist_row;
pub mod avatar;
pub mod badges;
pub mod follow_button;
pub mod html_text;
pub mod illust_card;
pub mod page_status;
pub mod paginated_grid;
pub mod pill_tabs;
pub mod tag_chip;

use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Div, Styled, div, transparent_black};

/// Base container with Pixiview's standard keyboard-focus outline and subtle primary tint.
pub fn focus_row_frame<V: 'static>(focused: bool, cx: &Context<V>) -> Div {
    div()
        .w_full()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(if focused {
            cx.theme().primary
        } else {
            transparent_black()
        })
        .when(focused, |row| row.bg(cx.theme().primary.opacity(0.14)))
}
