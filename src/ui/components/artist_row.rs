//! Reusable `ArtistRow` component shared by Search -> Users and Artist Profile -> Similar artists.
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px, rems,
};

use crate::pixiv::{BookmarkRestrict, UserPreview};
use crate::ui::WorkspaceView;
use crate::ui::navigation::Page;

const PREVIEW_THUMB_COUNT: usize = 5;

fn render_artist_header(
    preview: &UserPreview,
    is_followed: bool,
    id_prefix: &'static str,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let user_id = preview.user.id;
    let artist_name = preview.user.name.clone();
    let artist_account = preview.user.account.clone();
    let avatar_url = preview.user.profile_image_urls.medium.clone();

    let follow_name = artist_name.clone();
    let follow_account = artist_account;
    let follow_avatar = avatar_url.clone();

    let follow_btn = Button::new(SharedString::from(format!("{id_prefix}-follow-{user_id}")))
        .small()
        .icon(if is_followed {
            IconName::UserCheck
        } else {
            IconName::UserPlus
        })
        .label(if is_followed { "Following" } else { "Follow" })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_follow_artist(
                user_id,
                follow_name.clone(),
                follow_account.clone(),
                follow_avatar.clone(),
                !is_followed,
                BookmarkRestrict::Public,
                cx,
            );
        }));
    let follow_btn = if is_followed {
        follow_btn.outline()
    } else {
        follow_btn.primary()
    };

    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            h_flex()
                .id(SharedString::from(format!("{id_prefix}-artist-{user_id}")))
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2p5()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate_to(Page::Artist(user_id), cx);
                }))
                .child(
                    Avatar::new()
                        .size(rems(2.2))
                        .flex_shrink_0()
                        .name(artist_name.clone())
                        .placeholder(IconName::UserRound)
                        .when_some(avatar_url, |avatar, url| {
                            avatar.src(SharedString::from(url))
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(artist_name),
                        )
                        .when(!preview.user.account.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(format!("@{}", preview.user.account)),
                            )
                        }),
                ),
        )
        .child(follow_btn)
        .into_any_element()
}

/// Renders an artist header (clickable avatar + name + Follow/Following toggle) above
/// a horizontal row of their latest artwork thumbnails.
pub fn render_artist_row(
    preview: &UserPreview,
    is_followed: bool,
    id_prefix: &'static str,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let user_id = preview.user.id;
    let header = render_artist_header(preview, is_followed, id_prefix, cx);

    let mut thumbs = h_flex().w_full().gap_2();
    let mut rendered = 0_usize;
    for illust in preview.illusts.iter().take(PREVIEW_THUMB_COUNT) {
        rendered = rendered.saturating_add(1);
        let illust_id = illust.id;
        let thumb_url = if illust.image_urls.square_medium.is_empty() {
            illust.image_urls.medium.clone()
        } else {
            illust.image_urls.square_medium.clone()
        };
        thumbs = thumbs.child(
            div()
                .id(SharedString::from(format!(
                    "{id_prefix}-art-{user_id}-{illust_id}"
                )))
                .flex_1()
                .min_w_0()
                .h(px(120.))
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .bg(cx.theme().muted)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate_to(Page::IllustDetail(illust_id), cx);
                }))
                .child(
                    img(SharedString::from(thumb_url))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
        );
    }

    for _ in 0..PREVIEW_THUMB_COUNT.saturating_sub(rendered) {
        thumbs = thumbs.child(div().flex_1().min_w_0());
    }

    div()
        .w_full()
        .px_4()
        .pb_3()
        .child(
            v_flex()
                .w_full()
                .p_3()
                .gap_3()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary.opacity(0.25))
                .child(header)
                .when(rendered > 0, |card| card.child(thumbs)),
        )
        .into_any_element()
}
