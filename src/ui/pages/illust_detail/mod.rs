//! Illustration Detail page state, parallel metadata/comments/related loaders,
//! source-list neighbor navigation, and Like action.
mod comments;
mod lightbox;
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{Context, ListAlignment, ListOffset, ListState, Task, Window, px};

use self::lightbox::LightboxState;
use self::view::DETAIL_RIGHT_PANEL_PX;
use crate::pixiv::{
    BookmarkPage, CommentsPage, IllustComment, PixivIllust, UserPreview, extract_illust_page_urls,
    save_pixiv_images_to_downloads,
};
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::navigation::Page;
use crate::ui::pages::artist_profile::ArtistTab;
use crate::ui::pages::search::{LoadStatus, SearchTab};
use crate::ui::projection::sync_list_rows;
use crate::ui::{Generation, WorkspaceView};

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
pub enum LikeStatus {
    #[default]
    Idle,
    Sending,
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
    pub comments: Arc<[IllustComment]>,
    pub comments_next_url: Option<String>,
    pub comments_status: LoadStatus,
    pub related: Arc<[PixivIllust]>,
    pub related_next_url: Option<String>,
    pub related_status: LoadStatus,
    pub right_mode: DetailRightPaneMode,
    pub liked_ids: HashSet<i64>,
    pub like_status: LikeStatus,
    pub save_status: SaveStatus,
    pub detail_status: LoadStatus,
    pub error: Option<String>,
    pub generation: Generation,
    pub comments_generation: Generation,
    pub related_generation: Generation,
    pub detail_task: Option<Task<()>>,
    pub comments_task: Option<Task<()>>,
    pub related_task: Option<Task<()>>,
    pub like_task: Option<Task<()>>,
    pub save_task: Option<Task<()>>,
    pub images_scroll: ListState,
    pub synced_image_count: usize,
    pub last_viewer_width: f32,
    pub metadata_scroll: ListState,
    pub synced_related_rows: usize,
    pub comments_scroll: ListState,
    pub synced_comment_count: usize,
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
            comments: Arc::from([]),
            comments_next_url: None,
            comments_status: LoadStatus::Idle,
            related: Arc::from([]),
            related_next_url: None,
            related_status: LoadStatus::Idle,
            right_mode: DetailRightPaneMode::Metadata,
            liked_ids: HashSet::new(),
            like_status: LikeStatus::Idle,
            save_status: SaveStatus::Idle,
            detail_status: LoadStatus::Idle,
            error: None,
            generation: Generation::default(),
            comments_generation: Generation::default(),
            related_generation: Generation::default(),
            detail_task: None,
            comments_task: None,
            related_task: None,
            like_task: None,
            save_task: None,
            images_scroll: ListState::new(0, ListAlignment::Top, px(500.)),
            synced_image_count: 0,
            last_viewer_width: 560.0,
            metadata_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_related_rows: 0,
            comments_scroll: ListState::new(0, ListAlignment::Top, px(240.)),
            synced_comment_count: 0,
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

        let related_rows = self.related.len().div_ceil(2);
        sync_list_rows(
            &self.metadata_scroll,
            1,
            &mut self.synced_related_rows,
            related_rows,
            false,
        );

