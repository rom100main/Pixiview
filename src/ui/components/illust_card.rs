//! Reusable square illustration card used across all 6-wide grids in Pixiview.
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, EventEmitter, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px,
};

use super::avatar::render_artist_chip;
use super::badges::{render_ai_badge, render_overlay_pill, render_x_restrict_badge};
use crate::db::IllustCard;
use crate::pixiv::{PixivIllust, PixivImageUrls};
use crate::ui::events::NavEvent;
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;

/// Returns the best thumbnail URL (`square_medium` falling back to `medium` when empty).
#[must_use]
pub const fn pixiv_thumb_url(urls: &PixivImageUrls) -> &str {
    if urls.square_medium.is_empty() {
        urls.medium.as_str()
    } else {
        urls.square_medium.as_str()
    }
}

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

/// Host interface implemented by GPUI page views that mount [`render_illust_card`] grids.
pub trait IllustCardHost: EventEmitter<NavEvent> + Sized + 'static {
    fn card_context_list(
        &self,
        illust_id: i64,
        cx: &Context<Self>,
    ) -> Option<Arc<[ContextIllustItem]>>;

    fn find_cached_illust(&self, _illust_id: i64) -> Option<PixivIllust> {
        None
    }

    fn set_bookmarked_flag(&mut self, _illust_id: i64, _bookmarked: bool) -> bool {
        false
    }
}

/// Handles a favorite heart click on any [`IllustCardHost`], flipping local bookmark state
/// optimistically when an unbookmarked cached artwork is found.
pub fn emit_card_favorite<V: IllustCardHost>(this: &mut V, illust_id: i64, cx: &mut Context<V>) {
    let cached = this.find_cached_illust(illust_id);
    let add_if_unbookmarked = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
    if add_if_unbookmarked {
        this.set_bookmarked_flag(illust_id, true);
        cx.notify();
    }
    cx.emit(NavEvent::OpenBookmarkEditor {
        illust_id,
        cached: cached.map(Box::new),
        add_if_unbookmarked,
    });
}

impl<V: IllustCardHost> CardActions<V> {
    /// Builds standard navigation, optimistic favorite, and edit actions for an [`IllustCardHost`].
    #[must_use]
    pub const fn for_host() -> Self {
        Self {
            open_illust: |this, illust_id, _, cx| {
                let context = this.card_context_list(illust_id, cx);
                cx.emit(NavEvent::OpenPage {
                    page: Page::IllustDetail(illust_id),
                    detail_context: context,
                });
            },
            open_artist: |_, artist_id, _, cx| {
                cx.emit(NavEvent::OpenPage {
                    page: Page::Artist(artist_id),
                    detail_context: None,
                });
            },
            favorite: |this, illust_id, _, cx| emit_card_favorite(this, illust_id, cx),
            edit: |this, illust_id, _, cx| {
                let cached = this.find_cached_illust(illust_id);
                cx.emit(NavEvent::OpenBookmarkEditor {
                    illust_id,
                    cached: cached.map(Box::new),
                    add_if_unbookmarked: false,
                });
            },
        }
    }
}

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
        Self {
            id: illust.id,
            title: illust.title.clone(),
            square_medium_url: pixiv_thumb_url(&illust.image_urls).to_owned(),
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
        .when(data.is_ai, |badges| badges.child(render_ai_badge(false, cx)))
        .when(data.x_restrict > 0, |badges| {
            badges.child(render_x_restrict_badge(data.x_restrict, false, cx))
        })
        .when(data.page_count > 1, |badges| {
            badges.child(render_overlay_pill(data.page_count.to_string(), false, cx))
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
                    .child(render_overlay_pill(format!("#{rank}"), false, cx)),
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
                .truncate()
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
        card = card.child(render_artist_chip(
            SharedString::from(format!("{}-artist-{illust_id}-{artist_id}", options.id_prefix)),
            artist_id,
            artist_name,
            data.artist_avatar_url.as_deref(),
            actions.open_artist,
            cx,
        ));
    }

    card.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::pixiv_thumb_url;
    use crate::pixiv::PixivImageUrls;

    #[test]
    fn pixiv_thumb_url_falls_back_to_medium_when_square_medium_is_empty() {
        let with_square = PixivImageUrls {
            square_medium: "https://i.pximg.net/sq.jpg".to_owned(),
            medium: "https://i.pximg.net/med.jpg".to_owned(),
            large: None,
        };
        assert_eq!(pixiv_thumb_url(&with_square), "https://i.pximg.net/sq.jpg");

        let only_medium = PixivImageUrls {
            square_medium: String::new(),
            medium: "https://i.pximg.net/med.jpg".to_owned(),
            large: None,
        };
        assert_eq!(pixiv_thumb_url(&only_medium), "https://i.pximg.net/med.jpg");
    }
}
