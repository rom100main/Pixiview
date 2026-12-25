//! Shared centered loading, empty, and paginated-list status views.
use gpui_kit::component::{
    ActiveTheme,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};

use crate::ui::async_state::PaginatedList;

/// Renders a vertically centered spinner with an optional status caption.
pub fn render_loading_state<V: 'static>(
    message: Option<SharedString>,
    warning_tone: bool,
    cx: &Context<V>,
) -> AnyElement {
    let text_color = if warning_tone {
        cx.theme().warning
    } else {
        cx.theme().muted_foreground
    };
    v_flex()
        .w_full()
        .py_12()
        .items_center()
        .justify_center()
        .gap_3()
        .child(Spinner::new().color(cx.theme().primary))
        .when_some(message, |col, msg| {
            col.child(div().text_sm().text_color(text_color).child(msg))
        })
        .into_any_element()
}

/// Renders a centered empty-state message with an optional trailing action element.
pub fn render_empty_state(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    v_flex()
        .w_full()
        .py_12()
        .items_center()
        .justify_center()
        .gap_3()
        .child(
            Empty::new().header(
                EmptyHeader::new()
                    .title(EmptyTitle::new().child(title.into()))
                    .description(EmptyDescription::new().child(description.into())),
            ),
        )
        .when_some(action, ParentElement::child)
        .into_any_element()
}

/// Renders the initial-loading or empty-list body placeholder for a [`PaginatedList`],
/// returning `None` once items are present or an error banner is already shown.
pub fn render_paginated_status<V: 'static, T>(
    list: &PaginatedList<T>,
    loading_msg: Option<&str>,
    empty_title: &str,
    empty_desc: &str,
    cx: &Context<V>,
) -> Option<AnyElement> {
    if list.is_loading() && list.items.is_empty() {
        return Some(loading_msg.map_or_else(
            || {
                h_flex()
                    .w_full()
                    .py_10()
                    .justify_center()
                    .child(Spinner::new().color(cx.theme().primary))
                    .into_any_element()
            },
            |msg| render_loading_state(Some(SharedString::from(msg.to_owned())), false, cx),
        ));
    }
    if !list.is_loading() && list.items.is_empty() && list.error().is_none() {
        return Some(render_empty_state(
            empty_title.to_owned(),
            empty_desc.to_owned(),
            None,
        ));
    }
    None
}
