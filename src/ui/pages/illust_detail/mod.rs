//! Illustration Detail page GPUI entity: parallel metadata/comments/related loaders,
//! source-list neighbor navigation, Like/Save actions, and fullscreen lightbox state.
mod comments;
mod lightbox;
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::{
    Context, Entity, EventEmitter, FocusHandle, ListAlignment, ListOffset, ListState, Subscription,
    Task, px,
};

pub use self::lightbox::LightboxOverlayView;
use self::lightbox::LightboxState;
use crate::pixiv::{
    BookmarkPage, CommentsPage, IllustComment, PixivIllust, extract_illust_page_urls,
    save_pixiv_images_to_downloads,
};
use crate::ui::Generation;
use crate::ui::async_state::{AsyncSlot, PaginatedList};
use crate::ui::components::illust_card::CardActions;
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::events::{AppEvent, NavEvent};
use crate::ui::keyboard::ContentLayout;
use crate::ui::navigation::Page;
use crate::ui::projection::sync_list_rows;
use crate::ui::services::AppServices;

const DETAIL_RELATED_COLUMNS: usize = 2;

/// Lightweight artwork thumbnail entry captured from the source list where an illustration
/// was opened, powering instant zero-API-call Previous / Current / Next navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextIllustItem {
    pub id: i64,
    pub thumb_url: String,
}

impl ContextIllustItem {
    #[must_use]
    pub fn from_remote(illust: &PixivIllust) -> Self {
        let thumb_url = if illust.image_urls.square_medium.is_empty() {
            illust.image_urls.medium.clone()
        } else {
            illust.image_urls.square_medium.clone()
        };
        Self {
            id: illust.id,
            thumb_url,
        }
    }
}

/// Immediate `(previous, current, next)` neighbors within the active browse context list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IllustNeighbors {
    pub previous: Option<ContextIllustItem>,
    pub current: Option<ContextIllustItem>,
    pub next: Option<ContextIllustItem>,
}

