//! Rendering for the right-sidebar favorites & tag editor panel.
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, StyledExt};
use gpui_kit::component::{
    ActiveTheme, Sizable,
    alert::Alert,
    avatar::Avatar,
    button::{Button, ButtonVariants},
    empty::{Empty, EmptyDescription, EmptyHeader},
    h_flex,
    input::Input,
    scroll::Scrollbar,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px, rems, transparent_black,
    uniform_list,
};

use super::{EditorTagRow, MAX_BOOKMARK_TAGS};
use crate::pixiv::PixivIllust;
use crate::ui::keyboard::KeyboardRegion;
use crate::ui::navigation::Page;
use crate::ui::{RIGHT_SIDEBAR_PX, WorkspaceView};

const EDITOR_ROW_HEIGHT_PX: f32 = 30.0;

impl WorkspaceView {
    fn render_editor_tag_item(
        name: &str,
        translated_name: Option<&str>,
        count: Option<u64>,
        selected: bool,
        at_tag_limit: bool,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tag_name = name.to_owned();
        let add_disabled = !selected && at_tag_limit;
        let btn = Button::new(SharedString::from(format!("editor-tag-btn-{name}")))
            .ghost()
            .xsmall()
            .disabled(add_disabled)
            .icon(if selected {
                IconName::Minus
            } else {
                IconName::Plus
            })
            .tooltip(if selected {
                "Remove tag from favorite"
            } else if add_disabled {
                "Maximum 10 tags reached"
            } else {
                "Add tag to favorite"
            })
            .accessibility_label(format!(
                "{} tag {name}",
                if selected { "Remove" } else { "Add" }
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_editor_tag(&tag_name, cx);
            }));

