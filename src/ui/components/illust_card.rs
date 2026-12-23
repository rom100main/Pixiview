//! Reusable square illustration card used across all 6-wide grids in Pixiview.
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, rems,
};

use crate::db::IllustCard;
use crate::pixiv::PixivIllust;

/// View-agnostic click handlers for [`render_illust_card`].
pub struct CardActions<V: 'static> {
    pub open_illust: fn(&mut V, i64, &mut Window, &mut Context<V>),
    pub open_artist: fn(&mut V, i64, &mut Window, &mut Context<V>),
    pub favorite: fn(&mut V, i64, &mut Window, &mut Context<V>),
    pub edit: fn(&mut V, i64, &mut Window, &mut Context<V>),
}

impl<V: 'static> Clone for CardActions<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V: 'static> Copy for CardActions<V> {}

/// Normalized display fields for rendering an illustration card from either
/// local [`IllustCard`] records or remote [`PixivIllust`] payloads.
#[derive(Clone, Debug)]
pub struct CardData {
    pub id: i64,
    pub title: String,
    pub square_medium_url: String,
    pub page_count: i64,
    pub x_restrict: i64,
    pub is_ai: bool,
    pub is_bookmarked: bool,
    pub artist_id: Option<i64>,
    pub artist_name: Option<String>,
    pub artist_avatar_url: Option<String>,
}

impl CardData {
    #[must_use]
    pub fn from_local(card: &IllustCard) -> Self {
        Self {
            id: card.id,
            title: card.title.clone(),
            square_medium_url: card.square_medium_url.clone(),
            page_count: card.page_count,
            x_restrict: card.x_restrict,
            is_ai: card.illust_ai_type == 2,
            is_bookmarked: true,
            artist_id: Some(card.user_id),
            artist_name: (!card.artist_name.is_empty()).then(|| card.artist_name.clone()),
            artist_avatar_url: card.artist_avatar_url.clone(),
        }
    }

    #[must_use]
    pub fn from_remote(illust: &PixivIllust) -> Self {
        let thumb = if illust.image_urls.square_medium.is_empty() {
            illust.image_urls.medium.clone()
        } else {
            illust.image_urls.square_medium.clone()
        };
        Self {
            id: illust.id,
            title: illust.title.clone(),
            square_medium_url: thumb,
            page_count: illust.page_count,
            x_restrict: illust.x_restrict,
            is_ai: illust.illust_ai_type == 2,
            is_bookmarked: illust.is_bookmarked,
            artist_id: Some(illust.user.id),
            artist_name: Some(illust.user.name.clone()),
            artist_avatar_url: illust.user.profile_image_urls.medium.clone(),
        }
    }
}

/// Visual options configuring optional title, artist footer, overlay action mode, and rank badge.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug)]
pub struct CardOptions {
    pub show_title: bool,
    pub show_artist: bool,
    pub edit_mode: bool,
    pub focused: bool,
    pub rank_badge: Option<usize>,
    pub id_prefix: &'static str,
}

impl CardOptions {
    pub const BOOKMARKS: Self = Self {
        show_title: true,
        show_artist: true,
        edit_mode: true,
        focused: false,
        rank_badge: None,
        id_prefix: "bm",
    };

    pub const BROWSE: Self = Self {
        show_title: true,
        show_artist: true,
        edit_mode: false,
        focused: false,
        rank_badge: None,
        id_prefix: "browse",
    };

    pub const ARTIST_WORK: Self = Self {
        show_title: true,
        show_artist: false,
        edit_mode: false,
        focused: false,
        rank_badge: None,
        id_prefix: "artist",
    };

    pub const RELATED: Self = Self {
        show_title: false,
        show_artist: false,
        edit_mode: false,
        focused: false,
        rank_badge: None,
        id_prefix: "related",
    };
}

fn render_overlay_action<V: 'static>(
    data: &CardData,
    options: CardOptions,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> Button {
    let illust_id = data.id;
    if options.edit_mode {
        return Button::new(SharedString::from(format!(
            "{}-edit-{illust_id}",
            options.id_prefix
        )))
        .ghost()
        .xsmall()
        .rounded_full()
        .bg(cx.theme().background.opacity(0.75))
        .icon(IconName::Pencil)
        .tooltip("Edit bookmark tags")
        .accessibility_label("Edit bookmark tags")
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            (actions.edit)(this, illust_id, window, cx);
        }));
    }

    let bookmarked = data.is_bookmarked;
    let btn = Button::new(SharedString::from(format!(
        "{}-like-{illust_id}",
        options.id_prefix
    )))
    .xsmall()
    .rounded_full()
    .icon(IconName::Heart)
    .tooltip(if bookmarked {
        "Edit favorite"
    } else {
        "Add to favorites"
    })
    .accessibility_label(if bookmarked {
        "Edit favorite"
    } else {
        "Add to favorites"
    })
    .on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        (actions.favorite)(this, illust_id, window, cx);
    }));
    if bookmarked {
        btn.primary()
    } else {
        btn.ghost().bg(cx.theme().background.opacity(0.75))
    }
}

