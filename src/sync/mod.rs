//! Hybrid Pixiv bookmark synchronization coordinator:
//! 1. App API (`/v1/user/bookmarks/illust`, `max_bookmark_id` cursor)
//!    for full artwork metadata, `total_bookmarks` (Popular sort), and English-translated illustration tags.
//! 2. Web Ajax (`/ajax/user/{id}/illusts/bookmarks`, `limit=100` with `PHPSESSID`)
//!    for inline user-added `bookmarkTags` across arbitrarily large bookmark collections.
mod order;
mod retry;
mod state;
mod streams;
#[cfg(test)]
#[allow(clippy::significant_drop_tightening, clippy::too_many_lines)]
mod tests;

use std::future::Future;
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use self::state::{
    FULL_SYNC_COMPLETED_KEY, WEB_TAGS_FULL_SYNC_COMPLETED_KEY, clear_bookmarks_resume_state,
    clear_web_tags_resume_state, ensure_owner_matches, resume_stream_done_key,
    resume_tags_done_key,
};
pub use self::streams::illust_to_upsert;
use self::streams::{sync_bookmark_metadata, sync_followed_artists, sync_user_bookmark_tags};
use crate::db::BookmarkStore;
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivClient,
    RefreshToken, UserPreviewsPage, WebBookmarkTagsPage, sleep_abortable,
};

/// Live events emitted by [`run_bookmark_sync`] to keep the UI synchronized.
#[derive(Clone, Debug)]
pub enum SyncProgress {
    Phase(String),
    Retrying {
        reason: String,
        attempt: usize,
        max_attempts: usize,
        retry_at: Instant,
    },
    BatchSaved {
        fetched: usize,
        new_count: usize,
        dirty: bool,
    },
    FollowedArtistsUpdated,
    SessionRefreshed(AuthSession),
    ReauthRequired(String),
    Completed {
        fetched: usize,
        new_count: usize,
    },
    Failed(String),
}

/// Tuning knobs for rate-limit backoff and incremental stopping behavior.
#[derive(Clone, Copy, Debug)]
pub struct SyncConfig {
    pub page_delay: Duration,
    pub stream_delay: Duration,
    pub base_rate_limit_backoff: Duration,
    pub max_rate_limit_retries: usize,
    pub duplicate_page_stop_threshold: usize,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            page_delay: Duration::from_millis(400),
            stream_delay: Duration::from_secs(1),
            base_rate_limit_backoff: Duration::from_secs(15),
            max_rate_limit_retries: 4,
            duplicate_page_stop_threshold: 3,
        }
    }
}

/// Narrow async Pixiv API seam used by [`run_bookmark_sync`] and unit tests.
pub trait BookmarkApi: Send + Sync {
    fn fetch_bookmarks_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send;

    fn fetch_web_bookmark_tags_page(
        &self,
        php_session_id: &PhpSessionId,
        user_id: i64,
        restrict: BookmarkRestrict,
        offset: usize,
        limit: usize,
    ) -> impl Future<Output = Result<WebBookmarkTagsPage, ApiError>> + Send;

    fn fetch_following_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<UserPreviewsPage, ApiError>> + Send;

    fn refresh_auth(
        &self,
        refresh_token: &RefreshToken,
    ) -> impl Future<Output = Result<AuthSession, ApiError>> + Send;
}

impl BookmarkApi for PixivClient {
    fn fetch_bookmarks_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send {
        self.bookmarks_page(access_token, user_id, restrict, next_url)
    }

    fn fetch_web_bookmark_tags_page(
        &self,
        php_session_id: &PhpSessionId,
        user_id: i64,
        restrict: BookmarkRestrict,
        offset: usize,
        limit: usize,
    ) -> impl Future<Output = Result<WebBookmarkTagsPage, ApiError>> + Send {
        self.web_bookmark_tags_page(php_session_id, user_id, restrict, offset, limit)
    }

    fn fetch_following_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<UserPreviewsPage, ApiError>> + Send {
        self.user_following_page(access_token, user_id, restrict, next_url)
    }

    fn refresh_auth(
        &self,
        refresh_token: &RefreshToken,
    ) -> impl Future<Output = Result<AuthSession, ApiError>> + Send {
        self.refresh_session(refresh_token)
    }
}

struct SyncTotals {
    fetched: usize,
    new_count: usize,
    page_delay: Duration,
}

struct SyncContext<'a, A: BookmarkApi> {
    api: &'a A,
    store: &'a BookmarkStore,
    config: SyncConfig,
    progress_tx: &'a mpsc::UnboundedSender<SyncProgress>,
}

enum PhaseOutcome {
    Done,
    ReauthRequired(String),
}

async fn run_bookmarks_phase<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    for (idx, restrict) in [BookmarkRestrict::Public, BookmarkRestrict::Private]
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            sleep_abortable(ctx.config.stream_delay).await;
        }
        let scope = restrict.as_api_str();
        let stream_done = !incremental
            && ctx
                .store
                .get_sync_state(resume_stream_done_key(restrict))
                .await
                .map_err(|error| error.to_string())?
                .as_deref()
                == Some("1");
        if stream_done {
            continue;
        }
        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(format!("Syncing {scope} bookmarks…")));
        if let PhaseOutcome::ReauthRequired(reason) =
            sync_bookmark_metadata(ctx, session, restrict, incremental, totals).await?
        {
            return Ok(PhaseOutcome::ReauthRequired(reason));
        }
        if !incremental {
            ctx.store
                .set_sync_state(resume_stream_done_key(restrict), "1")
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(PhaseOutcome::Done)
}