        let comment_count = self.comments.len();
        sync_list_rows(
            &self.comments_scroll,
            0,
            &mut self.synced_comment_count,
            comment_count,
            false,
        );
    }

    pub fn reset_for_load(&mut self, illust_id: i64) -> (Generation, Generation, Generation) {
        let generation = self.generation.bump();
        let comments_gen = self.comments_generation.bump();
        let related_gen = self.related_generation.bump();
        self.illust_id = Some(illust_id);
        self.illust = None;
        self.page_urls = Arc::from([]);
        self.comments = Arc::from([]);
        self.comments_next_url = None;
        self.comments_status = LoadStatus::Loading;
        self.related = Arc::from([]);
        self.related_next_url = None;
        self.related_status = LoadStatus::Loading;
        self.right_mode = DetailRightPaneMode::Metadata;
        self.save_status = SaveStatus::Idle;
        self.save_task = None;
        self.detail_status = LoadStatus::Loading;
        self.error = None;
        self.lightbox.close();
        sync_list_rows(
            &self.images_scroll,
            0,
            &mut self.synced_image_count,
            0,
            false,
        );
        sync_list_rows(
            &self.metadata_scroll,
            1,
            &mut self.synced_related_rows,
            0,
            false,
        );
        sync_list_rows(
            &self.comments_scroll,
            0,
            &mut self.synced_comment_count,
            0,
            false,
        );
        self.images_scroll.scroll_to(ListOffset::default());
        self.metadata_scroll.scroll_to(ListOffset::default());
        self.comments_scroll.scroll_to(ListOffset::default());
        (generation, comments_gen, related_gen)
    }

    pub fn clear(&mut self) {
        self.detail_task = None;
        self.comments_task = None;
        self.related_task = None;
        self.like_task = None;
        self.save_task = None;
        self.generation.advance();
        self.comments_generation.advance();
        self.related_generation.advance();
        self.illust_id = None;
        self.illust = None;
        self.page_urls = Arc::from([]);
        self.context_list = Arc::from([]);
        self.neighbors = IllustNeighbors::default();
        self.comments = Arc::from([]);
        self.comments_next_url = None;
        self.comments_status = LoadStatus::Idle;
        self.related = Arc::from([]);
        self.related_next_url = None;
        self.related_status = LoadStatus::Idle;
        self.right_mode = DetailRightPaneMode::Metadata;
        self.like_status = LikeStatus::Idle;
        self.save_status = SaveStatus::Idle;
        self.detail_status = LoadStatus::Idle;
        self.error = None;
        self.lightbox.close();
        sync_list_rows(
            &self.images_scroll,
            0,
            &mut self.synced_image_count,
            0,
            false,
        );
        sync_list_rows(
            &self.metadata_scroll,
            1,
            &mut self.synced_related_rows,
            0,
            false,
        );
        sync_list_rows(
            &self.comments_scroll,
            0,
            &mut self.synced_comment_count,
            0,
            false,
        );
    }

    pub fn append_comments(&mut self, page: CommentsPage, load_more: bool) {
        let mut combined: Vec<IllustComment> = if load_more {
            self.comments.to_vec()
        } else {
            Vec::with_capacity(page.comments.len())
        };
        let mut seen: HashSet<i64> = combined.iter().map(|c| c.id).collect();
        for comment in page.comments {
            if seen.insert(comment.id) {
                combined.push(comment);
            }
        }
        self.comments = Arc::from(combined);
        self.comments_next_url = page.next_url.filter(|u| !u.trim().is_empty());
    }

    pub fn append_related(&mut self, page: BookmarkPage, load_more: bool) {
        let mut combined: Vec<PixivIllust> = if load_more {
            self.related.to_vec()
        } else {
            Vec::with_capacity(page.illusts.len())
        };
        let mut seen: HashSet<i64> = combined.iter().map(|i| i.id).collect();
        if let Some(current_id) = self.illust_id {
            seen.insert(current_id);
        }
        for illust in page.illusts {
            if seen.insert(illust.id) {
                combined.push(illust);
            }
        }
        self.related = Arc::from(combined);
        self.related_next_url = page.next_url.filter(|u| !u.trim().is_empty());
    }
}

impl WorkspaceView {
    pub(in crate::ui) fn sync_detail_lists(&mut self, window: &Window) {
        let viewport = window.viewport_size();
        self.detail
            .lightbox
            .sync_viewport(f32::from(viewport.width), f32::from(viewport.height));
        let viewer_width =
            (Self::central_available_width(window) - DETAIL_RIGHT_PANEL_PX).max(200.0);
        self.detail.sync_lists(viewer_width);
    }

    pub(super) fn set_detail_right_mode(
        &mut self,
        mode: DetailRightPaneMode,
        cx: &mut Context<Self>,
    ) {
        if self.detail.right_mode != mode {
            self.detail.set_right_mode(mode);
            cx.notify();
        }
    }

    fn context_from_illusts(items: &[PixivIllust]) -> Arc<[ContextIllustItem]> {
        Arc::from(
            items
                .iter()
                .map(ContextIllustItem::from_remote)
                .collect::<Vec<_>>(),
        )
    }

    fn context_from_artist_previews(
        previews: &[UserPreview],
        illust_id: i64,
    ) -> Option<Arc<[ContextIllustItem]>> {
        previews
            .iter()
            .find(|p| p.illusts.iter().any(|i| i.id == illust_id))
            .map(|p| Self::context_from_illusts(&p.illusts))
    }

    fn capture_bookmarks_context(&self, illust_id: i64) -> Option<Arc<[ContextIllustItem]>> {
        let index = self.browse.index.as_ref()?;
        let indices = &self.browse.illust_indices;
        let pos = indices
            .iter()
            .position(|&idx| index.illust(idx).is_some_and(|c| c.id == illust_id))?;
        let start = pos.saturating_sub(500);
        let end = pos.saturating_add(501).min(indices.len());
        let slice = indices.get(start..end)?;
        let items: Vec<ContextIllustItem> = slice
            .iter()
            .filter_map(|&idx| {
                let card = index.illust(idx)?;
                Some(ContextIllustItem {
                    id: card.id,
                    thumb_url: card.square_medium_url.clone(),
                })
            })
            .collect();
        Some(Arc::from(items))
    }

