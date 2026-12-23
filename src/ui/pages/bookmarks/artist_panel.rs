//! Artist search box, active include/exclude chips, and virtualized artist list
//! with circular artist profile images, dynamic bookmark counts, and include/exclude toggles.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::ScrollableMask;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    scroll::Scrollbar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Axis, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, rems, uniform_list,
};

use super::{CHIP_ROW_HEIGHT_PX, truncate_chip_label};
use crate::db::{IndexedArtistEntry, IndexedArtistMeta, TagFilterState};
use crate::ui::WorkspaceView;

const MAX_ARTIST_CHIP_CHARS: usize = 24;

impl WorkspaceView {
    fn artist_chip_label(&self, user_id: i64, cx: &Context<Self>) -> String {
        self.services
            .read(cx)
            .index
            .as_ref()
            .and_then(|idx| idx.artist_by_user_id(user_id))
            .map_or_else(
                || format!("User {user_id}"),
                IndexedArtistMeta::display_name,
            )
    }

    fn render_active_artist_chips(&self, cx: &Context<Self>) -> AnyElement {
        let include = &self.browse.filter.include_artists;
        let exclude = &self.browse.filter.exclude_artists;

        let mut bar = h_flex()
            .id("active-artist-chips-bar")
            .w_full()
            .h(px(CHIP_ROW_HEIGHT_PX))
            .items_center()
            .gap_1p5()
            .overflow_x_scroll();
        for &user_id in include {
            let full_name = self.artist_chip_label(user_id, cx);
            let short = truncate_chip_label(&full_name, MAX_ARTIST_CHIP_CHARS);
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(SharedString::from(format!("active-artist-inc-{user_id}")))
                        .primary()
                        .xsmall()
                        .label(format!("+ {short}"))
                        .tooltip(format!("Remove included artist {full_name}"))
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_include_artist(user_id, cx);
                        })),
                ),
            );
        }
        for &user_id in exclude {
            let full_name = self.artist_chip_label(user_id, cx);
            let short = truncate_chip_label(&full_name, MAX_ARTIST_CHIP_CHARS);
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(SharedString::from(format!("active-artist-exc-{user_id}")))
                        .danger()
                        .xsmall()
                        .label(format!("- {short}"))
                        .tooltip(format!("Remove excluded artist {full_name}"))
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_exclude_artist(user_id, cx);
                        })),
                ),
            );
        }
        bar.into_any_element()
    }

    fn render_artist_row(
        index: usize,
        meta: &IndexedArtistMeta,
        entry: IndexedArtistEntry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let user_id = meta.user_id;
        let display_name = meta.display_name();
        let is_included = entry.state == TagFilterState::Included;
        let is_excluded = entry.state == TagFilterState::Excluded;

        let include_btn = if is_included {
            Button::new(SharedString::from(format!("artist-inc-{index}")))
                .primary()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Remove included artist")
                .accessibility_label(format!("Remove included artist {display_name}"))
        } else {
            Button::new(SharedString::from(format!("artist-inc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .tooltip("Include artist")
                .accessibility_label(format!("Include artist {display_name}"))
        }
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_include_artist(user_id, cx);
        }));

        let exclude_btn = if is_excluded {
            Button::new(SharedString::from(format!("artist-exc-{index}")))
                .danger()
                .xsmall()
                .icon(IconName::Minus)
                .tooltip("Remove excluded artist")
                .accessibility_label(format!("Remove excluded artist {display_name}"))
        } else {
            Button::new(SharedString::from(format!("artist-exc-{index}")))
                .ghost()
                .xsmall()
                .icon(IconName::Minus)
                .tooltip("Exclude artist")
                .accessibility_label(format!("Exclude artist {display_name}"))
        }
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_exclude_artist(user_id, cx);
        }));

        h_flex()
            .w_full()
            .h(px(32.))
            .items_center()
            .justify_between()
            .gap_3()
            .pl_3()
            .pr_4()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.45))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .overflow_hidden()
                    .child(
                        Avatar::new()
                            .size(rems(1.35))
                            .flex_shrink_0()
                            .name(display_name.clone())
                            .placeholder(IconName::UserRound)
                            .when_some(meta.profile_image_url.as_ref(), |avatar, url| {
                                avatar.src(SharedString::from(url.clone()))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(display_name),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .px_1()
                            .child(entry.count.to_string()),
                    )
                    .child(include_btn)
                    .child(exclude_btn),
            )
            .into_any_element()
    }

    pub(super) fn render_artist_panel(&self, cx: &Context<Self>) -> AnyElement {
        let artist_count = self.browse.visible_artists.len();

        let list_body = if artist_count == 0 {
            h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No artists match the current filter.")
                .into_any_element()
        } else {
            div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "artist-list",
                        artist_count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            let Some(index) = this.services.read(cx).index.clone() else {
                                return Vec::new();
                            };
                            range
                                .filter_map(|ix| {
                                    let entry = *this.browse.visible_artists.get(ix)?;
                                    let meta = index.artist(entry.artist_idx)?;
                                    Some(Self::render_artist_row(ix, meta, entry, cx))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.artist_list_scroll)
                    .size_full(),
                )
                .child(
                    ScrollableMask::new(Axis::Vertical, &self.artist_list_scroll)
                        .id("artist-list-scroll-mask"),
                )
                .child(Scrollbar::vertical(&self.artist_list_scroll))
                .into_any_element()
        };

        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(self.render_active_artist_chips(cx))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.artist_search_input).cleanable(true)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{artist_count} artists")),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(164.))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.25))
                    .overflow_hidden()
                    .child(list_body),
            )
            .into_any_element()
    }
}