async fn run_web_tags_phase<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &AuthSession,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let Some(php_session_id) = session.php_session_id.as_ref() else {
        eprintln!(
            "[pixiview][sync] PHPSESSID cookie missing — requesting reconnect to sync user bookmark tags"
        );
        return Ok(PhaseOutcome::ReauthRequired(
            "Sign in again to capture your Pixiv web session for user bookmark tags.".to_owned(),
        ));
    };

    for (idx, restrict) in [BookmarkRestrict::Public, BookmarkRestrict::Private]
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            sleep_abortable(ctx.config.stream_delay).await;
        }
        let scope = restrict.as_api_str();
        let tags_done = !incremental
            && ctx
                .store
                .get_sync_state(resume_tags_done_key(restrict))
                .await
                .map_err(|error| error.to_string())?
                .as_deref()
                == Some("1");
        if tags_done {
            continue;
        }
        let _ = ctx.progress_tx.unbounded_send(SyncProgress::Phase(format!(
            "Syncing {scope} bookmark tags…"
        )));
        if let PhaseOutcome::ReauthRequired(reason) = sync_user_bookmark_tags(
            ctx,
            php_session_id,
            session.user.id,
            restrict,
            incremental,
            totals,
        )
        .await?
        {
            return Ok(PhaseOutcome::ReauthRequired(reason));
        }
        if !incremental {
            ctx.store
                .set_sync_state(resume_tags_done_key(restrict), "1")
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(PhaseOutcome::Done)
}

async fn read_sync_flag(store: &BookmarkStore, key: &str) -> Result<bool, String> {
    Ok(store
        .get_sync_state(key)
        .await
        .map_err(|error| error.to_string())?
        .as_deref()
        == Some("1"))
}

async fn run_bookmark_sync_inner<A: BookmarkApi>(
    api: &A,
    store: &BookmarkStore,
    mut session: AuthSession,
    config: SyncConfig,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
) -> Result<(PhaseOutcome, SyncTotals), String> {
    ensure_owner_matches(store, session.user.id).await?;

    let bookmarks_full_done = read_sync_flag(store, FULL_SYNC_COMPLETED_KEY).await?;
    let web_tags_full_done = read_sync_flag(store, WEB_TAGS_FULL_SYNC_COMPLETED_KEY).await?;

    eprintln!(
        "[pixiview][sync] starting sync (bookmarks={}, web_tags={})",
        if bookmarks_full_done {
            "incremental"
        } else {
            "full"
        },
        if web_tags_full_done {
            "incremental"
        } else {
            "full"
        }
    );

    let mut totals = SyncTotals {
        fetched: 0,
        new_count: 0,
        page_delay: config.page_delay,
    };
    let ctx = SyncContext {
        api,
        store,
        config,
        progress_tx,
    };

    let prioritize_following = store
        .list_followed_artists_ranked()
        .await
        .is_ok_and(|rows| rows.is_empty());
    if prioritize_following
        && let PhaseOutcome::ReauthRequired(reason) =
            sync_followed_artists(&ctx, &mut session, &mut totals).await?
    {
        return Ok((PhaseOutcome::ReauthRequired(reason), totals));
    }

    if let PhaseOutcome::ReauthRequired(reason) =
        run_bookmarks_phase(&ctx, &mut session, bookmarks_full_done, &mut totals).await?
    {
        return Ok((PhaseOutcome::ReauthRequired(reason), totals));
    }
    if !bookmarks_full_done {
        store
            .set_sync_state(FULL_SYNC_COMPLETED_KEY, "1")
            .await
            .map_err(|error| error.to_string())?;
        clear_bookmarks_resume_state(store).await;
    }

    if let PhaseOutcome::ReauthRequired(reason) =
        run_web_tags_phase(&ctx, &session, web_tags_full_done, &mut totals).await?
    {
        return Ok((PhaseOutcome::ReauthRequired(reason), totals));
    }
    if !web_tags_full_done {
        store
            .set_sync_state(WEB_TAGS_FULL_SYNC_COMPLETED_KEY, "1")
            .await
            .map_err(|error| error.to_string())?;
        clear_web_tags_resume_state(store).await;
    }

    if !prioritize_following
        && let PhaseOutcome::ReauthRequired(reason) =
            sync_followed_artists(&ctx, &mut session, &mut totals).await?
    {
        return Ok((PhaseOutcome::ReauthRequired(reason), totals));
    }

    Ok((PhaseOutcome::Done, totals))
}

/// Synchronizes all `public` and `private` Pixiv bookmarks (via App API) followed by
/// user-added bookmark tags (via Web Ajax `limit=100`), emitting live [`SyncProgress`] updates.
pub async fn run_bookmark_sync<A: BookmarkApi>(
    api: &A,
    store: &BookmarkStore,
    session: AuthSession,
    config: SyncConfig,
    progress_tx: mpsc::UnboundedSender<SyncProgress>,
) {
    match run_bookmark_sync_inner(api, store, session, config, &progress_tx).await {
        Ok((PhaseOutcome::Done, totals)) => {
            let _ = progress_tx.unbounded_send(SyncProgress::Completed {
                fetched: totals.fetched,
                new_count: totals.new_count,
            });
        }
        Ok((PhaseOutcome::ReauthRequired(reason), _)) => {
            let _ = progress_tx.unbounded_send(SyncProgress::ReauthRequired(reason));
        }
        Err(error) => {
            eprintln!("[pixiview][sync] sync failed: {error}");
            let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
        }
    }
}
