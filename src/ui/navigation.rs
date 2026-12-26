//! Bounded back/forward [`NavigationHistory`] ring buffer (`WaveCloud` pattern)
//! and top-level [`Page`] routing definitions.
use std::collections::VecDeque;
use std::sync::Arc;

use gpui_kit::assets::IconName;

use crate::ui::pages::illust_detail::ContextIllustItem;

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
    pub detail_context: Arc<[ContextIllustItem]>,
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
