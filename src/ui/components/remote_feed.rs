//! Shared paginated remote illustration feed state and automatic OAuth refresh loader
//! powering Home (Discovery), Rankings, and Following Feed.
use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use gpui_kit::{Context, ListAlignment, ListOffset, ListState, Task, Window, px};

use crate::auth::{StoredSession, save_session};
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, FollowRestrict, PixivClient, PixivIllust,
    RankingMode,
};
use crate::ui::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count, sync_list_rows};
use crate::ui::{Generation, WorkspaceView};

/// Paginated list state for any remote 6-wide Pixiv illustration grid.
pub struct RemoteFeedState {
    pub illusts: Arc<[PixivIllust]>,
    pub next_url: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub loaded_once: bool,
    pub error: Option<String>,
    pub generation: Generation,
    pub task: Option<Task<()>>,
    pub scroll: ListState,
    pub synced_rows: usize,
    pub last_tile_px: f32,
}

impl Default for RemoteFeedState {
    fn default() -> Self {
        Self {
            illusts: Arc::from([]),
            next_url: None,
            loading: false,
            loading_more: false,
            loaded_once: false,
            error: None,
            generation: Generation::default(),
            task: None,
            scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_rows: 0,
            last_tile_px: 150.0,
        }
    }
}

impl RemoteFeedState {
    pub fn sync_list(&mut self, available_width: f32) {
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.illusts.len());
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;
        sync_list_rows(
            &self.scroll,
            1,
            &mut self.synced_rows,
            row_count,
            tile_changed,
        );
        if tile_changed {
            self.last_tile_px = tile_px;
        }
    }

    pub fn reset_for_reload(&mut self) -> Generation {
        self.illusts = Arc::from([]);
        self.next_url = None;
        self.loading = true;
        self.loading_more = false;
        self.error = None;
        sync_list_rows(&self.scroll, 1, &mut self.synced_rows, 0, false);
        self.scroll.scroll_to(ListOffset::default());
        self.generation.bump()
    }

    pub fn append_page(&mut self, page: BookmarkPage, replace: bool) {
        let mut combined: Vec<PixivIllust> = if replace {
            Vec::with_capacity(page.illusts.len())
        } else {
            self.illusts.to_vec()
        };
        let mut seen: HashSet<i64> = combined.iter().map(|i| i.id).collect();
        for illust in page.illusts {
            if seen.insert(illust.id) {
                combined.push(illust);
            }
        }
        self.illusts = Arc::from(combined);
        self.next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.loading = false;
        self.loading_more = false;
        self.loaded_once = true;
        self.error = None;
    }

    pub fn clear(&mut self) {
        self.task = None;
        self.generation.advance();
        self.illusts = Arc::from([]);
        self.next_url = None;
        self.loading = false;
        self.loading_more = false;
        self.loaded_once = false;
        self.error = None;
        sync_list_rows(&self.scroll, 1, &mut self.synced_rows, 0, false);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    Home,
    Rankings,
    Feed,
}

#[derive(Default)]
pub struct RemoteFeeds {
    pub home: RemoteFeedState,
    pub rankings: RemoteFeedState,
    pub ranking_mode: RankingMode,
    pub ranking_r18: bool,
    pub feed: RemoteFeedState,
    pub feed_restrict: FollowRestrict,
}

impl RemoteFeeds {
    pub const fn get(&self, kind: FeedKind) -> &RemoteFeedState {
        match kind {
            FeedKind::Home => &self.home,
            FeedKind::Rankings => &self.rankings,
            FeedKind::Feed => &self.feed,
        }
    }

    pub const fn get_mut(&mut self, kind: FeedKind) -> &mut RemoteFeedState {
        match kind {
            FeedKind::Home => &mut self.home,
            FeedKind::Rankings => &mut self.rankings,
            FeedKind::Feed => &mut self.feed,
        }
    }

    pub fn clear_all(&mut self) {
        self.home.clear();
        self.rankings.clear();
        self.feed.clear();
    }
}

/// Runs an authenticated Pixiv App API call, automatically refreshing the OAuth token once
/// if it is expiring or returns `Unauthorized`.
pub async fn fetch_with_session_refresh<T, F, Fut>(
    client: &PixivClient,
    mut session: AuthSession,
    mut request: F,
) -> (Result<T, ApiError>, Option<AuthSession>)
where
    F: FnMut(AccessToken) -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut refreshed: Option<AuthSession> = None;

    if session.needs_refresh() {
        let saved_cookie = session.php_session_id.clone();
        match client.refresh_session(&session.refresh_token).await {
            Ok(mut fresh) => {
                if fresh.php_session_id.is_none() {
                    fresh.php_session_id = saved_cookie;
                }
                session = fresh.clone();
                refreshed = Some(fresh);
            }
            Err(error) => return (Err(error), None),
        }
    }

    match request(session.access_token.clone()).await {
        Ok(value) => (Ok(value), refreshed),
        Err(ApiError::Unauthorized) if refreshed.is_none() => {
            let saved_cookie = session.php_session_id.clone();
            match client.refresh_session(&session.refresh_token).await {
                Ok(mut fresh) => {
                    if fresh.php_session_id.is_none() {
                        fresh.php_session_id = saved_cookie;
                    }
                    let res = request(fresh.access_token.clone()).await;
                    (res, Some(fresh))
                }
                Err(error) => (Err(error), None),
            }
        }
        Err(error) => (Err(error), refreshed),
    }
}

