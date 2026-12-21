//! Root desktop shell: top `TitleBar` and `Render` implementation for [`WorkspaceView`].
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, TitleBar,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex, v_flex,
};
use gpui_kit::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use super::WorkspaceView;

impl WorkspaceView {
    fn top_bar(cx: &Context<Self>) -> impl IntoElement {
        TitleBar::new().h(px(48.)).child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px_4()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child("Pixiview"),
                ),
        )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(Self::top_bar(cx))
            .child(
                v_flex().flex_1().min_h_0().justify_center().child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("Pixiview"))
                            .description(
                                EmptyDescription::new()
                                    .child("Sign in to Pixiv to explore your bookmarks."),
                            ),
                    ),
                ),
            )
    }
}
