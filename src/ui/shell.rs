//! Root desktop shell: top `TitleBar`, auth `WebView` host, and `Render` for [`WorkspaceView`].
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, TitleBar,
    alert::Alert,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
    rems,
};

use super::WorkspaceView;

impl WorkspaceView {
    fn account_controls(&self, cx: &Context<Self>) -> AnyElement {
        let Some(session) = &self.auth.session else {
            return div().into_any_element();
        };
        let user = &session.user;
        h_flex()
            .gap_2()
            .items_center()
            .child(
                Avatar::new()
                    .size(rems(1.5))
                    .flex_shrink_0()
                    .name(user.name.clone())
                    .placeholder(IconName::UserRound)
                    .when_some(user.avatar_url.as_deref(), |avatar, url| {
                        avatar.src(SharedString::from(url.to_owned()))
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(user.name.clone()),
            )
            .child(
                Button::new("sign-out")
                    .ghost()
                    .icon(IconName::LogOut)
                    .tooltip("Sign out")
                    .accessibility_label("Sign out")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.sign_out(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn top_bar(&self, cx: &Context<Self>) -> impl IntoElement {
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
                )
                .child(self.account_controls(cx)),
        )
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        if self.auth.restoring {
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(Spinner::new())
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Connecting to Pixiv…"),
                )
                .into_any_element();
        }

        if let Some(login) = &self.auth.login {
            return v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .when_some(self.auth.status.as_ref(), |col, status| {
                    col.child(
                        div()
                            .p_3()
                            .child(Alert::error("auth-error", status.clone())),
                    )
                })
                .child(div().flex_1().min_h_0().w_full().child(login.view()))
                .into_any_element();
        }

        if let Some(session) = &self.auth.session {
            let summary = if self.sync.syncing {
                format!(
                    "Syncing bookmarks… ({} fetched, {} new, {} matching current filters)",
                    self.sync.fetched_count, self.sync.new_count, self.browse.total_count
                )
            } else {
                format!(
                    "{} bookmarks matching default filters",
                    self.browse.total_count
                )
            };
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .when_some(
                    self.auth
                        .status
                        .as_ref()
                        .or(self.sync.status.as_ref())
                        .or(self.browse.status.as_ref()),
                    |col, status| {
                        col.child(
                            div()
                                .p_3()
                                .child(Alert::error("auth-status", status.clone())),
                        )
                    },
                )
                .child(
                    Empty::new().header(
                        EmptyHeader::new()
                            .title(
                                EmptyTitle::new()
                                    .child(format!("Signed in as {}", session.user.name)),
                            )
                            .description(EmptyDescription::new().child(summary)),
                    ),
                )
                .into_any_element();
        }

        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .when_some(self.auth.status.as_ref(), |col, status| {
                col.child(Alert::error("auth-retry-error", status.clone()))
            })
            .child(
                Button::new("retry-login")
                    .primary()
                    .label("Sign in with Pixiv")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_login(window, cx);
                    })),
            )
            .into_any_element()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.top_bar(cx))
            .child(self.body(cx))
    }
}
