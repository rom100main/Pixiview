//! Pure keyboard region and 2D grid/list cursor state machine for Pixiview.

/// Active keyboard focus region across Pixiview's 3-pane workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardRegion {
    #[default]
    Content,
    Sidebar,
    Favorites,
}

/// Geometry of the active central Content pane for cursor movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentLayout {
    Grid { count: usize, columns: usize },
    List { count: usize },
    Detail,
}

impl Default for ContentLayout {
    fn default() -> Self {
        Self::Grid {
            count: 0,
            columns: 6,
        }
    }
}

impl ContentLayout {
    #[must_use]
    pub const fn item_count(self) -> usize {
        match self {
            Self::Grid { count, .. } | Self::List { count } => count,
            Self::Detail => 0,
        }
    }
}

/// Current item counts / layout for each keyboard-navigable region.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionLayout {
    pub sidebar_count: usize,
    pub content: ContentLayout,
    pub favorites_count: usize,
}

/// Pure state machine tracking active region, highlight visibility, and per-region cursors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardNavigation {
    region: KeyboardRegion,
    visible: bool,
    sidebar_cursor: Option<usize>,
    content_cursor: Option<usize>,
    favorites_cursor: Option<usize>,
}

impl KeyboardNavigation {
    #[must_use]
    pub const fn region(&self) -> KeyboardRegion {
        self.region
    }

    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    #[must_use]
    pub const fn cursor(&self, region: KeyboardRegion) -> Option<usize> {
        match region {
            KeyboardRegion::Sidebar => self.sidebar_cursor,
            KeyboardRegion::Content => self.content_cursor,
            KeyboardRegion::Favorites => self.favorites_cursor,
        }
    }

    #[must_use]
    pub fn is_focused(&self, region: KeyboardRegion, index: usize) -> bool {
        self.visible && self.region == region && self.cursor(region) == Some(index)
    }

    pub const fn set_region(&mut self, region: KeyboardRegion) {
        self.region = region;
    }

    pub const fn set_favorites_cursor(&mut self, index: Option<usize>) {
        self.favorites_cursor = index;
    }

    pub const fn hide(&mut self) {
        self.visible = false;
    }

    pub const fn clear_content_cursor(&mut self) {
        self.content_cursor = None;
    }

    pub fn focus_region(&mut self, region: KeyboardRegion, layout: RegionLayout) -> Option<usize> {
        self.region = region;
        self.visible = true;
        match region {
            KeyboardRegion::Sidebar => {
                let target = layout
                    .sidebar_count
                    .checked_sub(1)
                    .map(|last| self.sidebar_cursor.unwrap_or(0).min(last));
                self.sidebar_cursor = target;
                target
            }
            KeyboardRegion::Content => {
                if matches!(layout.content, ContentLayout::Detail) {
                    return None;
                }
                let target = layout
                    .content
                    .item_count()
                    .checked_sub(1)
                    .map(|last| self.content_cursor.unwrap_or(0).min(last));
                self.content_cursor = target;
                target
            }
            KeyboardRegion::Favorites => {
                let target = layout
                    .favorites_count
                    .checked_sub(1)
                    .map(|last| self.favorites_cursor.unwrap_or(0).min(last));
                self.favorites_cursor = target;
                target
            }
        }
    }

    /// Moves cursor vertically (`down = true` moves down, `false` moves up).
    /// In a grid, moves by `columns` (one visual row) clamped to valid items.
    pub fn move_vertical(&mut self, down: bool, layout: RegionLayout) -> Option<usize> {
        self.visible = true;
        match self.region {
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor =
                    step_linear(self.sidebar_cursor, layout.sidebar_count, 1, down);
                self.sidebar_cursor
            }
            KeyboardRegion::Favorites => {
                self.favorites_cursor =
                    step_linear(self.favorites_cursor, layout.favorites_count, 1, down);
                self.favorites_cursor
            }
            KeyboardRegion::Content => match layout.content {
                ContentLayout::Detail => None,
                ContentLayout::List { count } => {
                    self.content_cursor = step_linear(self.content_cursor, count, 1, down);
                    self.content_cursor
                }
                ContentLayout::Grid { count, columns } => {
                    let step = columns.max(1);
                    self.content_cursor = step_linear(self.content_cursor, count, step, down);
                    self.content_cursor
                }
            },
        }
    }

    /// Moves cursor horizontally (`right = true` moves right, `false` moves left) in grids.
    pub fn move_horizontal(&mut self, right: bool, layout: RegionLayout) -> Option<usize> {
        if self.region != KeyboardRegion::Content {
            return None;
        }
        match layout.content {
            ContentLayout::Grid { count, .. } => {
                self.visible = true;
                self.content_cursor = step_linear(self.content_cursor, count, 1, right);
                self.content_cursor
            }
            ContentLayout::List { .. } | ContentLayout::Detail => None,
        }
    }

    /// Moves cursor by `page_rows` rows (`down = true` moves down, `false` moves up).
    pub fn move_by_page(
        &mut self,
        down: bool,
        page_rows: usize,
        layout: RegionLayout,
    ) -> Option<usize> {
        self.visible = true;
        let rows = page_rows.max(1);
        match self.region {
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor =
                    step_linear(self.sidebar_cursor, layout.sidebar_count, rows, down);
                self.sidebar_cursor
            }
            KeyboardRegion::Favorites => {
                self.favorites_cursor =
                    step_linear(self.favorites_cursor, layout.favorites_count, rows, down);
                self.favorites_cursor
            }
            KeyboardRegion::Content => match layout.content {
                ContentLayout::Detail => None,
                ContentLayout::List { count } => {
                    self.content_cursor = step_linear(self.content_cursor, count, rows, down);
                    self.content_cursor
                }
                ContentLayout::Grid { count, columns } => {
                    let step = rows.saturating_mul(columns.max(1));
                    self.content_cursor = step_linear(self.content_cursor, count, step, down);
                    self.content_cursor
                }
            },
        }
    }

    /// Jumps cursor to the first (`end = false`) or last (`end = true`) item in the active region.
    pub fn move_to_edge(&mut self, end: bool, layout: RegionLayout) -> Option<usize> {
        self.visible = true;
        let edge_for = |count: usize| {
            let last = count.checked_sub(1)?;
            Some(if end { last } else { 0 })
        };
        match self.region {
            KeyboardRegion::Sidebar => {
                self.sidebar_cursor = edge_for(layout.sidebar_count);
                self.sidebar_cursor
            }
            KeyboardRegion::Favorites => {
                self.favorites_cursor = edge_for(layout.favorites_count);
                self.favorites_cursor
            }
            KeyboardRegion::Content => match layout.content {
                ContentLayout::Detail => None,
                ContentLayout::List { count } | ContentLayout::Grid { count, .. } => {
                    self.content_cursor = edge_for(count);
                    self.content_cursor
                }
            },
        }
    }
}