impl WorkspaceView {
    pub(in crate::ui) fn persist_refreshed_session(&mut self, fresh: AuthSession) {
        let stored = StoredSession {
            refresh_token: fresh.refresh_token.clone(),
            php_session_id: fresh.php_session_id.clone(),
            user: fresh.user.clone(),
        };
        let _ = save_session(&stored);
        self.auth.session = Some(fresh);
    }

    pub(in crate::ui) fn sync_remote_lists(&mut self, window: &Window) {
        let width = Self::central_available_width(window);
        self.feeds.home.sync_list(width);
        self.feeds.rankings.sync_list(width);
        self.feeds.feed.sync_list(width);
    }

    pub(in crate::ui) fn ensure_feed_loaded(&mut self, kind: FeedKind, cx: &mut Context<Self>) {
        let state = self.feeds.get(kind);
        if state.loaded_once || state.loading {
            return;
        }
        self.load_remote_feed(kind, false, cx);
    }

    pub(in crate::ui) fn load_remote_feed(
        &mut self,
        kind: FeedKind,
        load_more: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        let ranking_mode = self.feeds.ranking_mode;
        let feed_restrict = self.feeds.feed_restrict;
        let state = self.feeds.get_mut(kind);

        let (generation, next_url) = if load_more {
            if state.loading || state.loading_more {
                return;
            }
            let Some(cursor) = state.next_url.clone() else {
                return;
            };
            state.loading_more = true;
            (state.generation, Some(cursor))
        } else {
            (state.reset_for_reload(), None)
        };

        let client = self.client.clone();
        cx.notify();

        state.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let cursor = next_url.clone();
                let client = client.clone();
                async move {
                    match kind {
                        FeedKind::Home => {
                            client
                                .recommended_illusts_page(&token, cursor.as_deref())
                                .await
                        }
                        FeedKind::Rankings => {
                            client
                                .ranking_illusts_page(&token, ranking_mode, None, cursor.as_deref())
                                .await
                        }
                        FeedKind::Feed => {
                            client
                                .follow_illusts_page(&token, feed_restrict, cursor.as_deref())
                                .await
                        }
                    }
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                let state = this.feeds.get_mut(kind);
                if state.generation != generation {
                    return;
                }
                match result {
                    Ok(page) => state.append_page(page, !load_more),
                    Err(error) if error.requires_reauth() => {
                        state.loading = false;
                        state.loading_more = false;
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        state.loading = false;
                        state.loading_more = false;
                        state.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn select_ranking_mode(&mut self, mode: RankingMode, cx: &mut Context<Self>) {
        if self.feeds.ranking_mode == mode && self.feeds.rankings.loaded_once {
            return;
        }
        self.feeds.ranking_mode = mode;
        self.load_remote_feed(FeedKind::Rankings, false, cx);
    }

    pub(in crate::ui) fn select_ranking_scope_and_mode(
        &mut self,
        r18: bool,
        mode: RankingMode,
        cx: &mut Context<Self>,
    ) {
        if self.feeds.ranking_r18 == r18
            && self.feeds.ranking_mode == mode
            && self.feeds.rankings.loaded_once
        {
            return;
        }
        self.feeds.ranking_r18 = r18;
        self.feeds.ranking_mode = mode;
        self.load_remote_feed(FeedKind::Rankings, false, cx);
    }

    pub(in crate::ui) fn select_ranking_r18(&mut self, r18: bool, cx: &mut Context<Self>) {
        if self.feeds.ranking_r18 == r18 {
            return;
        }
        self.feeds.ranking_r18 = r18;
        let default_mode = if r18 {
            RankingMode::DayR18
        } else {
            RankingMode::Day
        };
        self.feeds.ranking_mode = default_mode;
        self.load_remote_feed(FeedKind::Rankings, false, cx);
    }

    pub(in crate::ui) fn select_feed_restrict(
        &mut self,
        restrict: FollowRestrict,
        cx: &mut Context<Self>,
    ) {
        if self.feeds.feed_restrict == restrict && self.feeds.feed.loaded_once {
            return;
        }
        self.feeds.feed_restrict = restrict;
        self.load_remote_feed(FeedKind::Feed, false, cx);
    }
}
