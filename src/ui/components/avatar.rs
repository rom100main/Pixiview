//! Shared user/artist avatar builder and compact clickable artist identity chip.
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, avatar::Avatar, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Rems, SharedString,
    StatefulInteractiveElement, Styled, Window, div, rems,
};

/// Renders a circular user avatar with consistent fallback icon and empty-URL filtering.
pub fn render_user_avatar(name: &str, avatar_url: Option<&str>, size: Rems) -> AnyElement {
    let url = avatar_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(ToOwned::to_owned);

    Avatar::new()
        .size(size)
        .flex_shrink_0()
        .name(name.to_owned())
        .placeholder(IconName::UserRound)
        .when_some(url, |avatar, src| avatar.src(SharedString::from(src)))
        .into_any_element()
}

/// Renders a compact clickable `[Avatar + truncated name]` chip used in cards and the favorites editor.
pub fn render_artist_chip<V: 'static>(
    id: SharedString,
    artist_id: i64,
    artist_name: &str,
    avatar_url: Option<&str>,
    on_click: fn(&mut V, i64, &mut Window, &mut Context<V>),
    cx: &Context<V>,
) -> AnyElement {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, artist_id, window, cx);
        }))
        .child(render_user_avatar(artist_name, avatar_url, rems(1.1)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(artist_name.to_owned()),
        )
        .into_any_element()
}