    fn capture_detail_context_for_active_page(
        &self,
        illust_id: i64,
    ) -> Option<Arc<[ContextIllustItem]>> {
        match self.nav.page {
            Page::Bookmarks => self.capture_bookmarks_context(illust_id),
            Page::Home => Some(Self::context_from_illusts(&self.feeds.home.illusts)),
            Page::Rankings => Some(Self::context_from_illusts(&self.feeds.rankings.illusts)),
            Page::Feed => Some(Self::context_from_illusts(&self.feeds.feed.illusts)),
            Page::Search => match self.search.tab {
                SearchTab::Illustrations => {
                    if self.search.query.word.trim().is_empty() {
                        let trending_illusts: Vec<PixivIllust> = self
                            .search
                            .trending
                            .iter()
                            .map(|trend| trend.illust.clone())
                            .collect();
                        Some(Self::context_from_illusts(&trending_illusts))
                    } else {
                        Some(Self::context_from_illusts(&self.search.visible_illusts))
                    }
                }
                SearchTab::Users => {
                    Self::context_from_artist_previews(&self.search.users, illust_id)
                }
            },
            Page::Artist(_) => match self.artist.tab {
                ArtistTab::Similar => {
                    Self::context_from_artist_previews(&self.artist.similar, illust_id)
                }
                tab => self
                    .artist
                    .works_feed(tab)
                    .map(|feed| Self::context_from_illusts(&feed.illusts)),
            },
            Page::IllustDetail(_) => {
                if self.detail.related.iter().any(|i| i.id == illust_id) {
                    Some(Self::context_from_illusts(&self.detail.related))
                } else {
                    None
                }
            }
        }
    }

    /// Opens an illustration from the currently active browse list, capturing that list
    /// as the source for Previous / Current / Next navigation with zero extra API calls.
    pub(in crate::ui) fn open_illust_from_active_list(
        &mut self,
        illust_id: i64,
        cx: &mut Context<Self>,
    ) {
        let next_context = match self.capture_detail_context_for_active_page(illust_id) {
            Some(list) if list.iter().any(|item| item.id == illust_id) => Some(list),
            _ if self
                .detail
                .context_list
                .iter()
                .any(|item| item.id == illust_id) =>
            {
                None
            }
            _ => Some(Arc::from([])),
        };
        self.navigate_to_with_detail_context(Page::IllustDetail(illust_id), next_context, cx);
    }

    /// Steps to a Previous / Next neighbor while keeping the existing source context list.
    pub(in crate::ui) fn open_neighbor_illust(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        self.navigate_to(Page::IllustDetail(illust_id), cx);
    }

    pub(in crate::ui) fn load_illust_detail(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        self.detail.neighbors = select_list_neighbors(&self.detail.context_list, illust_id);
        if self.detail.illust_id == Some(illust_id)
            && (self.detail.illust.is_some() || self.detail.detail_status.is_loading())
        {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        let (generation, comments_gen, related_gen) = self.detail.reset_for_load(illust_id);
        cx.notify();

        let client = self.client.clone();
        let session_for_comments = session.clone();
        let session_for_related = session.clone();
        self.detail.detail_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.illust_detail(&token, illust_id).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.detail.generation != generation {
                    return;
                }
                this.detail.detail_status = LoadStatus::Idle;
                match result {
                    Ok(illust) => {
                        this.detail.page_urls = Arc::from(extract_illust_page_urls(&illust));
                        this.detail.illust = Some(illust);
                        this.detail.error = None;
                    }
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.detail.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));

        self.spawn_detail_comments_fetch(
            session_for_comments,
            illust_id,
            None,
            comments_gen,
            false,
            cx,
        );
        self.spawn_detail_related_fetch(
            session_for_related,
            illust_id,
            None,
            related_gen,
            false,
            cx,
        );
    }

    pub(super) fn load_more_detail_comments(&mut self, cx: &mut Context<Self>) {
        if !self.detail.comments_status.is_idle() {
            return;
        }
        let Some(illust_id) = self.detail.illust_id else {
            return;
        };
        let Some(next_url) = self.detail.comments_next_url.clone() else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let comments_gen = self.detail.comments_generation;
        self.detail.comments_status = LoadStatus::LoadingMore;
        cx.notify();
        self.spawn_detail_comments_fetch(
            session,
            illust_id,
            Some(next_url),
            comments_gen,
            true,
            cx,
        );
    }

