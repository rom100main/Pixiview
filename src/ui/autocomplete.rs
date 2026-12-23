//! Global top-bar tag autocomplete state and debounced fetcher.
use std::sync::Arc;
use std::time::Duration;

use crate::pixiv::PixivTag;
use crate::ui::async_state::AsyncSlot;

pub const AUTOCOMPLETE_DEBOUNCE: Duration = Duration::from_millis(200);
pub const AUTOCOMPLETE_MAX_VISIBLE: usize = 8;

/// Autocomplete suggestion popover state anchored to the top-bar search input.
#[derive(Default)]
pub struct AutocompleteState {
    pub items: Arc<[PixivTag]>,
    pub open: bool,
    pub index: Option<usize>,
    pub request: AsyncSlot,
}

impl AutocompleteState {
    pub fn step(&mut self, down: bool) -> Option<usize> {
        let visible = self.items.len().min(AUTOCOMPLETE_MAX_VISIBLE);
        let last = visible.checked_sub(1)?;
        let next = match self.index {
            None if down => 0,
            None => last,
            Some(ix) if down => {
                if ix >= last {
                    0
                } else {
                    ix.saturating_add(1)
                }
            }
            Some(ix) => ix.checked_sub(1).unwrap_or(last),
        };
        self.index = Some(next);
        Some(next)
    }

    pub const fn dismiss(&mut self) -> bool {
        let changed = self.open || self.index.is_some();
        self.open = false;
        self.index = None;
        changed
    }

    pub fn clear(&mut self) {
        self.request.clear();
        self.items = Arc::from([]);
        self.open = false;
        self.index = None;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{AUTOCOMPLETE_MAX_VISIBLE, AutocompleteState};
    use crate::pixiv::PixivTag;

    #[test]
    fn step_autocomplete_wraps_within_visible_suggestions() {
        let mut state = AutocompleteState::default();
        assert_eq!(state.step(true), None);

        let tags: Vec<PixivTag> = (0..12)
            .map(|i| PixivTag {
                name: format!("tag-{i}"),
                translated_name: None,
            })
            .collect();
        state.items = Arc::from(tags);

        assert_eq!(state.step(true), Some(0));
        assert_eq!(state.step(true), Some(1));
        assert_eq!(state.step(false), Some(0));
        assert_eq!(state.step(false), Some(AUTOCOMPLETE_MAX_VISIBLE - 1));
        assert_eq!(state.step(true), Some(0));
    }
}