/// Selects the immediate `(previous, current, next)` neighbors around `current_id`
/// in the source list where the user opened the illustration.
#[must_use]
pub fn select_list_neighbors(list: &[ContextIllustItem], current_id: i64) -> IllustNeighbors {
    let Some(pos) = list.iter().position(|item| item.id == current_id) else {
        return IllustNeighbors::default();
    };
    let previous = pos.checked_sub(1).and_then(|ix| list.get(ix)).cloned();
    let current = list.get(pos).cloned();
    let next = pos.checked_add(1).and_then(|ix| list.get(ix)).cloned();
    IllustNeighbors {
        previous,
        current,
        next,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailRightPaneMode {
    #[default]
    Metadata,
    Comments,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaveStatus {
    #[default]
    Idle,
    Saving,
    Saved(usize),
}

pub struct IllustDetailState {
    pub illust_id: Option<i64>,
    pub illust: Option<PixivIllust>,
    pub page_urls: Arc<[String]>,
    pub context_list: Arc<[ContextIllustItem]>,
    pub neighbors: IllustNeighbors,
    pub detail_req: AsyncSlot,
    pub comments: PaginatedList<IllustComment>,
    pub related: PaginatedList<PixivIllust>,
    pub right_mode: DetailRightPaneMode,
    pub liked_ids: HashSet<i64>,
    pub save_status: SaveStatus,
    pub like_tasks: HashMap<i64, Task<()>>,
    pub save_task: Option<Task<()>>,
    pub images_scroll: ListState,
    pub synced_image_count: usize,
    pub last_viewer_width: f32,
    pub lightbox: LightboxState,
}

impl Default for IllustDetailState {
    fn default() -> Self {
        Self {
            illust_id: None,
            illust: None,
            page_urls: Arc::from([]),
            context_list: Arc::from([]),
            neighbors: IllustNeighbors::default(),
            detail_req: AsyncSlot::default(),
            comments: PaginatedList::vertical_list(0, 240.0),
            related: PaginatedList::vertical_list(1, 360.0),
            right_mode: DetailRightPaneMode::Metadata,
            liked_ids: HashSet::new(),
            save_status: SaveStatus::Idle,
            like_tasks: HashMap::new(),
            save_task: None,
            images_scroll: ListState::new(0, ListAlignment::Top, px(500.)),
            synced_image_count: 0,
            last_viewer_width: 560.0,
            lightbox: LightboxState::default(),
        }
    }
}

impl IllustDetailState {
    pub const fn set_right_mode(&mut self, mode: DetailRightPaneMode) {
        self.right_mode = mode;
    }

    pub fn sync_lists(&mut self, viewer_width: f32) {
        let clamped_width = viewer_width.max(200.0);
        let img_count = self.page_urls.len();
        let width_changed = (clamped_width - self.last_viewer_width).abs() >= 1.0;
        sync_list_rows(
            &self.images_scroll,
            0,
            &mut self.synced_image_count,
            img_count,
            width_changed,
        );
        if width_changed {
            self.last_viewer_width = clamped_width;
        }

        let related_rows = self.related.items.len().div_ceil(DETAIL_RELATED_COLUMNS);
        self.related.sync_rows(related_rows);
        self.comments.sync_rows(self.comments.items.len());
    }

    pub fn reset_for_load(&mut self, illust_id: i64) -> (Generation, Generation, Generation) {
        let generation = self.detail_req.begin();
        let comments_gen = self.comments.reset_for_reload();
        let related_gen = self.related.reset_for_reload();
        self.illust_id = Some(illust_id);
        self.illust = None;
        self.page_urls = Arc::from([]);
        self.right_mode = DetailRightPaneMode::Metadata;
        self.save_status = SaveStatus::Idle;
        self.save_task = None;
        self.lightbox.close();
        sync_list_rows(
            &self.images_scroll,
            0,
            &mut self.synced_image_count,
            0,
            false,
        );
        self.images_scroll.scroll_to(ListOffset::default());
        (generation, comments_gen, related_gen)
    }

    pub fn clear(&mut self) {
        self.detail_req.clear();
        self.comments.clear();
        self.related.clear();
        self.liked_ids.clear();
        self.like_tasks.clear();
        self.save_task = None;
        self.illust_id = None;
        self.illust = None;
        self.page_urls = Arc::from([]);
        self.context_list = Arc::from([]);
        self.neighbors = IllustNeighbors::default();
        self.right_mode = DetailRightPaneMode::Metadata;
        self.save_status = SaveStatus::Idle;
        self.lightbox.close();
        sync_list_rows(
            &self.images_scroll,
            0,
            &mut self.synced_image_count,
            0,
            false,
        );
    }

    pub fn append_comments(&mut self, page: CommentsPage, load_more: bool) {
        self.comments
            .apply_page(page.comments, page.next_url, !load_more, |c| c.id);
    }

    pub fn begin_optimistic_like(&mut self, illust_id: i64) -> bool {
        if !self.liked_ids.insert(illust_id) {
            return false;
        }
        self.detail_req.error = None;
        true
    }

    pub fn rollback_optimistic_like(&mut self, illust_id: i64, error: String) {
        self.liked_ids.remove(&illust_id);
        if self.illust_id == Some(illust_id) {
            self.detail_req.error = Some(error);
        }
    }

    pub fn append_related(&mut self, page: BookmarkPage, load_more: bool) {
        let current_id = self.illust_id;
        let incoming: Vec<PixivIllust> = page
            .illusts
            .into_iter()
            .filter(|i| Some(i.id) != current_id)
            .collect();
        self.related
            .apply_page(incoming, page.next_url, !load_more, |i| i.id);
    }
}

/// Standalone GPUI entity managing the Illustration Detail page and fullscreen lightbox.
pub struct IllustDetailView {
    pub(super) services: Entity<AppServices>,
    pub(super) state: IllustDetailState,
    pub(super) lightbox_focus: FocusHandle,
    pub(super) focused_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavEvent> for IllustDetailView {}

impl IllustDetailView {
    pub(super) const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, illust_id, _, cx| {
            let context = this.related_context_for(illust_id);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: context,
            });
        },
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        favorite: |this, illust_id, _, cx| {
            this.emit_favorite_click(illust_id, cx);
        },
        edit: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked: false,
            });
        },
    };

    #[must_use]
    pub fn new(services: Entity<AppServices>, cx: &mut Context<Self>) -> Self {
        let services_sub = cx.subscribe(&services, Self::on_app_event);
        Self {
            services,
            state: IllustDetailState::default(),
            lightbox_focus: cx.focus_handle(),
            focused_index: None,
            _subscriptions: vec![services_sub],
        }
    }

    fn on_app_event(
        &mut self,
        _services: Entity<AppServices>,
        event: &AppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            AppEvent::SessionSignedOut => {
                let was_open = self.state.lightbox.is_open();
                self.state.clear();
                self.focused_index = None;
                if was_open {
                    cx.emit(NavEvent::LightboxChanged {
                        restore_shell_focus: false,
                    });
                }
                cx.notify();
            }
            AppEvent::BookmarkMutated {
                illust_id,
                bookmarked,
            } if self.set_bookmarked_flag(*illust_id, *bookmarked) => {
                cx.notify();
            }
            AppEvent::ArtistFollowMutated | AppEvent::IndexReloaded => {
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn set_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) -> bool {
        let detail_changed = if let Some(detail) = &mut self.state.illust
            && detail.id == illust_id
        {
            detail.is_bookmarked = bookmarked;
            true
        } else {
            false
        };
        let related_changed = self
            .state
            .related
            .set_bookmarked_flag(illust_id, bookmarked);
        detail_changed || related_changed
    }

    pub(super) fn emit_favorite_click(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        let cached = self.find_cached_illust(illust_id);
        let add_if_unbookmarked = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
        if add_if_unbookmarked {
            self.set_bookmarked_flag(illust_id, true);
            cx.notify();
        }
        cx.emit(NavEvent::OpenBookmarkEditor {
            illust_id,
            cached: cached.map(Box::new),
            add_if_unbookmarked,
        });
    }

    pub fn set_context_list(&mut self, list: Arc<[ContextIllustItem]>) {
        self.state.context_list = list;
    }

    #[must_use]
    pub fn context_list(&self) -> Arc<[ContextIllustItem]> {
        self.state.context_list.clone()
    }

    #[must_use]
    pub fn contains_in_context(&self, illust_id: i64) -> bool {
        self.state.context_list.iter().any(|i| i.id == illust_id)
    }

    #[must_use]
    pub fn related_context_for(&self, illust_id: i64) -> Option<Arc<[ContextIllustItem]>> {
        if self.state.related.items.iter().any(|i| i.id == illust_id) {
            Some(Arc::from(
                self.state
                    .related
                    .items
                    .iter()
                    .map(ContextIllustItem::from_remote)
                    .collect::<Vec<_>>(),
            ))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn is_lightbox_open(&self) -> bool {
        self.state.lightbox.is_open()
    }

    #[must_use]
    pub const fn current_illust(&self) -> Option<&PixivIllust> {
        self.state.illust.as_ref()
    }

    #[must_use]
    pub fn neighbor_id(&self, forward: bool) -> Option<i64> {
        if forward {
            self.state.neighbors.next.as_ref().map(|item| item.id)
        } else {
            self.state.neighbors.previous.as_ref().map(|item| item.id)
        }
    }

    #[must_use]
    pub fn content_layout(&self) -> ContentLayout {
        match self.state.right_mode {
            DetailRightPaneMode::Metadata => ContentLayout::Grid {
                count: self.state.related.items.len(),
                columns: DETAIL_RELATED_COLUMNS,
            },
            DetailRightPaneMode::Comments => ContentLayout::Detail,
        }
    }

    pub fn set_focused_index(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_index != index {
            self.focused_index = index;
            cx.notify();
        }
    }

    pub fn reveal_related_index(&self, index: usize) {
        if self.state.right_mode == DetailRightPaneMode::Metadata {
            let row = index / DETAIL_RELATED_COLUMNS;
            self.state
                .related
                .scroll
                .scroll_to_reveal_item(row.saturating_add(1));
        }
    }

    pub fn scroll_images_by(&self, delta_px: f32) {
        let current = self.state.images_scroll.logical_scroll_top();
        let current_px: f32 = current.offset_in_item.into();
        if delta_px < 0.0 && current_px <= 0.0 {
            if let Some(prev_item) = current.item_ix.checked_sub(1) {
                self.state.images_scroll.scroll_to_reveal_item(prev_item);
            }
            return;
        }
        let next_offset = px((current_px + delta_px).max(0.0));
        self.state.images_scroll.scroll_to(ListOffset {
            item_ix: current.item_ix,
            offset_in_item: next_offset,
        });
    }

    #[must_use]
    pub fn related_at(&self, index: usize) -> Option<&PixivIllust> {
        if self.state.right_mode == DetailRightPaneMode::Metadata {
            self.state.related.items.get(index)
        } else {
            None
        }
    }

    #[must_use]
    pub fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        if let Some(detail) = &self.state.illust
            && detail.id == illust_id
        {
            return Some(detail.clone());
        }
        self.state
            .related
            .items
            .iter()
            .find(|i| i.id == illust_id)
            .cloned()
    }

    pub(super) fn set_right_mode(&mut self, mode: DetailRightPaneMode, cx: &mut Context<Self>) {
        if self.state.right_mode != mode {
            self.state.set_right_mode(mode);
            cx.notify();
        }
    }

    pub fn load_illust(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        self.state.neighbors = select_list_neighbors(&self.state.context_list, illust_id);
        if self.state.illust_id == Some(illust_id)
            && (self.state.illust.is_some() || self.state.detail_req.is_loading())
        {
            return;
        }
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };

        let (generation, comments_gen, related_gen) = self.state.reset_for_load(illust_id);
        cx.notify();

        let session_for_comments = session.clone();
        let session_for_related = session.clone();
        self.state.detail_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.illust_detail(&token, illust_id).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.detail_req.is_current(generation) {
                    return;
                }
                match result {
                    Ok(illust) => {
                        this.state.page_urls = Arc::from(extract_illust_page_urls(&illust));
                        this.state.illust = Some(illust);
                        this.state.detail_req.finish_ok();
                    }
                    Err(error) if error.requires_reauth() => {
                        this.state.detail_req.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        this.state.detail_req.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));

        self.spawn_comments_fetch(session_for_comments, illust_id, None, comments_gen, false, cx);
        self.spawn_related_fetch(session_for_related, illust_id, None, related_gen, false, cx);
    }

    pub(super) fn load_more_comments(&mut self, cx: &mut Context<Self>) {
        let Some(illust_id) = self.state.illust_id else {
            return;
        };
        let Some(session) = self.services.read(cx).session_cloned() else {
            return;
        };
        let Some((comments_gen, next_url)) = self.state.comments.begin_load_more() else {
            return;
        };
        cx.notify();
        self.spawn_comments_fetch(session, illust_id, Some(next_url), comments_gen, true, cx);
    }

    fn spawn_comments_fetch(
        &mut self,
        session: crate::pixiv::AuthSession,
        illust_id: i64,
        next_url: Option<String>,
        comments_gen: Generation,
        load_more: bool,
        cx: &Context<Self>,
    ) {
        let client = self.services.read(cx).client.clone();
        self.state.comments.request.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cursor = next_url.clone();
                async move {
                    client
                        .illust_comments_page(&token, illust_id, cursor.as_deref())
                        .await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.comments.request.is_current(comments_gen) {
                    return;
                }
                match result {
                    Ok(page) => this.state.append_comments(page, load_more),
                    Err(_) => this.state.comments.request.finish_ok(),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn load_more_related(&mut self, cx: &mut Context<Self>) {
        let Some(illust_id) = self.state.illust_id else {
            return;
        };
        let Some(session) = self.services.read(cx).session_cloned() else {
            return;
        };
        let Some((related_gen, next_url)) = self.state.related.begin_load_more() else {
            return;
        };
        cx.notify();
        self.spawn_related_fetch(session, illust_id, Some(next_url), related_gen, true, cx);
    }

    fn spawn_related_fetch(
        &mut self,
        session: crate::pixiv::AuthSession,
        illust_id: i64,
        next_url: Option<String>,
        related_gen: Generation,
        load_more: bool,
        cx: &Context<Self>,
    ) {
        let client = self.services.read(cx).client.clone();
        self.state.related.request.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cursor = next_url.clone();
                async move {
                    client
                        .illust_related_page(&token, illust_id, cursor.as_deref())
                        .await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.related.request.is_current(related_gen) {
                    return;
                }
                match result {
                    Ok(page) => this.state.append_related(page, load_more),
                    Err(_) => this.state.related.request.finish_ok(),
                }
                cx.notify();
            });
        }));
    }

    /// Optimistically marks the current illustration as liked and rolls back if the request fails.
    pub fn like_current(&mut self, cx: &mut Context<Self>) {
        let Some(illust_id) = self.state.illust_id else {
            return;
        };
        if self.state.liked_ids.contains(&illust_id) {
            return;
        }
        let (cookie, client) = {
            let services = self.services.read(cx);
            let Some(cookie) = services
                .session()
                .and_then(|s| s.php_session_id.clone())
            else {
                return;
            };
            (cookie, services.client.clone())
        };
        if !self.state.begin_optimistic_like(illust_id) {
            return;
        }
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let result = client.like_illust(&cookie, illust_id).await;
            let _ = this.update(cx, |this, cx| {
                this.state.like_tasks.remove(&illust_id);
                if let Err(error) = result {
                    eprintln!("[pixiview][like] illust={illust_id} failed: {error}");
                    this.state
                        .rollback_optimistic_like(illust_id, error.to_string());
                    cx.notify();
                }
            });
        });
        self.state.like_tasks.insert(illust_id, task);
    }

    pub fn save_current(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state.save_status, SaveStatus::Idle) {
            return;
        }
        let Some(illust_id) = self.state.illust_id else {
            return;
        };
        let urls: Vec<String> = self.state.page_urls.iter().cloned().collect();
        if urls.is_empty() {
            return;
        }
        let generation = self.state.detail_req.generation;
        self.state.save_status = SaveStatus::Saving;
        self.state.detail_req.error = None;
        cx.notify();

        self.state.save_task = Some(cx.spawn(async move |this, cx| {
            let result = save_pixiv_images_to_downloads(urls, illust_id).await;
            let _ = this.update(cx, |this, cx| {
                if !this.state.detail_req.is_current(generation) {
                    return;
                }
                match result {
                    Ok(count) => {
                        this.state.save_status = SaveStatus::Saved(count);
                    }
                    Err(error) => {
                        this.state.save_status = SaveStatus::Idle;
                        this.state.detail_req.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextIllustItem, DetailRightPaneMode, IllustDetailState, select_list_neighbors};
    use crate::pixiv::{BookmarkPage, CommentsPage, IllustComment, PixivIllust, PixivUser};

    #[test]
    fn selects_list_neighbors_across_boundaries() {
        let items = vec![
            ContextIllustItem {
                id: 100,
                thumb_url: "https://i.pximg.net/100.jpg".to_owned(),
            },
            ContextIllustItem {
                id: 200,
                thumb_url: "https://i.pximg.net/200.jpg".to_owned(),
            },
            ContextIllustItem {
                id: 300,
                thumb_url: "https://i.pximg.net/300.jpg".to_owned(),
            },
        ];

        let first = select_list_neighbors(&items, 100);
        assert!(first.previous.is_none());
        assert_eq!(first.current.map(|i| i.id), Some(100));
        assert_eq!(first.next.map(|i| i.id), Some(200));

        let mid = select_list_neighbors(&items, 200);
        assert_eq!(mid.previous.map(|i| i.id), Some(100));
        assert_eq!(mid.current.map(|i| i.id), Some(200));
        assert_eq!(mid.next.map(|i| i.id), Some(300));

        let last = select_list_neighbors(&items, 300);
        assert_eq!(last.previous.map(|i| i.id), Some(200));
        assert_eq!(last.current.map(|i| i.id), Some(300));
        assert!(last.next.is_none());

        let missing = select_list_neighbors(&items, 999);
        assert!(missing.previous.is_none());
        assert!(missing.current.is_none());
        assert!(missing.next.is_none());
    }

    fn sample_illust(id: i64) -> PixivIllust {
        PixivIllust {
            id,
            title: format!("Illust {id}"),
            illust_type: "illust".to_owned(),
            caption: String::new(),
            create_date: String::new(),
            page_count: 1,
            width: 800,
            height: 800,
            sanity_level: 2,
            total_view: 100,
            total_bookmarks: 10,
            visible: true,
            x_restrict: 0,
            illust_ai_type: 1,
            is_bookmarked: false,
            image_urls: crate::pixiv::PixivImageUrls::default(),
            meta_single_page: crate::pixiv::PixivMetaSinglePage::default(),
            meta_pages: Vec::new(),
            tools: Vec::new(),
            tags: Vec::new(),
            user: PixivUser::default(),
        }
    }

    #[test]
    fn append_related_deduplicates_and_excludes_current_illust() {
        let mut state = IllustDetailState {
            illust_id: Some(10),
            ..IllustDetailState::default()
        };
        state.append_related(
            BookmarkPage {
                illusts: vec![sample_illust(10), sample_illust(20), sample_illust(30)],
                next_url: Some("https://app-api.pixiv.net/v2/illust/related?offset=30".to_owned()),
            },
            false,
        );
        let ids: Vec<i64> = state.related.items.iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![20, 30]);
        assert!(state.related.has_next_page());

        state.append_related(
            BookmarkPage {
                illusts: vec![sample_illust(30), sample_illust(40)],
                next_url: None,
            },
            true,
        );
        let ids: Vec<i64> = state.related.items.iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![20, 30, 40]);
        assert!(!state.related.has_next_page());
    }

    #[test]
    fn toggling_metadata_and_comments_mode_preserves_state() {
        let mut state = IllustDetailState {
            illust_id: Some(42),
            ..IllustDetailState::default()
        };
        state.append_comments(
            CommentsPage {
                comments: vec![IllustComment {
                    id: 1,
                    comment: "Nice!".to_owned(),
                    date: "2025-05-01".to_owned(),
                    user: PixivUser::default(),
                    stamp: None,
                }],
                next_url: Some("https://app-api.pixiv.net/v3/illust/comments?offset=30".to_owned()),
            },
            false,
        );

        assert_eq!(state.right_mode, DetailRightPaneMode::Metadata);
        state.set_right_mode(DetailRightPaneMode::Comments);
        assert_eq!(state.right_mode, DetailRightPaneMode::Comments);
        assert_eq!(state.comments.items.len(), 1);
        assert!(state.comments.has_next_page());

        state.set_right_mode(DetailRightPaneMode::Metadata);
        assert_eq!(state.right_mode, DetailRightPaneMode::Metadata);
        assert_eq!(state.illust_id, Some(42));
        assert_eq!(state.comments.items.len(), 1);
    }

    #[test]
    fn optimistic_like_inserts_immediately_and_rolls_back_on_error() {
        let mut state = IllustDetailState {
            illust_id: Some(42),
            ..IllustDetailState::default()
        };
        assert!(state.begin_optimistic_like(42));
        assert!(state.liked_ids.contains(&42));
        assert!(!state.begin_optimistic_like(42));

        state.rollback_optimistic_like(42, "network error".to_owned());
        assert!(!state.liked_ids.contains(&42));
        assert_eq!(state.detail_req.error.as_deref(), Some("network error"));

        // Rollback after navigating to another artwork clears liked state without overwriting its error.
        assert!(state.begin_optimistic_like(42));
        state.illust_id = Some(99);
        state.detail_req.error = None;
        state.rollback_optimistic_like(42, "late failure".to_owned());
        assert!(!state.liked_ids.contains(&42));
        assert_eq!(state.detail_req.error, None);
    }
}
