//! Fullscreen illustration lightbox overlay with keyboard/arrow page navigation
//! and `Cmd`/`Ctrl` `+`/`-`/`0` zoom controls.
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::Scrollbar,
    spinner::Spinner,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Window, black, div, img, point, px,
};

use super::IllustDetailView;
use crate::ui::events::NavEvent;

pub const LIGHTBOX_ZOOM_MIN_PCT: u16 = 50;
pub const LIGHTBOX_ZOOM_MAX_PCT: u16 = 400;
pub const LIGHTBOX_ZOOM_DEFAULT_PCT: u16 = 100;
pub const LIGHTBOX_ZOOM_STEP_PCT: u16 = 25;
const LIGHTBOX_ZOOM_PADDING_PX: f32 = 96.0;
const LIGHTBOX_PAN_STEP_PX: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LightboxAction {
    Close,
    PrevPage,
    NextPage,
    PanUp,
    PanDown,
    PanLeft,
    PanRight,
    ZoomIn,
    ZoomOut,
    ResetZoom,
}

#[must_use]
pub(super) fn classify_lightbox_key(
    key: &str,
    key_char: Option<&str>,
    accel: bool,
    is_zoomed: bool,
) -> Option<LightboxAction> {
    if key == "escape" {
        return Some(LightboxAction::Close);
    }
    if accel {
        if matches!(key, "+" | "=") || matches!(key_char, Some("+" | "=")) {
            return Some(LightboxAction::ZoomIn);
        }
        if matches!(key, "-" | "_") || matches!(key_char, Some("-" | "_")) {
            return Some(LightboxAction::ZoomOut);
        }
        if key == "0" || key_char == Some("0") {
            return Some(LightboxAction::ResetZoom);
        }
        return match key {
            "left" => Some(LightboxAction::PrevPage),
            "right" => Some(LightboxAction::NextPage),
            _ => None,
        };
    }
    if is_zoomed {
        return match key {
            "up" => Some(LightboxAction::PanUp),
            "down" => Some(LightboxAction::PanDown),
            "left" => Some(LightboxAction::PanLeft),
            "right" => Some(LightboxAction::PanRight),
            _ => None,
        };
    }
    match key {
        "left" | "up" => Some(LightboxAction::PrevPage),
        "right" | "down" => Some(LightboxAction::NextPage),
        _ => None,
    }
}

#[must_use]
pub(super) fn compute_panned_offset(
    current: (f32, f32),
    max_extent: (f32, f32),
    delta: (f32, f32),
) -> (f32, f32) {
    let min_x = -max_extent.0.max(0.0);
    let min_y = -max_extent.1.max(0.0);
    let next_x = (current.0 + delta.0).clamp(min_x, 0.0);
    let next_y = (current.1 + delta.1).clamp(min_y, 0.0);
    (next_x, next_y)
}

pub struct LightboxState {
    pub page_index: Option<usize>,
    pub zoom_pct: u16,
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub scroll: ScrollHandle,
}

impl Default for LightboxState {
    fn default() -> Self {
        Self {
            page_index: None,
            zoom_pct: LIGHTBOX_ZOOM_DEFAULT_PCT,
            viewport_width: 1200.0,
            viewport_height: 800.0,
            scroll: ScrollHandle::new(),
        }
    }
}