fn render_image_badges<V: 'static>(data: &CardData, cx: &Context<V>) -> AnyElement {
    h_flex()
        .absolute()
        .top_1p5()
        .right_1p5()
        .gap_1()
        .when(data.is_ai, |badges| {
            badges.child(
                div()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().warning.opacity(0.9))
                    .text_xs()
                    .text_color(cx.theme().warning_foreground)
                    .child("AI"),
            )
        })
        .when(data.x_restrict > 0, |badges| {
            badges.child(
                div()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().danger.opacity(0.9))
                    .text_xs()
                    .text_color(cx.theme().danger_foreground)
                    .child(if data.x_restrict >= 2 {
                        "R-18G"
                    } else {
                        "R-18"
                    }),
            )
        })
        .when(data.page_count > 1, |badges| {
            badges.child(
                h_flex()
                    .px_1p5()
                    .py_0p5()
                    .gap_0p5()
                    .items_center()
                    .rounded_sm()
                    .bg(cx.theme().background.opacity(0.8))
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(data.page_count.to_string()),
            )
        })
        .into_any_element()
}

fn render_image_box<V: 'static>(
    data: &CardData,
    tile_px: f32,
    options: CardOptions,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let illust_id = data.id;
    let radius = cx.theme().radius;
    let image_url = SharedString::from(data.square_medium_url.clone());
    let overlay_btn = render_overlay_action(data, options, actions, cx);

    div()
        .id(SharedString::from(format!(
            "{}-img-{illust_id}",
            options.id_prefix
        )))
        .relative()
        .w_full()
        .h(px(tile_px))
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
                .child(IconName::Image),
        )
        .child(
            img(image_url)
                .absolute()
                .inset_0()
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover),
        )
        .when_some(options.rank_badge, |box_el, rank| {
            box_el.child(
                div()
                    .absolute()
                    .top_1p5()
                    .left_1p5()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().background.opacity(0.8))
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(format!("#{rank}")),
            )
        })
        .when(
            data.page_count > 1 || data.x_restrict > 0 || data.is_ai,
            |box_el| box_el.child(render_image_badges(data, cx)),
        )
        .when(options.focused, |box_el| {
            box_el.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border_2()
                    .border_color(cx.theme().primary),
            )
        })
        .child(div().absolute().bottom_1p5().right_1p5().child(overlay_btn))
        .into_any_element()
}

fn render_artist_footer<V: 'static>(
    illust_id: i64,
    artist_id: i64,
    artist_name: &str,
    avatar_url: Option<&str>,
    id_prefix: &'static str,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let name_owned = artist_name.to_owned();
    h_flex()
        .id(SharedString::from(format!(
            "{id_prefix}-artist-{illust_id}-{artist_id}"
        )))
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            (actions.open_artist)(this, artist_id, window, cx);
        }))
        .child(
            Avatar::new()
                .size(rems(1.1))
                .flex_shrink_0()
                .name(name_owned.clone())
                .placeholder(IconName::UserRound)
                .when_some(avatar_url, |avatar, url| {
                    avatar.src(SharedString::from(url.to_owned()))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(name_owned),
        )
        .into_any_element()
}

/// Renders a single square illustration card:
/// - square rounded thumbnail
/// - overlay heart (or edit button in Bookmarks) inside the bottom-right of the image
/// - optional title and optional artist avatar + name below.
pub fn render_illust_card<V: 'static>(
    data: &CardData,
    tile_px: f32,
    options: CardOptions,
    actions: CardActions<V>,
    cx: &Context<V>,
) -> AnyElement {
    let illust_id = data.id;
    let mut card = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(render_image_box(data, tile_px, options, actions, cx));

    if options.show_title {
        card = card.child(
            div()
                .id(SharedString::from(format!(
                    "{}-title-{illust_id}",
                    options.id_prefix
                )))
                .w_full()
                .text_xs()
                .text_color(cx.theme().foreground)
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    (actions.open_illust)(this, illust_id, window, cx);
                }))
                .child(data.title.clone()),
        );
    }

    if options.show_artist
        && let (Some(artist_id), Some(artist_name)) = (data.artist_id, data.artist_name.as_deref())
    {
        card = card.child(render_artist_footer(
            illust_id,
            artist_id,
            artist_name,
            data.artist_avatar_url.as_deref(),
            options.id_prefix,
            actions,
            cx,
        ));
    }

    card.into_any_element()
}
