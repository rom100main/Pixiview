//! Shared event protocols decoupling [`super::services::AppServices`] and child page/panel
//! GPUI entities from [`super::WorkspaceView`].
use std::sync::Arc;

use crate::pixiv::PixivIllust;
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;

/// Application-wide state change events emitted by [`super::services::AppServices`].
#[derive(Clone, Debug)]
pub enum AppEvent {
    /// A Pixiv OAuth session was established (via login or startup restore).
    SessionAuthenticated,
    /// The user signed out and all account-scoped UI state should be cleared.
    SessionSignedOut,
    /// Auth UI state changed (restoring spinner, login webview, error banner, or token refresh).
    SessionUpdated,
    /// Background bookmark sync progress or completion changed.
    SyncUpdated,
    /// Fresh [`crate::db::BookmarkIndex`], ranked followed artists, and user tags were loaded.
    IndexReloaded,
    /// A bookmark was added, updated, or removed; pages should patch local `is_bookmarked` flags.
    BookmarkMutated { illust_id: i64, bookmarked: bool },
    /// An artist follow/unfollow mutation occurred (optimistic or reverted).
    ArtistFollowMutated,
}

/// Child-to-shell navigation and sidebar requests emitted by page/panel entities.
#[allow(dead_code)] // Consumed progressively by child page entities in Milestones 3–6.
#[derive(Clone, Debug)]
pub enum NavEvent {
    /// Navigate the central workspace pane to `page`, optionally replacing detail context list.
    OpenPage {
        page: Page,
        detail_context: Option<Arc<[ContextIllustItem]>>,
    },
    /// Open the Search page (`Illustrations` tab) for a clicked tag chip.
    OpenSearchTag(String),
    /// Open an illustration in the right-hand favorites editor.
    OpenBookmarkEditor {
        illust_id: i64,
        cached: Option<Box<PixivIllust>>,
        add_if_unbookmarked: bool,
    },
    /// Return keyboard focus to the workspace shell focus handle.
    FocusShellKeyboard,
}
