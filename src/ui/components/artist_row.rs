//! Reusable `ArtistRow` component shared by Search -> Users and Artist Profile -> Similar artists.
//! Horizontal layout:
//! `[ profile image ] [ Name / @account / Follow ] [ Image 1 ] [ Image 2 ] [ Image 3 ]`
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, rems,
};

use super::avatar::render_user_avatar;
use super::follow_button::render_follow_button;
use super::illust_card::{IllustCardHost, pixiv_thumb_url};
use crate::pixiv::{BookmarkRestrict, PixivUser, UserPreview};
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;
use crate::ui::services::AppServices;

/// View-agnostic click handlers for [`render_artist_row`].
pub struct ArtistRowActions<V: 'static> {
    pub open_artist: fn(&mut V, i64, &mut Window, &mut Context<V>),
    pub open_illust: fn(&mut V, i64, &mut Window, &mut Context<V>),
    pub toggle_follow: fn(&mut V, PixivUser, bool, BookmarkRestrict, &mut Window, &mut Context<V>),
}

impl<V: 'static> Clone for ArtistRowActions<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V: 'static> Copy for ArtistRowActions<V> {}

/// Host interface for views that render [`render_artist_row`] lists alongside [`IllustCardHost`].
pub trait ArtistRowHost: IllustCardHost {
    fn services(&self) -> &Entity<AppServices>;
}

impl<V: ArtistRowHost> ArtistRowActions<V> {
    /// Builds standard artist-navigation, preview-open, and follow-toggle actions for an [`ArtistRowHost`].
    #[must_use]
    pub const fn for_host() -> Self {
        Self {
            open_artist: |_, artist_id, _, cx| {
                cx.emit(NavEvent::OpenPage {
                    page: Page::Artist(artist_id),
                    detail_context: None,
                });
            },
            open_illust: |this, illust_id, _, cx| {
                let context = this.card_context_list(illust_id, cx);
                cx.emit(NavEvent::OpenPage {
                    page: Page::IllustDetail(illust_id),
                    detail_context: context,
                });
            },
            toggle_follow: |this, user, follow, restrict, _, cx| {
                this.services().update(cx, |services, cx| {
                    services.toggle_follow_user(&user, follow, restrict, cx);
                });
            },
        }
    }
}

const PREVIEW_THUMB_COUNT: usize = 3;
const ARTIST_AVATAR_PX: f32 = 76.0;
const ARTIST_INFO_WIDTH_PX: f32 = 172.0;

/// Computes responsive square tile size for the 3 preview artworks inside an
/// [`render_artist_row`] card so the avatar, info block, and 3 square tiles fit cleanly.
#[must_use]
pub const fn artist_row_tile_px(available_width: f32) -> f32 {
    // Inner card width: available_width - card padding (32px) - avatar (76px) - info col (172px) - gaps (56px)
    let remaining = available_width - 32.0 - ARTIST_AVATAR_PX - ARTIST_INFO_WIDTH_PX - 56.0;
    let raw = remaining / 3.0;
    raw.clamp(96.0, 136.0)
}

fn render_profile_avatar<V: 'static>(
    preview: &UserPreview,
    id_prefix: &'static str,
    actions: ArtistRowActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let user_id = preview.user.id;
    div()
        .id(SharedString::from(format!("{id_prefix}-avatar-{user_id}")))
        .flex_shrink_0()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            (actions.open_artist)(this, user_id, window, cx);
        }))
        .child(render_user_avatar(
            &preview.user.name,
            preview.user.profile_image_urls.medium.as_deref(),
            rems(ARTIST_AVATAR_PX / 16.0),
        ))
        .into_any_element()
}

fn render_artist_info_column<V: 'static>(
    preview: &UserPreview,
    is_followed: bool,
    id_prefix: &'static str,
    actions: ArtistRowActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let user_id = preview.user.id;
    let artist_name = preview.user.name.clone();
    let follow_user = preview.user.clone();

    let follow_btn = render_follow_button(
        format!("{id_prefix}-follow-{user_id}"),
        is_followed,
        move |this, window, cx| {
            (actions.toggle_follow)(
                this,
                follow_user.clone(),
                !is_followed,
                BookmarkRestrict::Public,
                window,
                cx,
            );
        },
        cx,
    );

    v_flex()
        .flex_1()
        .min_w_0()
        .justify_center()
        .gap_1()
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-name-{user_id}")))
                .text_base()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .truncate()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    (actions.open_artist)(this, user_id, window, cx);
                }))
                .child(artist_name),
        )
        .when(!preview.user.account.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(format!("@{}", preview.user.account)),
            )
        })
        .child(h_flex().pt_1().child(follow_btn))
        .into_any_element()
}

/// Renders an artist card with circular profile avatar, vertical `[Name / @account / Follow]` column,
/// and 3 square rounded preview artworks.
pub fn render_artist_row<V: 'static>(
    preview: &UserPreview,
    is_followed: bool,
    focused: bool,
    tile_px: f32,
    id_prefix: &'static str,
    actions: ArtistRowActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let user_id = preview.user.id;
    let radius = cx.theme().radius;

    let mut thumbs = h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .gap_3();
    let mut rendered = 0_usize;
    for illust in preview.illusts.iter().take(PREVIEW_THUMB_COUNT) {
        rendered = rendered.saturating_add(1);
        let illust_id = illust.id;
        let thumb_url = pixiv_thumb_url(&illust.image_urls).to_owned();
        thumbs = thumbs.child(
            div()
                .id(SharedString::from(format!(
                    "{id_prefix}-art-{user_id}-{illust_id}"
                )))
                .relative()
                .size(px(tile_px))
                .flex_shrink_0()
                .rounded(radius)
                .overflow_hidden()
                .bg(cx.theme().muted)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    (actions.open_illust)(this, illust_id, window, cx);
                }))
                .child(
                    h_flex()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .text_color(cx.theme().muted_foreground.opacity(0.45))
                        .child(Icon::new(IconName::Image)),
                )
                .child(
                    img(SharedString::from(thumb_url))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Cover),
                ),
        );
    }

    let card_height_px = tile_px + 32.0;

    div()
        .w_full()
        .px_4()
        .pb_3()
        .child(
            h_flex()
                .w_full()
                .h(px(card_height_px))
                .p_4()
                .gap_4()
                .items_center()
                .justify_between()
                .rounded(radius)
                .border_1()
                .border_color(if focused {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if focused {
                    cx.theme().primary.opacity(0.12)
                } else {
                    cx.theme().secondary.opacity(0.25)
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_4()
                        .child(render_profile_avatar(preview, id_prefix, actions, cx))
                        .child(render_artist_info_column(
                            preview,
                            is_followed,
                            id_prefix,
                            actions,
                            cx,
                        )),
                )
                .when(rendered > 0, |card| card.child(thumbs)),
        )
        .into_any_element()
}
