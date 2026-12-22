//! Bounded back/forward [`NavigationHistory`] ring buffer (`WaveCloud` pattern)
//! and top-level [`Page`] routing definitions.
use std::collections::VecDeque;

use gpui_kit::assets::IconName;

const DEFAULT_HISTORY_CAPACITY: usize = 40;

/// Primary application routes rendered in the central workspace pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Home,
    Rankings,
    Search,
    Feed,
    Bookmarks,
    IllustDetail(i64),
    Artist(i64),
}

impl Page {
    pub const SIDEBAR_NAV: &[(&'static str, IconName, Self)] = &[
        ("Home", IconName::Compass, Self::Home),
        ("Rankings", IconName::Trophy, Self::Rankings),
        ("Search", IconName::Search, Self::Search),
        ("Feed", IconName::Rss, Self::Feed),
        ("Bookmarks", IconName::Bookmark, Self::Bookmarks),
    ];
}

/// Snapshot pushed onto the back/forward stack whenever navigating between pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationSnapshot {
    pub page: Page,
    pub global_query: String,
}

/// Pure, bounded back/forward navigation stack.
#[derive(Clone, Debug)]
pub struct NavigationHistory<T> {
    back: VecDeque<T>,
    forward: VecDeque<T>,
    capacity: usize,
}

impl<T> Default for NavigationHistory<T> {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_HISTORY_CAPACITY)
    }
}

impl<T> NavigationHistory<T> {
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            back: VecDeque::with_capacity(cap),
            forward: VecDeque::with_capacity(cap),
            capacity: cap,
        }
    }

    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    #[cfg(test)]
    #[must_use]
    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    pub fn push(&mut self, snapshot: T) {
        self.forward.clear();
        if self.back.len() >= self.capacity {
            let _ = self.back.pop_front();
        }
        self.back.push_back(snapshot);
    }

    pub fn step_back(&mut self, current: T) -> Option<T> {
        let target = self.back.pop_back()?;
        if self.forward.len() >= self.capacity {
            let _ = self.forward.pop_front();
        }
        self.forward.push_back(current);
        Some(target)
    }

    pub fn step_forward(&mut self, current: T) -> Option<T> {
        let target = self.forward.pop_back()?;
        if self.back.len() >= self.capacity {
            let _ = self.back.pop_front();
        }
        self.back.push_back(current);
        Some(target)
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{NavigationHistory, NavigationSnapshot, Page};

    fn snap(page: Page, query: &str) -> NavigationSnapshot {
        NavigationSnapshot {
            page,
            global_query: query.to_owned(),
        }
    }

    #[test]
    fn ring_cap_and_back_forward_navigation_work_symmetrically() {
        let mut history = NavigationHistory::with_capacity(3);
        history.push(snap(Page::Home, ""));
        history.push(snap(Page::Rankings, ""));
        history.push(snap(Page::Feed, ""));
        history.push(snap(Page::Bookmarks, "")); // evicts Home

        assert_eq!(history.back_len(), 3);
        assert!(history.can_go_back());
        assert!(!history.can_go_forward());

        let current = snap(Page::Search, "scenery");
        let back1 = history.step_back(current.clone());
        assert_eq!(back1, Some(snap(Page::Bookmarks, "")));
        assert!(history.can_go_forward());

        let fwd = history.step_forward(snap(Page::Bookmarks, ""));
        assert_eq!(fwd, Some(current.clone()));
        assert!(!history.can_go_forward());

        // Pushing a new target clears the forward stack
        let _ = history.step_back(current);
        assert!(history.can_go_forward());
        history.push(snap(Page::Artist(42), ""));
        assert!(!history.can_go_forward());
        assert_eq!(
            history.step_back(snap(Page::IllustDetail(100), "")),
            Some(snap(Page::Artist(42), ""))
        );
    }
}
