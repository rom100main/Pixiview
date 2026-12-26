//! Artist search box, active include/exclude chips, and virtualized artist list
//! with circular artist profile images, dynamic bookmark counts, and include/exclude toggles.
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, rems};

use super::BookmarksView;
use super::facet_panel::{
    FacetChip, FacetPanelSpec, FacetRowSpec, render_active_filter_chips, render_facet_panel,
    render_facet_row,
};
use crate::db::{IndexedArtistEntry, IndexedArtistMeta};
use crate::ui::components::avatar::render_user_avatar;

impl BookmarksView {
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

    fn render_artist_row(
        index: usize,
        meta: &IndexedArtistMeta,
        entry: IndexedArtistEntry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let user_id = meta.user_id;
        let display_name = meta.display_name();
        let leading = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .child(render_user_avatar(
                &display_name,
                meta.profile_image_url.as_deref(),
                rems(1.35),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(display_name.clone()),
            )
            .into_any_element();

        render_facet_row(
            &FacetRowSpec {
                id_prefix: "artist",
                noun: "artist",
                index,
                display_name: &display_name,
                count: entry.count,
                state: entry.state,
            },
            leading,
            move |this, cx| this.toggle_include_artist(user_id, cx),
            move |this, cx| this.toggle_exclude_artist(user_id, cx),
            cx,
        )
    }

    pub(super) fn render_artist_panel(&self, cx: &Context<Self>) -> AnyElement {
        let chips = render_active_filter_chips(
            "active-artist-chips-bar",
            "artist",
            self.filter
                .include_artists
                .iter()
                .map(|&user_id| FacetChip {
                    id: SharedString::from(format!("active-artist-inc-{user_id}")),
                    key: user_id,
                    full_label: self.artist_chip_label(user_id, cx),
                }),
            self.filter
                .exclude_artists
                .iter()
                .map(|&user_id| FacetChip {
                    id: SharedString::from(format!("active-artist-exc-{user_id}")),
                    key: user_id,
                    full_label: self.artist_chip_label(user_id, cx),
                }),
            |this, &user_id, cx| this.toggle_include_artist(user_id, cx),
            |this, &user_id, cx| this.toggle_exclude_artist(user_id, cx),
            cx,
        );

        render_facet_panel(
            &FacetPanelSpec {
                list_id: "artist-list",
                mask_id: "artist-list-scroll-mask",
                count: self.visible_artists.len(),
                plural_noun: "artists",
                empty_text: "No artists match the current filter.",
                search_input: &self.artist_search_input,
                scroll: &self.artist_list_scroll,
            },
            chips,
            |this, range, cx| {
                let Some(index) = this.services.read(cx).index.clone() else {
                    return Vec::new();
                };
                range
                    .filter_map(|ix| {
                        let entry = *this.visible_artists.get(ix)?;
                        let meta = index.artist(entry.artist_idx)?;
                        Some(Self::render_artist_row(ix, meta, entry, cx))
                    })
                    .collect()
            },
            cx,
        )
    }
}
