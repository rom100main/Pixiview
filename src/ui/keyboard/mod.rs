//! GPUI keyboard action bindings and workspace dispatch for Pixiview.
mod state;

use gpui_kit::{
    App, Context, Div, Focusable, InteractiveElement, KeyBinding, KeyDownEvent, ListOffset,
    ScrollStrategy, Stateful, Window, px,
};

use self::state::step_matching_index;
pub use self::state::{ContentLayout, KeyboardNavigation, KeyboardRegion, RegionLayout};
use crate::pixiv::{BookmarkRestrict, FollowRestrict, PixivIllust, RankingMode};
use crate::ui::WorkspaceView;
use crate::ui::components::remote_feed::FeedKind;
use crate::ui::favorites_panel::{BookmarkEditorView, EditorTagRow};
use crate::ui::navigation::Page;
use crate::ui::pages::artist_profile::ArtistTab;
use crate::ui::pages::illust_detail::DetailRightPaneMode;
use crate::ui::pages::search::SearchTab;
use crate::ui::projection::GRID_COLUMNS;

const DETAIL_SCROLL_STEP_PX: f32 = 180.0;
const PAGE_JUMP_ROWS: usize = 4;
const DETAIL_RELATED_COLUMNS: usize = 2;

#[allow(clippy::derive_partial_eq_without_eq)]
mod action_defs {
    gpui_kit::actions!(
        pixiview,
        [
            MoveSelectionUp,
            MoveSelectionDown,
            MoveSelectionLeft,
            MoveSelectionRight,
            MoveSelectionHome,
            MoveSelectionEnd,
            PageSelectionUp,
            PageSelectionDown,
            ScrollIllustUp,
            ScrollIllustDown,
            DismissSelection,
            OpenSelection,
            OpenArtist,
            AddAction,
            UnbookmarkSelection,
            ToggleFollowArtist,
            ToggleVisibility,
            LikeIllust,
            SaveIllust,
            PreviousTab,
            NextTab,
            FocusSearch,
            NavigateBack,
            NavigateForward,
            FocusSidebar,
            FocusContent,
            FocusFavorites
        ]
    );
}

use action_defs::{
    AddAction, DismissSelection, FocusContent, FocusFavorites, FocusSearch, FocusSidebar,
    LikeIllust, MoveSelectionDown, MoveSelectionEnd, MoveSelectionHome, MoveSelectionLeft,
    MoveSelectionRight, MoveSelectionUp, NavigateBack, NavigateForward, NextTab, OpenArtist,
    OpenSelection, PageSelectionDown, PageSelectionUp, PreviousTab, SaveIllust, ScrollIllustDown,
    ScrollIllustUp, ToggleFollowArtist, ToggleVisibility, UnbookmarkSelection,
};

#[must_use]
pub(super) fn shortcut_bindings() -> Vec<KeyBinding> {
    let nav = Some("Pixiview && NavReady && !Input");
    let app = Some("Pixiview && NavReady");
    let input = Some("Pixiview && NavReady > Input");

    macro_rules! primary {
        ($key:literal, $action:expr, $ctx:expr) => {
            [
                KeyBinding::new(concat!("cmd-", $key), $action, $ctx),
                KeyBinding::new(concat!("ctrl-", $key), $action, $ctx),
            ]
        };
    }

    let mut bindings = vec![
        KeyBinding::new("up", MoveSelectionUp, nav),
        KeyBinding::new("down", MoveSelectionDown, nav),
        KeyBinding::new("left", MoveSelectionLeft, nav),
        KeyBinding::new("right", MoveSelectionRight, nav),
        KeyBinding::new("home", MoveSelectionHome, nav),
        KeyBinding::new("end", MoveSelectionEnd, nav),
        KeyBinding::new("pageup", PageSelectionUp, nav),
        KeyBinding::new("pagedown", PageSelectionDown, nav),
        KeyBinding::new("enter", OpenSelection, nav),
        KeyBinding::new("space", AddAction, nav),
        KeyBinding::new("delete", UnbookmarkSelection, nav),
        KeyBinding::new("backspace", UnbookmarkSelection, nav),
        KeyBinding::new("escape", DismissSelection, app),
        KeyBinding::new("escape", DismissSelection, input),
        KeyBinding::new("alt-left", NavigateBack, app),
        KeyBinding::new("alt-right", NavigateForward, app),
    ];

    bindings.extend(primary!("enter", OpenArtist, nav));
    bindings.extend(primary!("up", ScrollIllustUp, nav));
    bindings.extend(primary!("down", ScrollIllustDown, nav));
    bindings.extend(primary!("left", PreviousTab, nav));
    bindings.extend(primary!("right", NextTab, nav));
    bindings.extend(primary!("f", ToggleFollowArtist, app));
    bindings.extend(primary!("p", ToggleVisibility, app));
    bindings.extend(primary!("l", LikeIllust, app));
    bindings.extend(primary!("s", SaveIllust, app));
    bindings.extend(primary!("k", FocusSearch, app));
    bindings.extend(primary!("1", FocusSidebar, app));
    bindings.extend(primary!("2", FocusContent, app));
    bindings.extend(primary!("3", FocusFavorites, app));
    bindings
}