    fn spawn_detail_comments_fetch(
        &mut self,
        session: crate::pixiv::AuthSession,
        illust_id: i64,
        next_url: Option<String>,
        comments_gen: Generation,
        load_more: bool,
        cx: &Context<Self>,
    ) {
        let client = self.client.clone();
        self.detail.comments_task = Some(cx.spawn(async move |this, cx| {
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
                    this.persist_refreshed_session(fresh);
                }
                if this.detail.comments_generation != comments_gen {
                    return;
                }
                this.detail.comments_status = LoadStatus::Idle;
                if let Ok(page) = result {
                    this.detail.append_comments(page, load_more);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn load_more_detail_related(&mut self, cx: &mut Context<Self>) {
        if !self.detail.related_status.is_idle() {
            return;
        }
        let Some(illust_id) = self.detail.illust_id else {
            return;
        };
        let Some(next_url) = self.detail.related_next_url.clone() else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let related_gen = self.detail.related_generation;
        self.detail.related_status = LoadStatus::LoadingMore;
        cx.notify();
        self.spawn_detail_related_fetch(session, illust_id, Some(next_url), related_gen, true, cx);
    }

    fn spawn_detail_related_fetch(
        &mut self,
        session: crate::pixiv::AuthSession,
        illust_id: i64,
        next_url: Option<String>,
        related_gen: Generation,
        load_more: bool,
        cx: &Context<Self>,
    ) {
        let client = self.client.clone();
        self.detail.related_task = Some(cx.spawn(async move |this, cx| {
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
                    this.persist_refreshed_session(fresh);
                }
                if this.detail.related_generation != related_gen {
                    return;
                }
                this.detail.related_status = LoadStatus::Idle;
                if let Ok(page) = result {
                    this.detail.append_related(page, load_more);
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn like_current_illust(&mut self, cx: &mut Context<Self>) {
        let Some(illust_id) = self.detail.illust_id else {
            return;
        };
        if self.detail.like_status == LikeStatus::Sending
            || self.detail.liked_ids.contains(&illust_id)
        {
            return;
        }
        let Some(cookie) = self
            .auth
            .session
            .as_ref()
            .and_then(|s| s.php_session_id.clone())
        else {
            return;
        };
        self.detail.like_status = LikeStatus::Sending;
        self.detail.error = None;
        let client = self.client.clone();
        cx.notify();

        self.detail.like_task = Some(cx.spawn(async move |this, cx| {
            let result = client.like_illust(&cookie, illust_id).await;
            let _ = this.update(cx, |this, cx| {
                this.detail.like_status = LikeStatus::Idle;
                match result {
                    Ok(()) => {
                        this.detail.liked_ids.insert(illust_id);
                    }
                    Err(error) => {
                        eprintln!("[pixiview][like] illust={illust_id} failed: {error}");
                        this.detail.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn save_current_illust(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.detail.save_status, SaveStatus::Idle) {
            return;
        }
        let Some(illust_id) = self.detail.illust_id else {
            return;
        };
        let urls: Vec<String> = self.detail.page_urls.iter().cloned().collect();
        if urls.is_empty() {
            return;
        }
        let generation = self.detail.generation;
        self.detail.save_status = SaveStatus::Saving;
        self.detail.error = None;
        cx.notify();

        self.detail.save_task = Some(cx.spawn(async move |this, cx| {
            let result = save_pixiv_images_to_downloads(urls, illust_id).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation {
                    return;
                }
                match result {
                    Ok(count) => {
                        this.detail.save_status = SaveStatus::Saved(count);
                    }
                    Err(error) => {
                        this.detail.save_status = SaveStatus::Idle;
                        this.detail.error = Some(error);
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
        let ids: Vec<i64> = state.related.iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![20, 30]);
        assert!(state.related_next_url.is_some());

        state.append_related(
            BookmarkPage {
                illusts: vec![sample_illust(30), sample_illust(40)],
                next_url: None,
            },
            true,
        );
        let ids: Vec<i64> = state.related.iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![20, 30, 40]);
        assert!(state.related_next_url.is_none());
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
        assert_eq!(state.comments.len(), 1);
        assert!(state.comments_next_url.is_some());

        state.set_right_mode(DetailRightPaneMode::Metadata);
        assert_eq!(state.right_mode, DetailRightPaneMode::Metadata);
        assert_eq!(state.illust_id, Some(42));
        assert_eq!(state.comments.len(), 1);
    }
}
