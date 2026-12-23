//! Illustration Detail page state, parallel metadata/works/comments loaders, and Like action.
mod comments;
mod lightbox;
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{Context, ListAlignment, ListOffset, ListState, Task, Window, px};

use self::lightbox::LightboxState;
use self::view::DETAIL_RIGHT_PANEL_PX;
use crate::pixiv::{
    ArtistNeighbors, BookmarkPage, CommentsPage, IllustComment, PixivIllust, UserWorkType,
    extract_illust_page_urls, select_artist_neighbors,
};
use crate::ui::components::remote_feed::fetch_with_session_refresh;
use crate::ui::pages::search::LoadStatus;
use crate::ui::{Generation, WorkspaceView};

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

pub struct IllustDetailState {
    pub illust_id: Option<i64>,
    pub illust: Option<PixivIllust>,
    pub page_urls: Arc<[String]>,
    pub neighbors: ArtistNeighbors,
    pub comments: Arc<[IllustComment]>,
    pub comments_next_url: Option<String>,
    pub comments_status: LoadStatus,
    pub related: Arc<[PixivIllust]>,
    pub related_next_url: Option<String>,
    pub related_status: LoadStatus,
    pub right_mode: DetailRightPaneMode,
    pub liked_ids: HashSet<i64>,
    pub like_status: LikeStatus,
    pub detail_status: LoadStatus,
    pub error: Option<String>,
    pub generation: Generation,
    pub comments_generation: Generation,
    pub related_generation: Generation,
    pub detail_task: Option<Task<()>>,
    pub works_task: Option<Task<()>>,
    pub comments_task: Option<Task<()>>,
    pub related_task: Option<Task<()>>,
    pub like_task: Option<Task<()>>,
    pub images_scroll: ListState,
    pub synced_image_count: usize,
    pub last_viewer_width: f32,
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
            neighbors: ArtistNeighbors::default(),
            comments: Arc::from([]),
            comments_next_url: None,
            comments_status: LoadStatus::Idle,
            related: Arc::from([]),
            related_next_url: None,
            related_status: LoadStatus::Idle,
            right_mode: DetailRightPaneMode::Metadata,
            liked_ids: HashSet::new(),
            like_status: LikeStatus::Idle,
            detail_status: LoadStatus::Idle,
            error: None,
            generation: Generation::default(),
            comments_generation: Generation::default(),
            related_generation: Generation::default(),
            detail_task: None,
            works_task: None,
            comments_task: None,
            related_task: None,
            like_task: None,
            images_scroll: ListState::new(0, ListAlignment::Top, px(500.)),
            synced_image_count: 0,
            last_viewer_width: 560.0,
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
        if img_count != self.synced_image_count || width_changed {
            self.images_scroll
                .splice(0..self.synced_image_count, img_count);
            self.synced_image_count = img_count;
            self.last_viewer_width = clamped_width;
        }

        let comment_count = self.comments.len();
        if comment_count != self.synced_comment_count {
            self.comments_scroll
                .splice(0..self.synced_comment_count, comment_count);
            self.synced_comment_count = comment_count;
        }
    }

    pub fn clear(&mut self) {
        self.detail_task = None;
        self.works_task = None;
        self.comments_task = None;
        self.related_task = None;
        self.like_task = None;
        self.generation.advance();
        self.comments_generation.advance();
        self.related_generation.advance();
        self.illust_id = None;
        self.illust = None;
        self.page_urls = Arc::from([]);
        self.neighbors = ArtistNeighbors::default();
        self.comments = Arc::from([]);
        self.comments_next_url = None;
        self.comments_status = LoadStatus::Idle;
        self.related = Arc::from([]);
        self.related_next_url = None;
        self.related_status = LoadStatus::Idle;
        self.right_mode = DetailRightPaneMode::Metadata;
        self.like_status = LikeStatus::Idle;
        self.detail_status = LoadStatus::Idle;
        self.error = None;
        self.lightbox.close();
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

    pub(in crate::ui) fn load_illust_detail(&mut self, illust_id: i64, cx: &mut Context<Self>) {
        if self.detail.illust_id == Some(illust_id)
            && (self.detail.illust.is_some() || self.detail.detail_status.is_loading())
        {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        let generation = self.detail.generation.bump();
        let comments_gen = self.detail.comments_generation.bump();
        let related_gen = self.detail.related_generation.bump();
        self.detail.illust_id = Some(illust_id);
        self.detail.illust = None;
        self.detail.page_urls = Arc::from([]);
        self.detail.neighbors = ArtistNeighbors::default();
        self.detail.comments = Arc::from([]);
        self.detail.comments_next_url = None;
        self.detail.comments_status = LoadStatus::Loading;
        self.detail.related = Arc::from([]);
        self.detail.related_next_url = None;
        self.detail.related_status = LoadStatus::Loading;
        self.detail.right_mode = DetailRightPaneMode::Metadata;
        self.detail.detail_status = LoadStatus::Loading;
        self.detail.error = None;
        self.detail.lightbox.close();
        self.detail.images_scroll.scroll_to(ListOffset::default());
        self.detail.comments_scroll.scroll_to(ListOffset::default());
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
                        let artist_id = illust.user.id;
                        let work_type = if illust.illust_type == "manga" {
                            UserWorkType::Manga
                        } else {
                            UserWorkType::Illust
                        };
                        this.detail.page_urls = Arc::from(extract_illust_page_urls(&illust));
                        this.detail.illust = Some(illust);
                        this.detail.error = None;
                        this.load_detail_artist_neighbors(
                            artist_id, illust_id, work_type, generation, cx,
                        );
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

    fn load_detail_artist_neighbors(
        &mut self,
        artist_id: i64,
        current_id: i64,
        work_type: UserWorkType,
        generation: Generation,
        cx: &Context<Self>,
    ) {
        const MAX_NEIGHBOR_PAGES: usize = 5;

        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let client = self.client.clone();
        self.detail.works_task = Some(cx.spawn(async move |this, cx| {
            let mut active_session = session;
            let mut refreshed_session = None;
            let mut collected: Vec<PixivIllust> = Vec::new();
            let mut next_url: Option<String> = None;

            for _ in 0..MAX_NEIGHBOR_PAGES {
                let cursor = next_url.clone();
                let (result, refreshed) =
                    fetch_with_session_refresh(&client, active_session.clone(), |token| {
                        let client = client.clone();
                        let cursor = cursor.clone();
                        async move {
                            client
                                .user_illusts_page(&token, artist_id, work_type, cursor.as_deref())
                                .await
                        }
                    })
                    .await;
                if let Some(fresh) = refreshed {
                    active_session = fresh.clone();
                    refreshed_session = Some(fresh);
                }
                let Ok(page) = result else {
                    break;
                };
                collected.extend(page.illusts);
                next_url = page.next_url.filter(|u| !u.trim().is_empty());

                if let Some(pos) = collected.iter().position(|w| w.id == current_id)
                    && (pos.saturating_add(1) < collected.len() || next_url.is_none())
                {
                    break;
                }
                if next_url.is_none() {
                    break;
                }
            }

            let neighbors = select_artist_neighbors(&collected, current_id);
            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed_session {
                    this.persist_refreshed_session(fresh);
                }
                if this.detail.generation != generation {
                    return;
                }
                this.detail.neighbors = neighbors;
                cx.notify();
            });
        }));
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

    pub(super) fn like_current_illust(&mut self, cx: &mut Context<Self>) {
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
                        this.detail.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{DetailRightPaneMode, IllustDetailState};
    use crate::pixiv::{BookmarkPage, CommentsPage, IllustComment, PixivIllust, PixivUser};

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