impl LightboxState {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.page_index.is_some()
    }

    pub fn open(&mut self, index: usize, total_pages: usize) {
        if total_pages == 0 {
            return;
        }
        self.page_index = Some(index.min(total_pages.saturating_sub(1)));
        self.zoom_pct = LIGHTBOX_ZOOM_DEFAULT_PCT;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    pub fn close(&mut self) {
        self.page_index = None;
        self.zoom_pct = LIGHTBOX_ZOOM_DEFAULT_PCT;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    pub const fn sync_viewport(&mut self, width: f32, height: f32) {
        self.viewport_width = width.max(320.0);
        self.viewport_height = height.max(240.0);
    }

    pub fn step_page(&mut self, delta: isize, total_pages: usize) -> bool {
        let Some(current) = self.page_index else {
            return false;
        };
        let Some(last) = total_pages.checked_sub(1) else {
            return false;
        };
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(last)
        };
        if next == current {
            return false;
        }
        self.page_index = Some(next);
        self.zoom_pct = LIGHTBOX_ZOOM_DEFAULT_PCT;
        self.scroll.set_offset(point(px(0.), px(0.)));
        true
    }

    pub fn zoom_in(&mut self) -> bool {
        let next = self
            .zoom_pct
            .saturating_add(LIGHTBOX_ZOOM_STEP_PCT)
            .min(LIGHTBOX_ZOOM_MAX_PCT);
        if next == self.zoom_pct {
            return false;
        }
        self.zoom_pct = next;
        true
    }

    pub fn zoom_out(&mut self) -> bool {
        let next = self
            .zoom_pct
            .saturating_sub(LIGHTBOX_ZOOM_STEP_PCT)
            .max(LIGHTBOX_ZOOM_MIN_PCT);
        if next == self.zoom_pct {
            return false;
        }
        self.zoom_pct = next;
        if self.zoom_pct <= LIGHTBOX_ZOOM_DEFAULT_PCT {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        true
    }

    pub fn reset_zoom(&mut self) -> bool {
        if self.zoom_pct == LIGHTBOX_ZOOM_DEFAULT_PCT {
            return false;
        }
        self.zoom_pct = LIGHTBOX_ZOOM_DEFAULT_PCT;
        self.scroll.set_offset(point(px(0.), px(0.)));
        true
    }

    pub fn pan(&self, dx: f32, dy: f32) -> bool {
        let current = self.scroll.offset();
        let max_offset = self.scroll.max_offset();
        let cur_x: f32 = current.x.into();
        let cur_y: f32 = current.y.into();
        let max_x: f32 = max_offset.x.into();
        let max_y: f32 = max_offset.y.into();
        let (next_x, next_y) = compute_panned_offset((cur_x, cur_y), (max_x, max_y), (dx, dy));
        if (next_x - cur_x).abs() < 0.5 && (next_y - cur_y).abs() < 0.5 {
            return false;
        }
        self.scroll.set_offset(point(px(next_x), px(next_y)));
        true
    }

    #[must_use]
    pub fn image_box_size(&self, natural_size: Option<(f32, f32)>) -> (f32, f32) {
        let fit_w = (self.viewport_width - 128.0).max(200.0);
        let fit_h = (self.viewport_height - 96.0).max(200.0);
        let (base_w, base_h) = match natural_size {
            Some((nw, nh)) if nw > 0.0 && nh > 0.0 => {
                let ratio = (fit_w / nw).min(fit_h / nh);
                (nw * ratio, nh * ratio)
            }
            _ => (fit_w, fit_h),
        };
        let scale = f32::from(self.zoom_pct) / 100.0;
        (base_w * scale, base_h * scale)
    }

    #[must_use]
    pub fn scroll_content_size(&self, box_w: f32, box_h: f32) -> (f32, f32) {
        (
            (box_w + LIGHTBOX_ZOOM_PADDING_PX).max(self.viewport_width),
            (box_h + LIGHTBOX_ZOOM_PADDING_PX).max(self.viewport_height),
        )
    }
}

impl IllustDetailView {
    pub fn open_lightbox(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let total = self.state.page_urls.len();
        if total == 0 {
            return;
        }
        self.state.lightbox.open(index, total);
        window.focus(&self.lightbox_focus, cx);
        cx.emit(NavEvent::LightboxChanged {
            restore_shell_focus: false,
        });
        cx.notify();
    }

    pub fn close_lightbox(&mut self, restore_shell_focus: bool, cx: &mut Context<Self>) {
        if self.state.lightbox.is_open() {
            self.state.lightbox.close();
            cx.emit(NavEvent::LightboxChanged {
                restore_shell_focus,
            });
            cx.notify();
        }
    }

    pub(super) fn apply_lightbox_action(
        &mut self,
        action: LightboxAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total = self.state.page_urls.len();
        let changed = match action {
            LightboxAction::Close => {
                self.close_lightbox(true, cx);
                return;
            }
            LightboxAction::PrevPage => self.state.lightbox.step_page(-1, total),
            LightboxAction::NextPage => self.state.lightbox.step_page(1, total),
            LightboxAction::PanUp => self.state.lightbox.pan(0.0, LIGHTBOX_PAN_STEP_PX),
            LightboxAction::PanDown => self.state.lightbox.pan(0.0, -LIGHTBOX_PAN_STEP_PX),
            LightboxAction::PanLeft => self.state.lightbox.pan(LIGHTBOX_PAN_STEP_PX, 0.0),
            LightboxAction::PanRight => self.state.lightbox.pan(-LIGHTBOX_PAN_STEP_PX, 0.0),
            LightboxAction::ZoomIn => self.state.lightbox.zoom_in(),
            LightboxAction::ZoomOut => self.state.lightbox.zoom_out(),
            LightboxAction::ResetZoom => self.state.lightbox.reset_zoom(),
        };
        window.focus(&self.lightbox_focus, cx);
        if changed {
            cx.notify();
        }
    }
}

/// Root-mounted fullscreen lightbox overlay backed by [`IllustDetailView`].
pub struct LightboxOverlayView {
    detail: Entity<IllustDetailView>,
}

impl LightboxOverlayView {
    #[must_use]
    pub const fn new(detail: Entity<IllustDetailView>) -> Self {
        Self { detail }
    }

    fn on_lightbox_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let accel = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        let is_zoomed = self.detail.read(cx).state.lightbox.zoom_pct > LIGHTBOX_ZOOM_DEFAULT_PCT;
        if let Some(action) = classify_lightbox_key(
            event.keystroke.key.as_str(),
            event.keystroke.key_char.as_deref(),
            accel,
            is_zoomed,
        ) {
            cx.stop_propagation();
            self.detail.update(cx, |detail, cx| {
                detail.apply_lightbox_action(action, window, cx);
            });
        }
    }

    fn render_lightbox_toolbar(
        index: usize,
        total: usize,
        zoom_pct: u16,
        cx: &Context<Self>,
    ) -> AnyElement {
        let radius = cx.theme().radius;

        let controls = h_flex()
            .id("lightbox-toolbar-controls")
            .items_center()
            .gap_1()
            .p_1()
            .rounded(radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background.opacity(0.88))
            .shadow_md()
            .on_click(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                Button::new("lightbox-zoom-out")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Minus)
                    .disabled(zoom_pct <= LIGHTBOX_ZOOM_MIN_PCT)
                    .tooltip("Zoom out (Cmd/Ctrl -)")
                    .accessibility_label("Zoom out")
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.detail.update(cx, |detail, cx| {
                            detail.apply_lightbox_action(LightboxAction::ZoomOut, window, cx);
                        });
                    })),
            )
            .child(
                Button::new("lightbox-zoom-reset")
                    .ghost()
                    .xsmall()
                    .label(format!("{zoom_pct}%"))
                    .tooltip("Reset zoom (Cmd/Ctrl 0)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.detail.update(cx, |detail, cx| {
                            detail.apply_lightbox_action(LightboxAction::ResetZoom, window, cx);
                        });
                    })),
            )
            .child(
                Button::new("lightbox-zoom-in")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .disabled(zoom_pct >= LIGHTBOX_ZOOM_MAX_PCT)
                    .tooltip("Zoom in (Cmd/Ctrl +)")
                    .accessibility_label("Zoom in")
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.detail.update(cx, |detail, cx| {
                            detail.apply_lightbox_action(LightboxAction::ZoomIn, window, cx);
                        });
                    })),
            )
            .child(
                Button::new("lightbox-close")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .accessibility_label("Close fullscreen")
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.detail.update(cx, |detail, cx| {
                            detail.close_lightbox(true, cx);
                        });
                    })),
            );

        h_flex()
            .absolute()
            .top_3()
            .left_4()
            .right_4()
            .items_center()
            .justify_between()
            .child(div().when(total > 1, |slot| {
                slot.px_2p5()
                    .py_1()
                    .rounded(radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background.opacity(0.88))
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(format!("{} / {total}", index.saturating_add(1)))
            }))
            .child(controls)
            .into_any_element()
    }

    fn render_lightbox_nav_button(is_prev: bool, disabled: bool, cx: &Context<Self>) -> AnyElement {
        let (id, icon, tooltip, action) = if is_prev {
            (
                "lightbox-prev",
                IconName::ChevronLeft,
                "Previous image (←)",
                LightboxAction::PrevPage,
            )
        } else {
            (
                "lightbox-next",
                IconName::ChevronRight,
                "Next image (→)",
                LightboxAction::NextPage,
            )
        };

        let mut wrapper = div()
            .absolute()
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .px_3();
        wrapper = if is_prev {
            wrapper.left_0()
        } else {
            wrapper.right_0()
        };

        wrapper
            .child(
                Button::new(id)
                    .outline()
                    .small()
                    .rounded_full()
                    .bg(cx.theme().background.opacity(0.85))
                    .icon(icon)
                    .disabled(disabled)
                    .tooltip(tooltip)
                    .accessibility_label(tooltip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.detail.update(cx, |detail, cx| {
                            detail.apply_lightbox_action(action, window, cx);
                        });
                    })),
            )
            .into_any_element()
    }

    fn render_lightbox_canvas(&self, index: usize, url: String, cx: &Context<Self>) -> AnyElement {
        let (box_w, box_h, content_w, content_h, is_zoomed, scroll) = {
            let detail = self.detail.read(cx);
            let natural_size = if index == 0 {
                detail.state.illust.as_ref().and_then(|illust| {
                    let w = u16::try_from(illust.width).ok().map(f32::from)?;
                    let h = u16::try_from(illust.height).ok().map(f32::from)?;
                    Some((w, h))
                })
            } else {
                None
            };
            let (box_w, box_h) = detail.state.lightbox.image_box_size(natural_size);
            let (content_w, content_h) = detail.state.lightbox.scroll_content_size(box_w, box_h);
            let is_zoomed = detail.state.lightbox.zoom_pct > LIGHTBOX_ZOOM_DEFAULT_PCT;
            (
                box_w,
                box_h,
                content_w,
                content_h,
                is_zoomed,
                detail.state.lightbox.scroll.clone(),
            )
        };
        let radius = cx.theme().radius;
        let spinner_color = cx.theme().primary;

        let image_el = div()
            .id(SharedString::from(format!("lightbox-img-{index}")))
            .flex_shrink_0()
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                let focus = this.detail.read(cx).lightbox_focus.clone();
                window.focus(&focus, cx);
            }))
            .child(
                img(SharedString::from(url))
                    .w(px(box_w))
                    .h(px(box_h))
                    .rounded(radius)
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || {
                        h_flex()
                            .w(px(box_w))
                            .h(px(box_h))
                            .items_center()
                            .justify_center()
                            .child(Spinner::new().color(spinner_color))
                            .into_any_element()
                    }),
            );

        if is_zoomed {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("lightbox-scroll-canvas")
                        .size_full()
                        .flex()
                        .overflow_scroll()
                        .track_scroll(&scroll)
                        .child(
                            div()
                                .id("lightbox-scroll-content")
                                .w(px(content_w))
                                .h(px(content_h))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.detail.update(cx, |detail, cx| {
                                        detail.close_lightbox(true, cx);
                                    });
                                }))
                                .child(image_el),
                        ),
                )
                .child(Scrollbar::vertical(&scroll))
                .child(Scrollbar::horizontal(&scroll))
                .into_any_element()
        } else {
            div()
                .id("lightbox-fit-canvas")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.detail.update(cx, |detail, cx| {
                        detail.close_lightbox(true, cx);
                    });
                }))
                .child(image_el)
                .into_any_element()
        }
    }
}

