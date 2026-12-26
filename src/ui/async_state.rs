//! Reusable async request and paginated collection state primitives shared across UI pages.
use std::collections::HashSet;
use std::hash::Hash;
use std::sync::Arc;

use gpui_kit::{ListAlignment, ListOffset, ListState, Task, px};

use crate::pixiv::{PixivIllust, UserPreview};
use crate::ui::Generation;
use crate::ui::components::artist_row::artist_row_tile_px;
use crate::ui::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count, sync_list_rows};

/// Shared loading phase for one-shot and paginated async requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoadStatus {
    #[default]
    Idle,
    Loading,
    LoadingMore,
}

impl LoadStatus {
    #[must_use]
    pub const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }

    #[must_use]
    pub const fn is_loading(self) -> bool {
        matches!(self, Self::Loading)
    }

    #[must_use]
    pub const fn is_loading_more(self) -> bool {
        matches!(self, Self::LoadingMore)
    }

    #[must_use]
    pub const fn is_busy(self) -> bool {
        !self.is_idle()
    }
}

/// Cancellation-safe plumbing for a single in-flight async request.
#[derive(Default)]
pub struct AsyncSlot {
    pub status: LoadStatus,
    pub error: Option<String>,
    pub generation: Generation,
    pub task: Option<Task<()>>,
}

impl AsyncSlot {
    /// Cancels any previous task, clears any error, marks `Loading`, and returns a fresh generation.
    pub fn begin(&mut self) -> Generation {
        self.task = None;
        self.status = LoadStatus::Loading;
        self.error = None;
        self.generation.bump()
    }

    /// Marks `LoadingMore` when idle and returns the current generation.
    pub const fn begin_more(&mut self) -> Option<Generation> {
        if self.status.is_busy() {
            return None;
        }
        self.status = LoadStatus::LoadingMore;
        Some(self.generation)
    }

    #[must_use]
    pub const fn is_current(&self, generation: Generation) -> bool {
        self.generation.0 == generation.0
    }

    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.status.is_loading()
    }

    #[must_use]
    pub const fn is_loading_more(&self) -> bool {
        self.status.is_loading_more()
    }

    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.status.is_busy()
    }

    pub fn finish_ok(&mut self) {
        self.status = LoadStatus::Idle;
        self.error = None;
    }

    pub fn finish_err(&mut self, error: String) {
        self.status = LoadStatus::Idle;
        self.error = Some(error);
    }

    pub fn clear(&mut self) {
        self.task = None;
        self.generation.advance();
        self.status = LoadStatus::Idle;
        self.error = None;
    }
}

/// Generic paginated list/grid state with virtualized [`ListState`] synchronization.
pub struct PaginatedList<T> {
    pub items: Arc<[T]>,
    pub next_url: Option<String>,
    pub loaded_once: bool,
    pub request: AsyncSlot,
    pub scroll: ListState,
    pub synced_rows: usize,
    pub last_tile_px: f32,
    header_items: usize,
}

impl<T> Default for PaginatedList<T> {
    fn default() -> Self {
        Self::illust_grid()
    }
}

impl<T> PaginatedList<T> {
    #[must_use]
    pub fn new(header_items: usize, overdraw_px: f32, initial_tile_px: f32) -> Self {
        Self {
            items: Arc::from([]),
            next_url: None,
            loaded_once: false,
            request: AsyncSlot::default(),
            scroll: ListState::new(header_items, ListAlignment::Top, px(overdraw_px)),
            synced_rows: 0,
            last_tile_px: initial_tile_px,
            header_items,
        }
    }

    /// 6-wide illustration grid with 1 header row (`360px` overdraw, `150px` initial tile).
    #[must_use]
    pub fn illust_grid() -> Self {
        Self::new(1, 360.0, 150.0)
    }

    /// Artist preview rows with 1 header row (`360px` overdraw, `128px` initial tile).
    #[must_use]
    pub fn artist_rows() -> Self {
        Self::new(1, 360.0, 128.0)
    }