pub fn init_shortcuts(cx: &mut App) {
    cx.bind_keys(shortcut_bindings());
}

fn step_ranking_tab(r18: bool, mode: RankingMode, forward: bool) -> Option<(bool, RankingMode)> {
    let modes = if r18 {
        RankingMode::R18
    } else {
        RankingMode::GENERAL
    };
    let pos = modes.iter().position(|&m| m == mode).unwrap_or(0);
    if forward {
        if let Some(&next) = modes.get(pos.saturating_add(1)) {
            return Some((r18, next));
        }
        let next_r18 = !r18;
        let other = if next_r18 {
            RankingMode::R18
        } else {
            RankingMode::GENERAL
        };
        other.first().copied().map(|first| (next_r18, first))
    } else {
        if let Some(prev_ix) = pos.checked_sub(1)
            && let Some(&prev) = modes.get(prev_ix)
        {
            return Some((r18, prev));
        }
        let next_r18 = !r18;
        let other = if next_r18 {
            RankingMode::R18
        } else {
            RankingMode::GENERAL
        };
        other.last().copied().map(|last| (next_r18, last))
    }
}

fn step_slice_index(current: usize, len: usize, forward: bool) -> Option<usize> {
    if len <= 1 {
        return None;
    }
    let next = if forward {
        let candidate = current.saturating_add(1);
        if candidate >= len { 0 } else { candidate }
    } else {
        current
            .checked_sub(1)
            .unwrap_or_else(|| len.saturating_sub(1))
    };
    (next != current).then_some(next)
}

