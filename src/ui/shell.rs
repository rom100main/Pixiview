//! Root WaveCloud-style 3-pane desktop shell:
//! top `TitleBar` (macOS inset, back/forward, centered search, account),
//! left navigation & favorite-ranked followed artists sidebar,
//! central active page router, and right favorites-editor sidebar.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, TitleBar,
    alert::Alert,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    progress::ProgressCircle,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px, rems,
    uniform_list,
};

use super::autocomplete::AUTOCOMPLETE_MAX_VISIBLE;
use super::components::avatar::render_user_avatar;
use super::components::focus_row_frame;
use super::components::tag_chip::clean_tag_translation;
use super::keyboard::KeyboardRegion;
use super::navigation::Page;
use super::{LEFT_SIDEBAR_PX, WorkspaceView};
use crate::db::FollowedArtistRow;
use crate::update::{UpdatePresentation, Updater};

fn download_progress_percent(received: u64, total: u64) -> f32 {
    let basis_points = u128::from(received.min(total))
        .saturating_mul(10_000)
        .checked_div(u128::from(total))
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(10_000);
    f32::from(basis_points) / 100.0
}

/// Renders update progress and actions in the title bar, observing [`Updater`].
pub(super) struct UpdateControl {
    updater: Entity<Updater>,
    _subscription: Subscription,
}

impl UpdateControl {
    pub(super) fn new(updater: Entity<Updater>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&updater, |_, _, cx| cx.notify());
        Self {
            updater,
            _subscription: subscription,
        }
    }
}

impl Render for UpdateControl {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const COMPACT_WIDTH_REM: f32 = 68.;

        let viewport_width: f32 = window.viewport_size().width.into();
        let rem_size: f32 = window.rem_size().into();
        let compact = viewport_width < rem_size * COMPACT_WIDTH_REM;
        let button = Button::new("update-control")
            .ghost()
            .small()
            .icon(Icon::new(IconName::Download));
        let (button, label) = match self.updater.read(cx).presentation() {
            UpdatePresentation::Hidden => return div().into_any_element(),
            UpdatePresentation::Downloading { received, total } => {
                let total = total.filter(|total| *total > 0);
                let progress = total.map_or(0., |total| download_progress_percent(received, total));
                (
                    button.disabled(true).tooltip("Downloading update").icon(
                        ProgressCircle::new("update-progress")
                            .size_5()
                            .value(progress)
                            .loading(total.is_none())
                            .accessibility_label("Downloading update")
                            .child(Icon::new(IconName::Download).size_3()),
                    ),
                    "Downloading update",
                )
            }
            UpdatePresentation::Ready { version } => (
                button.tooltip(format!("Restart to update to {version}")),
                "Restart to update",
            ),
            UpdatePresentation::External { version } => (
                button.tooltip(format!("Download Pixiview {version}")),
                "Download update",
            ),
            UpdatePresentation::Applying => (
                button.tooltip("Installing update").disabled(true),
                "Installing\u{2026}",
            ),
        };
        let button = button
            .accessibility_label(label)
            .when(!compact, |button| button.label(label));
        div()
            .id("title-bar-update")
            .flex_shrink_0()
            .mr_2()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(button.on_click(cx.listener(|this, _, _, cx| {
                this.updater.update(cx, Updater::activate);
            })))
            .into_any_element()
    }
}