    /// Plain vertical list (e.g., comments or metadata + related rows).
    #[must_use]
    pub fn vertical_list(header_items: usize, overdraw_px: f32) -> Self {
        Self::new(header_items, overdraw_px, 0.0)
    }

    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.request.is_loading()
    }

    #[must_use]
    pub const fn is_loading_more(&self) -> bool {
        self.request.is_loading_more()
    }

    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.request.is_busy()
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.request.error.as_deref()
    }

    #[must_use]
    pub const fn has_next_page(&self) -> bool {
        self.next_url.is_some()
    }

    /// Resets items, cursor, and scroll position for a fresh load and returns the new generation.
    pub fn reset_for_reload(&mut self) -> Generation {
        self.items = Arc::from([]);
        self.next_url = None;
        sync_list_rows(
            &self.scroll,
            self.header_items,
            &mut self.synced_rows,
            0,
            false,
        );
        self.scroll.scroll_to(ListOffset::default());
        self.request.begin()
    }

    /// Begins a `load_more` request if idle and a next-page URL is present.
    pub fn begin_load_more(&mut self) -> Option<(Generation, String)> {
        if self.request.is_busy() {
            return None;
        }
        let cursor = self.next_url.clone()?;
        let generation = self.request.begin_more()?;
        Some((generation, cursor))
    }

    /// Applies an incoming page, deduplicating items by `key_fn`.
    pub fn apply_page<K, F>(
        &mut self,
        incoming: Vec<T>,
        next_url: Option<String>,
        replace: bool,
        key_fn: F,
    ) where
        T: Clone,
        K: Eq + Hash,
        F: Fn(&T) -> K,
    {
        let mut combined: Vec<T> = if replace {
            Vec::with_capacity(incoming.len())
        } else {
            self.items.to_vec()
        };
        let mut seen: HashSet<K> = combined.iter().map(&key_fn).collect();
        for item in incoming {
            if seen.insert(key_fn(&item)) {
                combined.push(item);
            }
        }
        self.items = Arc::from(combined);
        self.next_url = next_url.filter(|u| !u.trim().is_empty());
        self.loaded_once = true;
        self.request.finish_ok();
    }

    /// Cancels in-flight tasks and resets all items, pagination cursors, and synced rows.
    pub fn clear(&mut self) {
        self.request.clear();
        self.items = Arc::from([]);
        self.next_url = None;
        self.loaded_once = false;
        sync_list_rows(
            &self.scroll,
            self.header_items,
            &mut self.synced_rows,
            0,
            false,
        );
    }

    /// Synchronizes virtualized rows when tile width may affect row height.
    pub fn sync_tiled_rows(&mut self, tile_px: f32, row_count: usize) {
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;
        sync_list_rows(
            &self.scroll,
            self.header_items,
            &mut self.synced_rows,
            row_count,
            tile_changed,
        );
        if tile_changed {
            self.last_tile_px = tile_px;
        }
    }

    /// Synchronizes virtualized rows without width-driven height invalidation.
    pub fn sync_rows(&mut self, row_count: usize) {
        sync_list_rows(
            &self.scroll,
            self.header_items,
            &mut self.synced_rows,
            row_count,
            false,
        );
    }
}

impl PaginatedList<PixivIllust> {
    /// Synchronizes a 6-wide illustration grid against `available_width`.
    pub fn sync_illust_grid(&mut self, available_width: f32) {
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.items.len());
        self.sync_tiled_rows(tile_px, row_count);
    }

    /// Patches the local `is_bookmarked` flag on any matching illustration in this list.
    pub fn set_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) -> bool {
        if !self.items.iter().any(|i| i.id == illust_id) {
            return false;
        }
        let mut updated = self.items.to_vec();
        for item in &mut updated {
            if item.id == illust_id {
                item.is_bookmarked = bookmarked;
            }
        }
        self.items = Arc::from(updated);
        true
    }
}

impl PaginatedList<UserPreview> {
    /// Synchronizes responsive artist preview rows against `available_width`.
    pub fn sync_artist_rows(&mut self, available_width: f32) {
        let tile_px = artist_row_tile_px(available_width);
        self.sync_tiled_rows(tile_px, self.items.len());
    }
}