impl WorkspaceView {
    pub(super) fn workspace_key_context(&self, cx: &Context<Self>) -> &'static str {
        let auth = &self.services.read(cx).auth;
        let has_local = self.bookmarks.read(cx).total_count() > 0;
        if self.detail.lightbox.is_open() {
            "Pixiview Lightbox"
        } else if auth.login.is_none() && (auth.session.is_some() || has_local) {
            "Pixiview NavReady"
        } else {
            "Pixiview"
        }
    }

    pub(in crate::ui) fn sync_child_focus(&self, cx: &mut Context<Self>) {
        let fav_focused = self
            .keyboard
            .cursor(KeyboardRegion::Favorites)
            .filter(|&ix| self.keyboard.is_focused(KeyboardRegion::Favorites, ix));
        self.editor
            .update(cx, |editor, cx| editor.set_focused_row(fav_focused, cx));

        let content_focused = self
            .keyboard
            .cursor(KeyboardRegion::Content)
            .filter(|&ix| self.keyboard.is_focused(KeyboardRegion::Content, ix));
        let bookmarks_focused = (self.nav.page == Page::Bookmarks)
            .then_some(content_focused)
            .flatten();
        let feeds_focused = matches!(self.nav.page, Page::Home | Page::Rankings | Page::Feed)
            .then_some(content_focused)
            .flatten();
        self.bookmarks
            .update(cx, |bm, cx| bm.set_focused_index(bookmarks_focused, cx));
        self.feeds
            .update(cx, |feeds, cx| feeds.set_focused_index(feeds_focused, cx));
    }

    pub(in crate::ui) fn on_workspace_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.detail.lightbox.is_open() || self.keyboard.region() != KeyboardRegion::Favorites {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform || mods.alt || mods.function {
            return;
        }
        let Some(key_char) = event.keystroke.key_char.as_deref() else {
            return;
        };
        if key_char.is_empty() || key_char == " " || key_char.chars().any(char::is_control) {
            return;
        }
        let handled = self.editor.update(cx, |editor, cx| {
            editor.handle_type_to_filter(key_char, window, cx)
        });
        if handled {
            cx.stop_propagation();
        }
    }

    pub(in crate::ui) fn step_editor_cursor_from_input(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = {
            let rows = self.editor.read(cx).rows();
            step_matching_index(None, rows.len(), down, |ix| {
                matches!(rows.get(ix), Some(EditorTagRow::Tag { .. }))
            })
        };
        let _ = self
            .keyboard
            .focus_region(KeyboardRegion::Favorites, self.region_layout(cx));
        self.keyboard.set_favorites_cursor(target);
        if let Some(ix) = target {
            self.reveal_keyboard_index(KeyboardRegion::Favorites, ix, cx);
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    pub(in crate::ui) fn on_global_search_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search.autocomplete.open || self.search.autocomplete.items.is_empty() {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform || mods.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => {
                cx.stop_propagation();
                self.search.autocomplete.step(true);
                cx.notify();
            }
            "up" => {
                cx.stop_propagation();
                self.search.autocomplete.step(false);
                cx.notify();
            }
            "enter" => {
                if let Some(ix) = self.search.autocomplete.index
                    && let Some(tag_name) = self
                        .search
                        .autocomplete
                        .items
                        .get(ix)
                        .map(|t| t.name.clone())
                {
                    cx.stop_propagation();
                    self.search.autocomplete.dismiss();
                    self.open_search_tag(&tag_name, window, cx);
                    window.focus(&self.keyboard_focus, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn trending_columns(&self, cx: &Context<Self>) -> usize {
        // Trending card is 148px + 10px gap; compute approximate columns from last grid tile size.
        let approx_width = self.bookmarks.read(cx).last_tile_px().mul_add(6.0, 60.0);
        let mut cols = 1_usize;
        for candidate in 2_u16..=12 {
            if f32::from(candidate) * 158.0 <= approx_width {
                cols = usize::from(candidate);
            } else {
                break;
            }
        }
        cols
    }

    pub(super) fn region_layout(&self, cx: &Context<Self>) -> RegionLayout {
        let sidebar_count = Page::SIDEBAR_NAV
            .len()
            .saturating_add(self.services.read(cx).followed_artists.len());
        let content = match self.nav.page {
            Page::Bookmarks => ContentLayout::Grid {
                count: self.bookmarks.read(cx).illust_count(),
                columns: GRID_COLUMNS,
            },
            Page::Home => ContentLayout::Grid {
                count: self.feeds.read(cx).item_count(FeedKind::Home),
                columns: GRID_COLUMNS,
            },
            Page::Rankings => ContentLayout::Grid {
                count: self.feeds.read(cx).item_count(FeedKind::Rankings),
                columns: GRID_COLUMNS,
            },
            Page::Feed => ContentLayout::Grid {
                count: self.feeds.read(cx).item_count(FeedKind::Feed),
                columns: GRID_COLUMNS,
            },
            Page::Search => match self.search.tab {
                SearchTab::Illustrations if self.search.query.word.trim().is_empty() => {
                    ContentLayout::Grid {
                        count: self.search.trending.len(),
                        columns: self.trending_columns(cx),
                    }
                }
                SearchTab::Illustrations => ContentLayout::Grid {
                    count: self.search.illusts.items.len(),
                    columns: GRID_COLUMNS,
                },
                SearchTab::Users => ContentLayout::List {
                    count: self.search.users.items.len(),
                },
            },
            Page::Artist(_) => match self.artist.tab {
                ArtistTab::Similar => ContentLayout::List {
                    count: self.artist.similar.items.len(),
                },
                tab => ContentLayout::Grid {
                    count: self
                        .artist
                        .works_feed(tab)
                        .map_or(0, |feed| feed.items.len()),
                    columns: GRID_COLUMNS,
                },
            },
            Page::IllustDetail(_) => match self.detail.right_mode {
                DetailRightPaneMode::Metadata => ContentLayout::Grid {
                    count: self.detail.related.items.len(),
                    columns: DETAIL_RELATED_COLUMNS,
                },
                DetailRightPaneMode::Comments => ContentLayout::Detail,
            },
        };
        RegionLayout {
            sidebar_count,
            content,
            favorites_count: self.editor.read(cx).rows().len(),
        }
    }

    pub(super) fn bind_keyboard_actions(root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &MoveSelectionUp, window, cx| {
            this.handle_move_vertical(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionDown, window, cx| {
            this.handle_move_vertical(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionLeft, window, cx| {
            this.handle_move_horizontal(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionRight, window, cx| {
            this.handle_move_horizontal(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionHome, window, cx| {
            this.handle_move_edge(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveSelectionEnd, window, cx| {
            this.handle_move_edge(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PageSelectionUp, window, cx| {
            this.handle_move_page(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &PageSelectionDown, window, cx| {
            this.handle_move_page(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ScrollIllustUp, window, cx| {
            this.handle_scroll_illust(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ScrollIllustDown, window, cx| {
            this.handle_scroll_illust(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &DismissSelection, window, cx| {
            this.dismiss_autocomplete(cx);
            this.keyboard.hide();
            this.sync_child_focus(cx);
            window.focus(&this.keyboard_focus, cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenSelection, window, cx| {
            this.handle_open_selection(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenArtist, window, cx| {
            this.handle_open_artist(window, cx);
        }))
        .on_action(cx.listener(|this, _: &AddAction, window, cx| {
            this.handle_add_action(window, cx);
        }))
        .on_action(cx.listener(|this, _: &UnbookmarkSelection, window, cx| {
            this.handle_unbookmark_action(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleFollowArtist, window, cx| {
            this.handle_follow_action(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleVisibility, window, cx| {
            this.handle_toggle_visibility(window, cx);
        }))
        .on_action(cx.listener(|this, _: &LikeIllust, _, cx| {
            if matches!(this.nav.page, Page::IllustDetail(_)) {
                this.like_current_illust(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SaveIllust, _, cx| {
            if matches!(this.nav.page, Page::IllustDetail(_)) {
                this.save_current_illust(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
            this.change_tab_from_keyboard(false, cx);
        }))
        .on_action(cx.listener(|this, _: &NextTab, _, cx| {
            this.change_tab_from_keyboard(true, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
            this.handle_focus_search(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
            this.keyboard.set_region(KeyboardRegion::Content);
            this.sync_child_focus(cx);
            this.history_step(true, window, cx);
            window.focus(&this.keyboard_focus, cx);
        }))
        .on_action(cx.listener(|this, _: &NavigateForward, window, cx| {
            this.keyboard.set_region(KeyboardRegion::Content);
            this.sync_child_focus(cx);
            this.history_step(false, window, cx);
            window.focus(&this.keyboard_focus, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusSidebar, window, cx| {
            this.focus_keyboard_region(KeyboardRegion::Sidebar, window, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusContent, window, cx| {
            this.focus_keyboard_region(KeyboardRegion::Content, window, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusFavorites, window, cx| {
            this.focus_keyboard_region(KeyboardRegion::Favorites, window, cx);
        }))
    }

    fn handle_focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav.page == Page::Bookmarks {
            self.bookmarks
                .update(cx, |bookmarks, cx| bookmarks.focus_search(window, cx));
        } else {
            if !self.search.autocomplete.items.is_empty()
                && !self.global_search_input.read(cx).value().trim().is_empty()
            {
                self.search.autocomplete.open = true;
            }
            self.global_search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            cx.notify();
        }
    }

    fn focus_keyboard_region(
        &mut self,
        region: KeyboardRegion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = self.region_layout(cx);
        let target = if region == KeyboardRegion::Favorites {
            self.keyboard.set_region(KeyboardRegion::Favorites);
            let _ = self
                .keyboard
                .focus_region(KeyboardRegion::Favorites, layout);
            let current = self.keyboard.cursor(KeyboardRegion::Favorites);
            let snapped = {
                let rows = self.editor.read(cx).rows();
                current
                    .filter(|&ix| matches!(rows.get(ix), Some(EditorTagRow::Tag { .. })))
                    .or_else(|| {
                        step_matching_index(None, rows.len(), true, |ix| {
                            matches!(rows.get(ix), Some(EditorTagRow::Tag { .. }))
                        })
                    })
            };
            self.keyboard.set_favorites_cursor(snapped);
            snapped
        } else {
            self.keyboard.focus_region(region, layout)
        };
        if let Some(index) = target {
            self.reveal_keyboard_index(region, index, cx);
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn scroll_detail_images_by(&self, delta_px: f32) {
        let current = self.detail.images_scroll.logical_scroll_top();
        let current_px: f32 = current.offset_in_item.into();
        if delta_px < 0.0 && current_px <= 0.0 {
            if let Some(prev_item) = current.item_ix.checked_sub(1) {
                self.detail.images_scroll.scroll_to_reveal_item(prev_item);
            }
            return;
        }
        let next_offset = px((current_px + delta_px).max(0.0));
        self.detail.images_scroll.scroll_to(ListOffset {
            item_ix: current.item_ix,
            offset_in_item: next_offset,
        });
    }

    fn handle_scroll_illust(&self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.nav.page, Page::IllustDetail(_)) {
            return;
        }
        let delta = if down {
            DETAIL_SCROLL_STEP_PX
        } else {
            -DETAIL_SCROLL_STEP_PX
        };
        self.scroll_detail_images_by(delta);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn handle_move_vertical(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.keyboard.region() == KeyboardRegion::Favorites {
            let current = self.keyboard.cursor(KeyboardRegion::Favorites);
            let next = {
                let rows = self.editor.read(cx).rows();
                step_matching_index(current, rows.len(), down, |ix| {
                    matches!(rows.get(ix), Some(EditorTagRow::Tag { .. }))
                })
            };
            let _ = self
                .keyboard
                .focus_region(KeyboardRegion::Favorites, self.region_layout(cx));
            self.keyboard.set_favorites_cursor(next);
            next
        } else {
            self.keyboard.move_vertical(down, self.region_layout(cx))
        };

        if let Some(index) = target {
            self.reveal_keyboard_index(self.keyboard.region(), index, cx);
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn handle_move_horizontal(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.keyboard.move_horizontal(right, self.region_layout(cx)) {
            self.reveal_keyboard_index(self.keyboard.region(), index, cx);
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn handle_move_page(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .keyboard
            .move_by_page(down, PAGE_JUMP_ROWS, self.region_layout(cx))
        {
            if self.keyboard.region() == KeyboardRegion::Favorites {
                let snapped = {
                    let rows = self.editor.read(cx).rows();
                    step_matching_index(Some(index), rows.len(), down, |ix| {
                        matches!(rows.get(ix), Some(EditorTagRow::Tag { .. }))
                    })
                };
                self.keyboard.set_favorites_cursor(snapped);
                if let Some(ix) = snapped {
                    self.reveal_keyboard_index(KeyboardRegion::Favorites, ix, cx);
                }
            } else {
                self.reveal_keyboard_index(self.keyboard.region(), index, cx);
            }
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn handle_move_edge(&mut self, end: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.keyboard.region() == KeyboardRegion::Favorites {
            let next = {
                let rows = self.editor.read(cx).rows();
                step_matching_index(None, rows.len(), !end, |ix| {
                    matches!(rows.get(ix), Some(EditorTagRow::Tag { .. }))
                })
            };
            let _ = self
                .keyboard
                .focus_region(KeyboardRegion::Favorites, self.region_layout(cx));
            self.keyboard.set_favorites_cursor(next);
            next
        } else {
            self.keyboard.move_to_edge(end, self.region_layout(cx))
        };

        if let Some(index) = target {
            self.reveal_keyboard_index(self.keyboard.region(), index, cx);
        }
        self.sync_child_focus(cx);
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn reveal_keyboard_index(&self, region: KeyboardRegion, index: usize, cx: &Context<Self>) {
        match region {
            KeyboardRegion::Sidebar => {
                if let Some(artist_ix) = index.checked_sub(Page::SIDEBAR_NAV.len()) {
                    self.following_scroll
                        .scroll_to_item(artist_ix, ScrollStrategy::Nearest);
                }
            }
            KeyboardRegion::Favorites => {
                self.editor.read(cx).reveal_row(index);
            }
            KeyboardRegion::Content => match self.nav.page {
                Page::Bookmarks => self.bookmarks.read(cx).reveal_index(index),
                Page::Home => self.feeds.read(cx).reveal_index(FeedKind::Home, index),
                Page::Rankings => self.feeds.read(cx).reveal_index(FeedKind::Rankings, index),
                Page::Feed => self.feeds.read(cx).reveal_index(FeedKind::Feed, index),
                Page::Search => match self.search.tab {
                    SearchTab::Illustrations if !self.search.query.word.trim().is_empty() => {
                        let row = index / GRID_COLUMNS;
                        self.search
                            .illusts
                            .scroll
                            .scroll_to_reveal_item(row.saturating_add(1));
                    }
                    SearchTab::Users => {
                        self.search
                            .users
                            .scroll
                            .scroll_to_reveal_item(index.saturating_add(1));
                    }
                    SearchTab::Illustrations => {}
                },
                Page::Artist(_) => match self.artist.tab {
                    ArtistTab::Similar => {
                        self.artist
                            .similar
                            .scroll
                            .scroll_to_reveal_item(index.saturating_add(1));
                    }
                    tab => {
                        if let Some(feed) = self.artist.works_feed(tab) {
                            let row = index / GRID_COLUMNS;
                            feed.scroll.scroll_to_reveal_item(row.saturating_add(1));
                        }
                    }
                },
                Page::IllustDetail(_) => {
                    if self.detail.right_mode == DetailRightPaneMode::Metadata {
                        let row = index / DETAIL_RELATED_COLUMNS;
                        self.detail
                            .related
                            .scroll
                            .scroll_to_reveal_item(row.saturating_add(1));
                    }
                }
            },
        }
    }

    fn focused_content_illust_id(&self, cx: &Context<Self>) -> Option<i64> {
        let index = self.keyboard.cursor(KeyboardRegion::Content)?;
        match self.nav.page {
            Page::Bookmarks => self.bookmarks.read(cx).illust_id_at(index, cx),
            Page::Home => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Home, index)
                .map(|i| i.id),
            Page::Rankings => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Rankings, index)
                .map(|i| i.id),
            Page::Feed => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Feed, index)
                .map(|i| i.id),
            Page::Search if self.search.tab == SearchTab::Illustrations => {
                if self.search.query.word.trim().is_empty() {
                    self.search.trending.get(index).map(|t| t.illust.id)
                } else {
                    self.search.illusts.items.get(index).map(|i| i.id)
                }
            }
            Page::Artist(_) => self
                .artist
                .works_feed(self.artist.tab)
                .and_then(|feed| feed.items.get(index))
                .map(|i| i.id),
            Page::IllustDetail(_) if self.detail.right_mode == DetailRightPaneMode::Metadata => {
                self.detail.related.items.get(index).map(|i| i.id)
            }
            _ => None,
        }
    }

    fn focused_content_remote_illust(&self, cx: &Context<Self>) -> Option<PixivIllust> {
        let index = self.keyboard.cursor(KeyboardRegion::Content)?;
        match self.nav.page {
            Page::Home => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Home, index)
                .cloned(),
            Page::Rankings => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Rankings, index)
                .cloned(),
            Page::Feed => self
                .feeds
                .read(cx)
                .illust_at(FeedKind::Feed, index)
                .cloned(),
            Page::Search if self.search.tab == SearchTab::Illustrations => {
                if self.search.query.word.trim().is_empty() {
                    self.search.trending.get(index).map(|t| t.illust.clone())
                } else {
                    self.search.illusts.items.get(index).cloned()
                }
            }
            Page::Artist(_) => self
                .artist
                .works_feed(self.artist.tab)
                .and_then(|feed| feed.items.get(index))
                .cloned(),
            Page::IllustDetail(_) if self.detail.right_mode == DetailRightPaneMode::Metadata => {
                self.detail.related.items.get(index).cloned()
            }
            _ => None,
        }
    }

    fn handle_open_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.keyboard.region() {
            KeyboardRegion::Sidebar => {
                if !self.keyboard.is_visible() {
                    return;
                }
                let Some(index) = self.keyboard.cursor(KeyboardRegion::Sidebar) else {
                    return;
                };
                if let Some((_, _, page)) = Page::SIDEBAR_NAV.get(index) {
                    self.navigate_to(page.clone(), cx);
                    self.keyboard.set_region(KeyboardRegion::Content);
                } else if let Some(artist_id) = index
                    .checked_sub(Page::SIDEBAR_NAV.len())
                    .and_then(|ix| self.services.read(cx).followed_artists.get(ix))
                    .map(|artist| artist.user_id)
                {
                    self.navigate_to(Page::Artist(artist_id), cx);
                    self.keyboard.set_region(KeyboardRegion::Content);
                }
            }
            KeyboardRegion::Favorites => {
                if let Some(illust_id) = self.editor.read(cx).current_illust().map(|i| i.id) {
                    self.open_illust_from_active_list(illust_id, cx);
                    self.keyboard.set_region(KeyboardRegion::Content);
                    self.sync_child_focus(cx);
                }
            }
            KeyboardRegion::Content => {
                if matches!(self.nav.page, Page::IllustDetail(_)) {
                    if self.keyboard.is_visible()
                        && let Some(related_id) = self.focused_content_illust_id(cx)
                    {
                        self.open_illust_from_active_list(related_id, cx);
                    } else {
                        self.open_detail_lightbox(0, window, cx);
                    }
                    return;
                }
                if !self.keyboard.is_visible() {
                    return;
                }
                let Some(index) = self.keyboard.cursor(KeyboardRegion::Content) else {
                    return;
                };
                match self.nav.page {
                    Page::Search
                        if self.search.tab == SearchTab::Illustrations
                            && self.search.query.word.trim().is_empty() =>
                    {
                        if let Some(tag) = self.search.trending.get(index).map(|t| t.tag.clone()) {
                            self.open_search_tag(&tag, window, cx);
                        }
                    }
                    Page::Search if self.search.tab == SearchTab::Users => {
                        if let Some(uid) = self.search.users.items.get(index).map(|u| u.user.id) {
                            self.navigate_to(Page::Artist(uid), cx);
                        }
                    }
                    Page::Artist(_) if self.artist.tab == ArtistTab::Similar => {
                        if let Some(uid) = self.artist.similar.items.get(index).map(|u| u.user.id) {
                            self.navigate_to(Page::Artist(uid), cx);
                        }
                    }
                    _ => {
                        if let Some(illust_id) = self.focused_content_illust_id(cx) {
                            self.open_illust_from_active_list(illust_id, cx);
                        }
                    }
                }
            }
        }
        window.focus(&self.keyboard_focus, cx);
        cx.notify();
    }

    fn handle_open_artist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let artist_id = match self.keyboard.region() {
            KeyboardRegion::Favorites => self.editor.read(cx).current_illust().map(|i| i.user.id),
            KeyboardRegion::Content => match self.nav.page {
                Page::IllustDetail(_) => {
                    if self.keyboard.is_visible()
                        && let Some(related) = self.focused_content_remote_illust(cx)
                    {
                        Some(related.user.id)
                    } else {
                        self.detail.illust.as_ref().map(|i| i.user.id)
                    }
                }
                Page::Bookmarks => self
                    .keyboard
                    .cursor(KeyboardRegion::Content)
                    .and_then(|ix| self.bookmarks.read(cx).artist_id_at(ix, cx)),
                _ => self.focused_content_remote_illust(cx).map(|i| i.user.id),
            },
            KeyboardRegion::Sidebar => None,
        };
        if let Some(uid) = artist_id {
            self.navigate_to(Page::Artist(uid), cx);
            self.keyboard.set_region(KeyboardRegion::Content);
            self.sync_child_focus(cx);
            window.focus(&self.keyboard_focus, cx);
            cx.notify();
        }
    }

    fn handle_add_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.keyboard.region() {
            KeyboardRegion::Favorites => {
                if !self.keyboard.is_visible() {
                    return;
                }
                let tag_name = self.keyboard.cursor(KeyboardRegion::Favorites).and_then(|ix| {
                    match self.editor.read(cx).rows().get(ix) {
                        Some(EditorTagRow::Tag { name, .. }) => Some(name.clone()),
                        _ => None,
                    }
                });
                if let Some(tag_name) = tag_name {
                    self.editor
                        .update(cx, |editor, cx| editor.toggle_tag(&tag_name, cx));
                }
            }
            KeyboardRegion::Content => {
                if let Page::IllustDetail(illust_id) = self.nav.page {
                    let target_id = if self.keyboard.is_visible() {
                        self.focused_content_illust_id(cx).unwrap_or(illust_id)
                    } else {
                        illust_id
                    };
                    self.on_card_favorite_clicked(target_id, cx);
                    window.focus(&self.keyboard_focus, cx);
                    return;
                }
                if !self.keyboard.is_visible() {
                    return;
                }
                if self.nav.page == Page::Search
                    && self.search.tab == SearchTab::Illustrations
                    && self.search.query.word.trim().is_empty()
                {
                    if let Some(illust_id) = self.focused_content_illust_id(cx) {
                        self.open_illust_from_active_list(illust_id, cx);
                    }
                    window.focus(&self.keyboard_focus, cx);
                    return;
                }
                if let Some(illust_id) = self.focused_content_illust_id(cx) {
                    if self.nav.page == Page::Bookmarks {
                        self.open_bookmark_editor_by_id(illust_id, cx);
                    } else {
                        self.on_card_favorite_clicked(illust_id, cx);
                    }
                }
            }
            KeyboardRegion::Sidebar => {}
        }
        window.focus(&self.keyboard_focus, cx);
    }

    fn handle_unbookmark_action(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keyboard.region() == KeyboardRegion::Favorites
            && self.editor.read(cx).is_bookmarked()
        {
            self.editor
                .update(cx, BookmarkEditorView::remove_bookmark);
            window.focus(&self.keyboard_focus, cx);
        }
    }

    fn handle_follow_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.nav.page, Page::Artist(_))
            && (self.artist.tab != ArtistTab::Similar || !self.keyboard.is_visible())
        {
            self.click_artist_profile_follow(false, cx);
            window.focus(&self.keyboard_focus, cx);
            return;
        }

        let target_user = if self.keyboard.region() == KeyboardRegion::Favorites {
            self.editor
                .read(cx)
                .current_illust()
                .map(|i| i.user.clone())
        } else if matches!(self.nav.page, Page::IllustDetail(_)) {
            if self.keyboard.is_visible()
                && let Some(related) = self.focused_content_remote_illust(cx)
            {
                Some(related.user)
            } else {
                self.detail.illust.as_ref().map(|i| i.user.clone())
            }
        } else if self.keyboard.is_visible() {
            match self.nav.page {
                Page::Search if self.search.tab == SearchTab::Users => self
                    .keyboard
                    .cursor(KeyboardRegion::Content)
                    .and_then(|ix| self.search.users.items.get(ix))
                    .map(|u| u.user.clone()),
                Page::Artist(_) if self.artist.tab == ArtistTab::Similar => self
                    .keyboard
                    .cursor(KeyboardRegion::Content)
                    .and_then(|ix| self.artist.similar.items.get(ix))
                    .map(|u| u.user.clone()),
                _ => self.focused_content_remote_illust(cx).map(|i| i.user),
            }
        } else {
            None
        };

        if let Some(user) = target_user {
            let currently_followed = self.is_artist_followed(user.id, user.is_followed, cx);
            self.toggle_follow_artist(
                user.id,
                user.name,
                user.account,
                user.profile_image_urls.medium,
                !currently_followed,
                BookmarkRestrict::Public,
                cx,
            );
            window.focus(&self.keyboard_focus, cx);
        }
    }

    fn handle_toggle_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (editor_bookmarked, editor_illust_id) = {
            let editor = self.editor.read(cx);
            (
                editor.is_bookmarked(),
                editor.current_illust().map(|i| i.id),
            )
        };
        if self.keyboard.region() == KeyboardRegion::Favorites && editor_bookmarked {
            self.editor
                .update(cx, BookmarkEditorView::toggle_visibility);
        } else if matches!(self.nav.page, Page::Artist(_)) {
            self.click_artist_profile_follow(true, cx);
        } else if let Page::IllustDetail(illust_id) = self.nav.page
            && editor_bookmarked
            && editor_illust_id == Some(illust_id)
        {
            self.editor
                .update(cx, BookmarkEditorView::toggle_visibility);
        }
        window.focus(&self.keyboard_focus, cx);
    }

    fn change_tab_from_keyboard(&mut self, forward: bool, cx: &mut Context<Self>) {
        match self.nav.page {
            Page::IllustDetail(_) => {
                let neighbor = if forward {
                    self.detail.neighbors.next.as_ref()
                } else {
                    self.detail.neighbors.previous.as_ref()
                };
                if let Some(target) = neighbor.map(|item| item.id) {
                    self.open_neighbor_illust(target, cx);
                }
            }
            Page::Rankings => {
                let (r18, mode) = {
                    let feeds = self.feeds.read(cx);
                    (feeds.ranking_r18(), feeds.ranking_mode())
                };
                if let Some((next_r18, next_mode)) = step_ranking_tab(r18, mode, forward) {
                    self.keyboard.clear_content_cursor();
                    self.sync_child_focus(cx);
                    self.feeds.update(cx, |feeds, cx| {
                        feeds.select_ranking_scope_and_mode(next_r18, next_mode, cx);
                    });
                }
            }
            Page::Feed => {
                let scopes = FollowRestrict::ALL;
                let current = self.feeds.read(cx).feed_restrict();
                if let Some(pos) = scopes.iter().position(|&r| r == current)
                    && let Some(next_ix) = step_slice_index(pos, scopes.len(), forward)
                    && let Some(&next_scope) = scopes.get(next_ix)
                {
                    self.keyboard.clear_content_cursor();
                    self.sync_child_focus(cx);
                    self.feeds.update(cx, |feeds, cx| {
                        feeds.select_feed_restrict(next_scope, cx);
                    });
                }
            }
            Page::Search => {
                let next = match self.search.tab {
                    SearchTab::Illustrations => SearchTab::Users,
                    SearchTab::Users => SearchTab::Illustrations,
                };
                self.keyboard.clear_content_cursor();
                self.set_search_tab(next, cx);
            }
            Page::Artist(_) => {
                const TABS: &[ArtistTab] = &[
                    ArtistTab::Illustrations,
                    ArtistTab::Manga,
                    ArtistTab::Bookmarks,
                    ArtistTab::Similar,
                ];
                if let Some(pos) = TABS.iter().position(|&t| t == self.artist.tab)
                    && let Some(next_ix) = step_slice_index(pos, TABS.len(), forward)
                    && let Some(&next_tab) = TABS.get(next_ix)
                {
                    self.keyboard.clear_content_cursor();
                    self.set_artist_tab(next_tab, cx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{shortcut_bindings, step_ranking_tab, step_slice_index};
    use crate::pixiv::RankingMode;

    #[test]
    fn shortcut_bindings_parse_cleanly() {
        assert!(!shortcut_bindings().is_empty());
    }

    #[test]
    fn step_ranking_tab_loops_across_general_and_r18_boundaries() {
        let first_general = RankingMode::GENERAL.first().copied();
        let last_general = RankingMode::GENERAL.last().copied();
        let first_r18 = RankingMode::R18.first().copied();
        let last_r18 = RankingMode::R18.last().copied();

        if let (Some(fg), Some(lg), Some(fr), Some(lr)) =
            (first_general, last_general, first_r18, last_r18)
        {
            assert_eq!(step_ranking_tab(false, lg, true), Some((true, fr)));
            assert_eq!(step_ranking_tab(true, lr, true), Some((false, fg)));
            assert_eq!(step_ranking_tab(false, fg, false), Some((true, lr)));
            assert_eq!(step_ranking_tab(true, fr, false), Some((false, lg)));
        }
    }

    #[test]
    fn step_slice_index_wraps_both_directions() {
        assert_eq!(step_slice_index(0, 4, true), Some(1));
        assert_eq!(step_slice_index(3, 4, true), Some(0));
        assert_eq!(step_slice_index(0, 4, false), Some(3));
        assert_eq!(step_slice_index(2, 4, false), Some(1));
        assert_eq!(step_slice_index(0, 1, true), None);
    }
}
