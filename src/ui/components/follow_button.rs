//! Shared artist Follow toggle button and Public/Private follow controls.
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex,
};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window};

use crate::pixiv::FollowState;

/// Renders the standard primary/outline `"Follow"` / `"Following"` button.
pub fn render_follow_button<V: 'static>(
    id: impl Into<SharedString>,
    is_followed: bool,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &Context<V>,
) -> AnyElement {
    let btn = Button::new(id.into())
        .small()
        .icon(if is_followed {
            IconName::UserCheck
        } else {
            IconName::UserPlus
        })
        .label(if is_followed { "Following" } else { "Follow" })
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }));
    let btn = if is_followed {
        btn.outline()
    } else {
        btn.primary()
    };
    btn.into_any_element()
}

/// Renders the Artist Profile `[Follow/Following]` + `[Public/Private]` control pair.
pub fn render_follow_controls<V: 'static>(
    state: FollowState,
    on_click: fn(&mut V, bool, &mut Window, &mut Context<V>),
    cx: &Context<V>,
) -> AnyElement {
    let follow_btn = render_follow_button(
        "artist-follow-public",
        state.is_followed(),
        move |this, window, cx| on_click(this, false, window, cx),
        cx,
    );

    let (vis_icon, vis_label, vis_tooltip) = match state {
        FollowState::Private => (
            IconName::Lock,
            "Private",
            "Private follow (click to switch to Public)",
        ),
        FollowState::Public => (
            IconName::LockOpen,
            "Public",
            "Public follow (click to switch to Private)",
        ),
        FollowState::NotFollowed => (IconName::Lock, "Private", "Follow privately"),
    };
    let private_btn = Button::new("artist-follow-private")
        .small()
        .outline()
        .icon(vis_icon)
        .label(vis_label)
        .tooltip(vis_tooltip)
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, true, window, cx);
        }));

    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(follow_btn)
        .child(private_btn)
        .into_any_element()
}