        div()
            .w_full()
            .h(px(EDITOR_ROW_HEIGHT_PX))
            .pr_3()
            .py_0p5()
            .child(
                h_flex()
                    .size_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_1p5()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(if focused {
                        cx.theme().primary
                    } else {
                        transparent_black()
                    })
                    .when(focused, |row| row.bg(cx.theme().primary.opacity(0.16)))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .overflow_hidden()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(cx.theme().foreground)
                                    .truncate()
                                    .child(name.to_owned()),
                            )
                            .when_some(translated_name, |r, en| {
                                r.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(en.to_owned()),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .when_some(count, |r, c| {
                                r.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(c.to_string()),
                                )
                            })
                            .child(btn),
                    ),
            )
            .into_any_element()
    }

    fn render_editor_row(
        row: &EditorTagRow,
        at_tag_limit: bool,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        match row {
            EditorTagRow::Spacer => div()
                .w_full()
                .h(px(EDITOR_ROW_HEIGHT_PX))
                .into_any_element(),
            EditorTagRow::SectionHeader { title, right_label } => h_flex()
                .w_full()
                .h(px(EDITOR_ROW_HEIGHT_PX))
                .items_center()
                .justify_between()
                .pl_1()
                .pr_4()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(*title)
                .when_some(right_label.as_ref(), |row, label| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(if at_tag_limit {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(label.clone()),
                    )
                })
                .into_any_element(),
            EditorTagRow::Tag {
                name,
                translated_name,
                count,
                selected,
            } => Self::render_editor_tag_item(
                name,
                translated_name.as_deref(),
                *count,
                *selected,
                at_tag_limit,
                focused,
                cx,
            ),
        }
    }

    fn render_editor_artist_chip(illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let artist_id = illust.user.id;
        h_flex()
            .id("editor-artist")
            .items_center()
            .gap_1p5()
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.navigate_to(Page::Artist(artist_id), cx);
            }))
            .child(
                Avatar::new()
                    .size(rems(1.1))
                    .flex_shrink_0()
                    .name(illust.user.name.clone())
                    .placeholder(IconName::UserRound)
                    .when_some(
                        illust.user.profile_image_urls.medium.as_deref(),
                        |avatar, url| avatar.src(SharedString::from(url.to_owned())),
                    ),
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
                    .child(illust.user.name.clone()),
            )
            .into_any_element()
    }

    fn render_editor_illust_header(&self, illust: &PixivIllust, cx: &Context<Self>) -> AnyElement {
        let illust_id = illust.id;
        let thumb = if illust.image_urls.square_medium.is_empty() {
            illust.image_urls.medium.clone()
        } else {
            illust.image_urls.square_medium.clone()
        };
        let is_private = self.editor.restrict.is_private();

        let vis_btn = Button::new("editor-toggle-visibility")
            .xsmall()
            .outline()
            .icon(if is_private {
                IconName::Lock
            } else {
                IconName::LockOpen
            })
            .label(if is_private { "Private" } else { "Public" })
            .tooltip(if is_private {
                "Private favorite (click to make Public)"
            } else {
                "Public favorite (click to make Private)"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_editor_visibility(cx);
            }));

        let remove_btn = Button::new("editor-remove-favorite")
            .xsmall()
            .ghost()
            .label("Remove")
            .on_click(cx.listener(|this, _, _, cx| {
                this.remove_editor_bookmark(cx);
            }));

        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("editor-thumb")
                            .size_12()
                            .flex_shrink_0()
                            .rounded(cx.theme().radius)
                            .overflow_hidden()
                            .bg(cx.theme().muted)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_illust_from_active_list(illust_id, cx);
                            }))
                            .child(
                                img(SharedString::from(thumb))
                                    .size_full()
                                    .rounded(cx.theme().radius)
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .id("editor-title")
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_illust_from_active_list(illust_id, cx);
                                    }))
                                    .child(illust.title.clone()),
                            )
                            .child(Self::render_editor_artist_chip(illust, cx)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(vis_btn)
                    .when(self.editor.is_bookmarked, |r| r.child(remove_btn)),
            )
            .into_any_element()
    }

    fn render_editor_tag_filter_bar(&self, cx: &Context<Self>) -> AnyElement {
        let trimmed = self.editor.tag_query.trim();
        let at_limit = self.editor.selected_tags.len() >= MAX_BOOKMARK_TAGS;
        let already_selected = !trimmed.is_empty()
            && self
                .editor
                .selected_tags
                .iter()
                .any(|existing| existing == trimmed);
        let add_disabled = trimmed.is_empty() || at_limit || already_selected;

        h_flex()
            .w_full()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .capture_key_down(cx.listener(Self::on_editor_filter_key_down))
                    .child(Input::new(&self.editor_tag_input).small().cleanable(true)),
            )
            .child(
                Button::new("editor-add-custom-tag")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .icon(IconName::Plus)
                    .disabled(add_disabled)
                    .tooltip(if at_limit {
                        "Maximum 10 tags reached"
                    } else if already_selected {
                        "Tag already added"
                    } else {
                        "Add tag (Enter)"
                    })
                    .accessibility_label("Add tag")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_editor_tag_input(window, cx);
                    })),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn render_right_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let mut panel = v_flex()
            .w(px(RIGHT_SIDEBAR_PX))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .p_3()
            .gap_3();

        panel = panel.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child("Favorites editor"),
                )
                .when(self.editor.loading || self.editor.saving, |row| {
                    row.child(Spinner::new().small().color(cx.theme().primary))
                }),
        );

        if let Some(error) = &self.editor.error {
            panel = panel.child(Alert::error("editor-error", error.clone()));
        }

        if self.editor.loading && self.editor.illust.is_none() {
            return panel
                .child(
                    v_flex()
                        .flex_1()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(Spinner::new().color(cx.theme().primary))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Loading favorite…"),
                        ),
                )
                .into_any_element();
        }

        let Some(illust) = &self.editor.illust else {
            return panel
                .child(
                    Empty::new().p_2().header(
                        EmptyHeader::new().description(EmptyDescription::new().child(
                            "Click the heart on any artwork or Edit on a bookmark to organize its tags here.",
                        )),
                    ),
                )
                .into_any_element();
        };

        let row_count = self.editor.rows.len();
        panel
            .child(self.render_editor_illust_header(illust, cx))
            .child(self.render_editor_tag_filter_bar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "editor-tag-list",
                            row_count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                let at_limit = this.editor.selected_tags.len() >= MAX_BOOKMARK_TAGS;
                                range
                                    .filter_map(|ix| {
                                        let row = this.editor.rows.get(ix)?;
                                        let focused =
                                            this.keyboard.is_focused(KeyboardRegion::Favorites, ix);
                                        Some(Self::render_editor_row(row, at_limit, focused, cx))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.editor.scroll)
                        .size_full(),
                    )
                    .child(Scrollbar::vertical(&self.editor.scroll)),
            )
            .into_any_element()
    }
}
