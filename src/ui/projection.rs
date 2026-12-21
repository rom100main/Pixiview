//! Pure 6-wide illustration grid projection and responsive square tile sizing.
use std::ops::Range;

/// Fixed number of illustration cards per row in Pixiview v1.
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

/// Computes the exact square tile side length (in logical pixels) so 6 tiles plus
/// 5 gaps span the full `available_width_px` edge-to-edge without right-edge slack.
#[must_use]
pub fn compute_tile_px(available_width_px: f32, gap_px: f32) -> f32 {
    // 6 columns => 5 inter-column gaps.
    let total_gaps = gap_px * 5.0;
    let usable = (available_width_px - total_gaps).max(0.0);
    (usable / 6.0).max(MIN_TILE_PX)
}

#[cfg(test)]
mod tests {
    use super::{GRID_COLUMNS, GRID_GAP_PX, compute_tile_px, grid_row_count, row_slice_range};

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
}
