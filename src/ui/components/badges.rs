//! Shared content rating (`R-18` / `R-18G`), `AI`, and translucent overlay counter pills.
use gpui_kit::base::StyledExt;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};

/// Renders the `AI`-generated warning pill (`solid` for detail stats, translucent for card overlays).
pub fn render_ai_badge<V: 'static>(solid: bool, cx: &Context<V>) -> AnyElement {
    let base = div()
        .py_0p5()
        .text_xs()
        .text_color(cx.theme().warning_foreground)
        .child("AI");
    if solid {
        base.px_1p5()
            .rounded(cx.theme().radius)
            .bg(cx.theme().warning)
            .font_semibold()
            .into_any_element()
    } else {
        base.px_1()
            .rounded_sm()
            .bg(cx.theme().warning.opacity(0.9))
            .into_any_element()
    }
}

/// Renders the `R-18` / `R-18G` danger pill (`solid` for detail stats, translucent for card overlays).
pub fn render_x_restrict_badge<V: 'static>(
    x_restrict: i64,
    solid: bool,
    cx: &Context<V>,
) -> AnyElement {
    let label = if x_restrict >= 2 { "R-18G" } else { "R-18" };
    let base = div()
        .py_0p5()
        .text_xs()
        .text_color(cx.theme().danger_foreground)
        .child(label);
    if solid {
        base.px_1p5()
            .rounded(cx.theme().radius)
            .bg(cx.theme().danger)
            .font_semibold()
            .into_any_element()
    } else {
        base.px_1()
            .rounded_sm()
            .bg(cx.theme().danger.opacity(0.9))
            .into_any_element()
    }
}

/// Renders a translucent overlay pill for page counts, rank badges, or lightbox page counters.
pub fn render_overlay_pill<V: 'static>(
    label: impl Into<SharedString>,
    bordered: bool,
    cx: &Context<V>,
) -> AnyElement {
    div()
        .rounded(cx.theme().radius)
        .text_xs()
        .text_color(cx.theme().foreground)
        .when(bordered, |pill| {
            pill.px_2p5()
                .py_1()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background.opacity(0.88))
                .font_semibold()
        })
        .when(!bordered, |pill| {
            pill.px_1p5()
                .py_0p5()
                .bg(cx.theme().background.opacity(0.8))
        })
        .child(label.into())
        .into_any_element()
}