impl Render for LightboxOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.detail.update(cx, |detail, _| {
            detail
                .state
                .lightbox
                .sync_viewport(f32::from(viewport.width), f32::from(viewport.height));
        });

        let (index, url, total, zoom_pct, focus) = {
            let detail = self.detail.read(cx);
            let Some(index) = detail.state.lightbox.page_index else {
                return div().into_any_element();
            };
            let Some(url) = detail.state.page_urls.get(index).cloned() else {
                return div().into_any_element();
            };
            (
                index,
                url,
                detail.state.page_urls.len(),
                detail.state.lightbox.zoom_pct,
                detail.lightbox_focus.clone(),
            )
        };

        let mut overlay = div()
            .id("illust-lightbox-overlay")
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .bg(black().opacity(0.92))
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::on_lightbox_key_down))
            .child(self.render_lightbox_canvas(index, url, cx));

        if total > 1 {
            overlay = overlay
                .child(Self::render_lightbox_nav_button(true, index == 0, cx))
                .child(Self::render_lightbox_nav_button(
                    false,
                    index.saturating_add(1) >= total,
                    cx,
                ));
        }

        overlay
            .child(Self::render_lightbox_toolbar(index, total, zoom_pct, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LIGHTBOX_ZOOM_DEFAULT_PCT, LIGHTBOX_ZOOM_MAX_PCT, LIGHTBOX_ZOOM_MIN_PCT, LightboxAction,
        LightboxState, classify_lightbox_key, compute_panned_offset,
    };

    #[test]
    fn lightbox_navigation_clamps_to_bounds_and_resets_zoom() {
        let mut lb = LightboxState::default();
        assert!(!lb.is_open());

        lb.open(1, 3);
        assert_eq!(lb.page_index, Some(1));
        assert!(lb.zoom_in());
        assert_eq!(lb.zoom_pct, 125);

        assert!(lb.step_page(1, 3));
        assert_eq!(lb.page_index, Some(2));
        assert_eq!(lb.zoom_pct, LIGHTBOX_ZOOM_DEFAULT_PCT);
        assert!(!lb.step_page(1, 3));

        assert!(lb.step_page(-1, 3));
        assert_eq!(lb.page_index, Some(1));
        assert!(lb.step_page(-1, 3));
        assert_eq!(lb.page_index, Some(0));
        assert!(!lb.step_page(-1, 3));

        lb.close();
        assert!(!lb.is_open());
    }

    #[test]
    fn lightbox_zoom_steps_clamp_between_50_and_400_and_reset() {
        let mut lb = LightboxState::default();
        lb.open(0, 1);

        for _ in 0..20 {
            lb.zoom_in();
        }
        assert_eq!(lb.zoom_pct, LIGHTBOX_ZOOM_MAX_PCT);
        assert!(!lb.zoom_in());

        assert!(lb.reset_zoom());
        assert_eq!(lb.zoom_pct, LIGHTBOX_ZOOM_DEFAULT_PCT);
        assert!(!lb.reset_zoom());

        for _ in 0..10 {
            lb.zoom_out();
        }
        assert_eq!(lb.zoom_pct, LIGHTBOX_ZOOM_MIN_PCT);
        assert!(!lb.zoom_out());
    }

    #[test]
    fn lightbox_key_classifier_handles_arrows_escape_and_cmd_ctrl_zoom() {
        assert_eq!(
            classify_lightbox_key("escape", None, false, false),
            Some(LightboxAction::Close)
        );
        assert_eq!(
            classify_lightbox_key("left", None, false, false),
            Some(LightboxAction::PrevPage)
        );
        assert_eq!(
            classify_lightbox_key("right", None, false, false),
            Some(LightboxAction::NextPage)
        );
        assert_eq!(
            classify_lightbox_key("up", None, false, true),
            Some(LightboxAction::PanUp)
        );
        assert_eq!(
            classify_lightbox_key("down", None, false, true),
            Some(LightboxAction::PanDown)
        );
        assert_eq!(
            classify_lightbox_key("left", None, false, true),
            Some(LightboxAction::PanLeft)
        );
        assert_eq!(
            classify_lightbox_key("right", None, false, true),
            Some(LightboxAction::PanRight)
        );
        assert_eq!(
            classify_lightbox_key("left", None, true, true),
            Some(LightboxAction::PrevPage)
        );
        assert_eq!(
            classify_lightbox_key("right", None, true, true),
            Some(LightboxAction::NextPage)
        );
        assert_eq!(
            classify_lightbox_key("=", Some("="), true, false),
            Some(LightboxAction::ZoomIn)
        );
        assert_eq!(
            classify_lightbox_key("+", Some("+"), true, false),
            Some(LightboxAction::ZoomIn)
        );
        assert_eq!(
            classify_lightbox_key("-", Some("-"), true, false),
            Some(LightboxAction::ZoomOut)
        );
        assert_eq!(
            classify_lightbox_key("0", Some("0"), true, false),
            Some(LightboxAction::ResetZoom)
        );
        assert_eq!(classify_lightbox_key("=", Some("="), false, false), None);
    }

    #[test]
    fn lightbox_panning_clamps_within_scroll_bounds() {
        assert_eq!(
            compute_panned_offset((0.0, 0.0), (400.0, 300.0), (-120.0, -120.0)),
            (-120.0, -120.0)
        );
        assert_eq!(
            compute_panned_offset((-350.0, -250.0), (400.0, 300.0), (-120.0, -120.0)),
            (-400.0, -300.0)
        );
        assert_eq!(
            compute_panned_offset((-50.0, -40.0), (400.0, 300.0), (120.0, 120.0)),
            (0.0, 0.0)
        );
    }

    #[test]
    fn zoomed_scroll_content_expands_both_horizontally_and_vertically() {
        let mut lb = LightboxState::default();
        lb.sync_viewport(1200.0, 800.0);
        lb.open(0, 1);

        let (fit_w, fit_h) = lb.image_box_size(Some((2000.0, 1200.0)));
        assert!(fit_w <= 1200.0);
        assert!(fit_h <= 800.0);

        // Zoom to 200%: both axes must exceed the viewport so both horizontal and vertical scroll work.
        for _ in 0..4 {
            lb.zoom_in();
        }
        assert_eq!(lb.zoom_pct, 200);
        let (zoom_w, zoom_h) = lb.image_box_size(Some((2000.0, 1200.0)));
        let (content_w, content_h) = lb.scroll_content_size(zoom_w, zoom_h);
        assert!(content_w > 1200.0);
        assert!(content_h > 800.0);
    }
}
