//! Pure 6-wide illustration grid projection, responsive square tile sizing,
//! and incremental `ListState` row splicing.
use std::ops::Range;

use gpui_kit::ListState;

/// Fixed number of illustration cards per row.
pub const GRID_COLUMNS: usize = 6;
/// Spacing between grid cards and rows in pixels.
pub const GRID_GAP_PX: f32 = 12.0;
/// Minimum square tile dimension in pixels for narrow windows.
const MIN_TILE_PX: f32 = 72.0;

/// Returns the number of 6-column rows needed to display `item_count` illustrations.
#[must_use]
pub const fn grid_row_count(item_count: usize) -> usize {
    item_count.div_ceil(GRID_COLUMNS)
}

/// Returns the item index range rendered in `row_index` for a total of `item_count` items.
#[must_use]
pub fn row_slice_range(row_index: usize, item_count: usize) -> Range<usize> {
    let start = row_index.saturating_mul(GRID_COLUMNS).min(item_count);
    let end = start.saturating_add(GRID_COLUMNS).min(item_count);
    start..end
}

/// Computes the exact square tile side length (in logical pixels)
/// so 6 tiles plus 5 gaps span the full `available_width_px` edge-to-edge without right-edge slack.
#[must_use]
pub fn compute_tile_px(available_width_px: f32, gap_px: f32) -> f32 {
    // 6 columns => 5 inter-column gaps.
    let total_gaps = gap_px * 5.0;
    let usable = (available_width_px - total_gaps).max(0.0);
    (usable / 6.0).max(MIN_TILE_PX)
}

/// Computes the minimal `(range, count)` splice on a [`ListState`] with `header_items`
/// leading fixed items followed by dynamic rows.
///
/// - `force_replace == true`: replaces `header_items..(header_items + old_rows)` with `new_rows`
///   (used when row heights change on viewport resize).
/// - `new_rows > old_rows`: appends strictly at `old_end..old_end` so GPUI preserves the current
///   scroll offset and all previously measured item heights.
/// - `new_rows < old_rows`: trims strictly from the tail `new_end..old_end`.
#[must_use]
const fn plan_list_splice(
    header_items: usize,
    old_rows: usize,
    new_rows: usize,
    force_replace: bool,
) -> Option<(Range<usize>, usize)> {
    if !force_replace && new_rows == old_rows {
        return None;
    }
    let old_end = header_items.saturating_add(old_rows);
    if force_replace {
        Some((header_items..old_end, new_rows))
    } else if new_rows > old_rows {
        Some((old_end..old_end, new_rows.saturating_sub(old_rows)))
    } else {
        let new_end = header_items.saturating_add(new_rows);
        Some((new_end..old_end, 0))
    }
}

/// Incrementally splices `scroll` and updates `synced_rows` to match `new_rows` dynamic rows
/// after `header_items` fixed leading items, preserving scroll position and measured heights on append.
pub fn sync_list_rows(
    scroll: &ListState,
    header_items: usize,
    synced_rows: &mut usize,
    new_rows: usize,
    force_replace: bool,
) {
    if let Some((range, count)) =
        plan_list_splice(header_items, *synced_rows, new_rows, force_replace)
    {
        scroll.splice(range, count);
        *synced_rows = new_rows;
    }
}