impl WorkspaceView {
    fn account_controls(&self, cx: &Context<Self>) -> AnyElement {
        let mut account = h_flex()
            .id("account-controls")
            .occlude()
            .w(px(LEFT_SIDEBAR_PX))
            .flex_shrink_0()
            .justify_end()
            .items_center()
            .gap_2();

        if let Some(session) = self.services.read(cx).session() {
            let user = &session.user;
            account = account
                .child(render_user_avatar(
                    &user.name,
                    user.avatar_url.as_deref(),
                    rems(1.65),
                ))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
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
                );
        } else {
            account = account.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Not signed in"),
            );
        }
        account.into_any_element()
    }

    fn top_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        // Reserve native macOS traffic lights inset in non-fullscreen client-decorated windows.
        let traffic_light_inset = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(80.)
        } else {
            px(0.)
        };

        TitleBar::new()
            .h_12()
            .pl_0()
            .bg(cx.theme().background)
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .gap_4()
                    .items_center()
                    .child(
                        div()
                            .w(px(LEFT_SIDEBAR_PX))
                            .pl(traffic_light_inset)
                            .flex_shrink_0()
                            .child(
                                h_flex()
                                    .id("history-controls")
                                    .occlude()
                                    .gap_1()
                                    .child(
                                        Button::new("go-back")
                                            .ghost()
                                            .icon(IconName::ChevronLeft)
                                            .tooltip("Back")
                                            .accessibility_label("Back")
                                            .disabled(!self.nav.history.can_go_back())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.history_step(true, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("go-forward")
                                            .ghost()
                                            .icon(IconName::ChevronRight)
                                            .tooltip("Forward")
                                            .accessibility_label("Forward")
                                            .disabled(!self.nav.history.can_go_forward())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.history_step(false, window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().flex().justify_center().child(
                            div()
                                .id("global-search")
                                .occlude()
                                .w_96()
                                .max_w_full()
                                .capture_key_down(cx.listener(Self::on_global_search_key_down))
                                .child(Input::new(&self.global_search_input).cleanable(true)),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .children(self.update_control.clone())
                            .child(self.account_controls(cx)),
                    ),
            )
    }

    fn render_followed_artist_row(
        &self,
        row_index: usize,
        artist: &FollowedArtistRow,
        cx: &Context<Self>,
    ) -> AnyElement {
        let artist_id = artist.user_id;
        let active = self.nav.page == Page::Artist(artist_id);
        let sidebar_ix = Page::SIDEBAR_NAV.len().saturating_add(row_index);
        let focused = self
            .keyboard
            .is_focused(KeyboardRegion::Sidebar, sidebar_ix);
        div()
            .pb_1()
            .child(
                focus_row_frame(focused, cx).child(
                    Button::new(SharedString::from(format!("follow-artist-{artist_id}")))
                        .ghost()
                        .w_full()
                        .justify_start()
                        .selected(active)
                        .accessibility_label(artist.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to(Page::Artist(artist_id), cx);
                        }))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(render_user_avatar(
                                    &artist.name,
                                    artist.profile_image_url.as_deref(),
                                    rems(1.3),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_sm()
                                        .child(artist.name.clone()),
                                )
                                .when(artist.bookmark_count > 0, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(artist.bookmark_count.to_string()),
                                    )
                                }),
                        ),
                ),
            )
            .into_any_element()
    }

    fn left_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let mut side = v_flex()
            .w(px(LEFT_SIDEBAR_PX))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .id("left-sidebar")
            .gap_1()
            .p_3()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border);

        for (nav_ix, (label, icon, page)) in Page::SIDEBAR_NAV.iter().enumerate() {
            let target = page.clone();
            let active = self.nav.page == *page;
            let focused = self.keyboard.is_focused(KeyboardRegion::Sidebar, nav_ix);
            side = side.child(
                focus_row_frame(focused, cx).child(
                    Button::new(SharedString::from(format!("nav-{label}")))
                        .ghost()
                        .w_full()
                        .justify_start()
                        .selected(active)
                        .accessibility_label(*label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to(target.clone(), cx);
                        }))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_2p5()
                                .child(Icon::new(*icon).small())
                                .child(*label),
                        ),
                ),
            );
        }

        side = side.child(
            div()
                .pt_5()
                .pb_1()
                .px_2()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("FOLLOWING"),
        );

        let (following_count, syncing) = {
            let services = self.services.read(cx);
            (services.followed_artists.len(), services.sync.syncing)
        };
        if following_count == 0 {
            side = side.child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if syncing {
                        "Loading followed artists…"
                    } else {
                        "No followed artists synced yet"
                    }),
            );
        } else {
            side = side.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "sidebar-following",
                            following_count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                let followed = this.services.read(cx).followed_artists.clone();
                                range
                                    .filter_map(|ix| {
                                        let artist = followed.get(ix)?;
                                        Some(this.render_followed_artist_row(ix, artist, cx))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.following_scroll)
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&self.following_scroll)),
            );
        }

        side.into_any_element()
    }

    fn active_page_content(&self) -> AnyElement {
        match &self.nav.page {
            Page::Bookmarks => self.bookmarks.clone().into_any_element(),
            Page::Home | Page::Rankings | Page::Feed => self.feeds.clone().into_any_element(),
            Page::Search => self.search.clone().into_any_element(),
            Page::IllustDetail(_) => self.detail.clone().into_any_element(),
            Page::Artist(_) => self.artist.clone().into_any_element(),
        }
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        let local_bookmark_count = self.bookmarks.read(cx).total_count();
        let auth = &self.services.read(cx).auth;
        if auth.restoring && local_bookmark_count == 0 {
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(Spinner::new().color(cx.theme().primary))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Connecting to Pixiv…"),
                )
                .into_any_element();
        }

        if let Some(login) = &auth.login {
            let login_view = login.view();
            let status = auth.status.clone();
            return v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .when_some(status, |col, status| {
                    col.child(div().p_3().child(Alert::error("auth-error", status)))
                })
                .child(div().flex_1().min_h_0().w_full().child(login_view))
                .into_any_element();
        }

        if auth.session.is_some() || local_bookmark_count > 0 {
            return h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(self.left_sidebar(cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .child(self.active_page_content()),
                )
                .child(self.editor.clone())
                .into_any_element();
        }

        let status = auth.status.clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .when_some(status, |col, status| {
                col.child(Alert::error("auth-retry-error", status))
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
    fn render_autocomplete_row(
        ix: usize,
        name: String,
        translated: Option<String>,
        is_selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let display_name = name.clone();
        focus_row_frame(is_selected, cx)
            .child(
                Button::new(SharedString::from(format!("ac-tag-{ix}")))
                    .ghost()
                    .w_full()
                    .justify_start()
                    .selected(is_selected)
                    .accessibility_label(format!("#{display_name}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_search_tag(&name, window, cx);
                        window.focus(&this.keyboard_focus, cx);
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .overflow_hidden()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(format!("#{display_name}")),
                            )
                            .when_some(translated, |row, en| {
                                row.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(en),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_autocomplete_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.autocomplete.open || self.autocomplete.items.is_empty() {
            return None;
        }

        let mut list_box = v_flex()
            .id("autocomplete-popover")
            .occlude()
            .w_96()
            .max_w_full()
            .p_1p5()
            .gap_0p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow_md()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_0p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Tag suggestions"),
                    )
                    .child(
                        Button::new("ac-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .accessibility_label("Close suggestions")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_autocomplete(cx);
                            })),
                    ),
            );

        for (ix, tag) in self
            .autocomplete
            .items
            .iter()
            .take(AUTOCOMPLETE_MAX_VISIBLE)
            .enumerate()
        {
            let name = tag.name.clone();
            let is_selected = self.autocomplete.index == Some(ix);
            let translated =
                clean_tag_translation(&name, tag.translated_name.as_deref()).map(ToOwned::to_owned);
            list_box = list_box.child(Self::render_autocomplete_row(
                ix,
                name,
                translated,
                is_selected,
                cx,
            ));
        }

        Some(
            div()
                .absolute()
                .top(px(50.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(list_box)
                .into_any_element(),
        )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lightbox_open = self.detail.read(cx).is_lightbox_open();
        let root = v_flex()
            .id("pixiview-workspace")
            .key_context(self.workspace_key_context(cx))
            .track_focus(&self.keyboard_focus)
            .on_key_down(cx.listener(Self::on_workspace_key_down))
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.top_bar(window, cx))
            .child(self.body(cx))
            .when_some(self.render_autocomplete_overlay(cx), |root, overlay| {
                root.child(overlay)
            })
            .when(lightbox_open, |root| {
                root.child(self.lightbox_overlay.clone())
            });
        Self::bind_keyboard_actions(root, cx)
    }
}
