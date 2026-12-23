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

#[cfg(test)]
mod tests {
    use super::{
        GRID_COLUMNS, GRID_GAP_PX, compute_tile_px, grid_row_count, plan_list_splice,
        row_slice_range,
    };

    #[test]
    fn computes_six_wide_row_counts_and_ranges() {
        assert_eq!(GRID_COLUMNS, 6);
        assert_eq!(grid_row_count(0), 0);
        assert_eq!(grid_row_count(1), 1);
        assert_eq!(grid_row_count(6), 1);
        assert_eq!(grid_row_count(7), 2);
        assert_eq!(grid_row_count(13), 3);

        assert_eq!(row_slice_range(0, 0), 0..0);
        assert_eq!(row_slice_range(0, 4), 0..4);
        assert_eq!(row_slice_range(0, 13), 0..6);
        assert_eq!(row_slice_range(1, 13), 6..12);
        assert_eq!(row_slice_range(2, 13), 12..13);
        assert_eq!(row_slice_range(3, 13), 13..13);
    }

    #[test]
    fn computes_responsive_square_tile_size_with_minimum_bound() {
        // (1260 - 60) / 6 = 200.0
        assert!((compute_tile_px(1260.0, GRID_GAP_PX) - 200.0).abs() < f32::EPSILON);
        // Non-divisible width retains subpixel precision so 6 flex columns match square height
        assert!((compute_tile_px(1263.0, GRID_GAP_PX) - 200.5).abs() < f32::EPSILON);
        // Narrow viewport clamps to minimum tile size
        assert!((compute_tile_px(100.0, GRID_GAP_PX) - 72.0).abs() < f32::EPSILON);
    }

    #[test]
    fn list_splice_appends_and_trims_only_at_tail_unless_forced() {
        // Unchanged without resize => no-op
        assert_eq!(plan_list_splice(1, 5, 5, false), None);
        // Append 5 new rows after 1 header + 5 existing rows => insert strictly at tail 6..6
        assert_eq!(plan_list_splice(1, 5, 10, false), Some((6..6, 5)));
        // Shrink from 10 to 3 => trim strictly tail 4..11
        assert_eq!(plan_list_splice(1, 10, 3, false), Some((4..11, 0)));
        // Headerless list append
        assert_eq!(plan_list_splice(0, 10, 25, false), Some((10..10, 15)));
        // Forced replace on width resize => replace all dynamic rows 1..6
        assert_eq!(plan_list_splice(1, 5, 5, true), Some((1..6, 5)));
    }
}
