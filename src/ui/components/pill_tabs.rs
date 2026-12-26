//! Shared segmented primary-vs-ghost pill tab bar used across Feeds, Search, and Artist Profile.
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window};

/// Descriptor for one button inside [`render_pill_tabs`].
pub struct PillTab<T: Copy + 'static> {
    pub id: SharedString,
    pub value: T,
    pub label: SharedString,
    pub icon: Option<IconName>,
    pub selected: bool,
}

impl<T: Copy + 'static> PillTab<T> {
    #[must_use]
    pub fn new(
        id: impl Into<SharedString>,
        value: T,
        label: impl Into<SharedString>,
        selected: bool,
    ) -> Self {
        Self {
            id: id.into(),
            value,
            label: label.into(),
            icon: None,
            selected,
        }
    }

    #[must_use]
    pub const fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// Renders a single primary-when-selected / ghost-when-idle small pill tab button.
pub fn render_pill_tab<V: 'static, T: Copy + 'static>(
    tab: PillTab<T>,
    on_select: fn(&mut V, T, &mut Window, &mut Context<V>),
    cx: &Context<V>,
) -> AnyElement {
    let value = tab.value;
    let mut btn = Button::new(tab.id).small().label(tab.label);
    if let Some(icon) = tab.icon {
        btn = btn.icon(icon);
    }
    let btn = btn.on_click(cx.listener(move |this, _, window, cx| {
        on_select(this, value, window, cx);
    }));
    let btn = if tab.selected {
        btn.primary()
    } else {
        btn.ghost()
    };
    btn.into_any_element()
}

/// Renders a horizontal (optionally wrapping) group of pill tab buttons.
pub fn render_pill_tabs<V: 'static, T: Copy + 'static>(
    tabs: impl IntoIterator<Item = PillTab<T>>,
    wrap: bool,
    on_select: fn(&mut V, T, &mut Window, &mut Context<V>),
    cx: &Context<V>,
) -> AnyElement {
    let mut row = h_flex()
        .items_center()
        .when(wrap, |r| r.w_full().flex_wrap().gap_1p5())
        .when(!wrap, Styled::gap_1);
    for tab in tabs {
        row = row.child(render_pill_tab(tab, on_select, cx));
    }
    row.into_any_element()
}
