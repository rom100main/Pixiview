//! Shared paginated remote illustration feed state and automatic OAuth refresh loader
//! powering Home (Discovery), Rankings, and Following Feed.
use std::future::Future;

use crate::pixiv::{
    AccessToken, ApiError, AuthSession, FollowRestrict, PixivClient, PixivIllust, RankingMode,
};
use crate::ui::async_state::PaginatedList;

/// Paginated list state for any remote 6-wide Pixiv illustration grid.
pub type RemoteFeedState = PaginatedList<PixivIllust>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeedKind {
    #[default]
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
    #[must_use]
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
        match client
            .refresh_session_singleflight(&session.access_token, &session.refresh_token)
            .await
        {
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
            match client
                .refresh_session_singleflight(&session.access_token, &session.refresh_token)
                .await
            {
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