#[must_use]
fn step_linear(current: Option<usize>, len: usize, step: usize, forward: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match current {
        Some(ix) if forward => ix.saturating_add(step).min(last),
        Some(ix) => ix.saturating_sub(step).min(last),
        None if forward => 0,
        None => last,
    })
}

/// Advances `current` to the next or previous index in `0..len` that satisfies `predicate`.
#[must_use]
pub fn step_matching_index(
    current: Option<usize>,
    len: usize,
    forward: bool,
    predicate: impl Fn(usize) -> bool,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        None => {
            if forward {
                (0..len).find(|&ix| predicate(ix))
            } else {
                (0..len).rev().find(|&ix| predicate(ix))
            }
        }
        Some(ix) if forward => {
            let start = ix.saturating_add(1).min(len);
            (start..len).find(|&pos| predicate(pos)).or_else(|| {
                (0..=ix.min(len.saturating_sub(1)))
                    .rev()
                    .find(|&pos| predicate(pos))
            })
        }
        Some(ix) => {
            let end = ix.min(len);
            (0..end)
                .rev()
                .find(|&pos| predicate(pos))
                .or_else(|| (end..len).find(|&pos| predicate(pos)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_navigation_moves_in_2d_and_clamps_to_bounds() {
        let mut nav = KeyboardNavigation::default();
        let layout = RegionLayout {
            sidebar_count: 8,
            content: ContentLayout::Grid {
                count: 14,
                columns: 6,
            },
            favorites_count: 5,
        };

        assert_eq!(nav.focus_region(KeyboardRegion::Content, layout), Some(0));
        assert!(nav.is_focused(KeyboardRegion::Content, 0));

        assert_eq!(nav.move_horizontal(true, layout), Some(1));
        assert_eq!(nav.move_vertical(true, layout), Some(7));
        assert_eq!(nav.move_vertical(true, layout), Some(13));
        assert_eq!(nav.move_vertical(true, layout), Some(13));
        assert_eq!(nav.move_vertical(false, layout), Some(7));
        assert_eq!(nav.move_horizontal(false, layout), Some(6));
        assert_eq!(nav.move_to_edge(true, layout), Some(13));
        assert_eq!(nav.move_to_edge(false, layout), Some(0));
    }

    #[test]
    fn switching_regions_preserves_independent_cursors_and_hides_cleanly() {
        let mut nav = KeyboardNavigation::default();
        let layout = RegionLayout {
            sidebar_count: 6,
            content: ContentLayout::List { count: 10 },
            favorites_count: 4,
        };

        assert_eq!(nav.focus_region(KeyboardRegion::Sidebar, layout), Some(0));
        assert_eq!(nav.move_vertical(true, layout), Some(1));
        assert_eq!(nav.focus_region(KeyboardRegion::Favorites, layout), Some(0));
        assert_eq!(nav.move_vertical(true, layout), Some(1));
        assert!(nav.is_focused(KeyboardRegion::Favorites, 1));
        assert!(!nav.is_focused(KeyboardRegion::Sidebar, 1));

        // Returning to Sidebar restores its previous cursor
        assert_eq!(nav.focus_region(KeyboardRegion::Sidebar, layout), Some(1));

        nav.hide();
        assert!(!nav.is_visible());
        assert!(!nav.is_focused(KeyboardRegion::Sidebar, 1));
    }

    #[test]
    fn step_matching_index_skips_non_tag_headers_and_spacers() {
        // Indices: 0=Header, 1=Tag, 2=Spacer, 3=Header, 4=Tag, 5=Tag
        let is_tag = |i: usize| matches!(i, 1 | 4 | 5);
        assert_eq!(step_matching_index(None, 6, true, is_tag), Some(1));
        assert_eq!(step_matching_index(Some(1), 6, true, is_tag), Some(4));
        assert_eq!(step_matching_index(Some(4), 6, true, is_tag), Some(5));
        assert_eq!(step_matching_index(Some(5), 6, true, is_tag), Some(5));
        assert_eq!(step_matching_index(Some(4), 6, false, is_tag), Some(1));
        assert_eq!(step_matching_index(Some(1), 6, false, is_tag), Some(1));
    }
}
