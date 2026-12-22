//! Hybrid Pixiv bookmark synchronization coordinator:
//! 1. App API (`/v1/user/bookmarks/illust`, `max_bookmark_id` cursor) for full artwork metadata,
//!    `total_bookmarks` (Popular sort), and English-translated illustration tags.
//! 2. Web Ajax (`/ajax/user/{id}/illusts/bookmarks`, `limit=100` with `PHPSESSID`) for inline
//!    user-added `bookmarkTags` across arbitrarily large bookmark collections (~200 calls for 20k).
mod order;

use std::collections::HashSet;
use std::future::Future;
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use self::order::PageOrderTracker;
use crate::db::{BookmarkStore, UpsertBookmark, UpsertTag, UpsertUser};
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivClient,
    PixivIllust, RefreshToken, WebBookmarkTagsPage, sleep_abortable,
};

const OWNER_USER_ID_KEY: &str = "owner_user_id";
const FULL_SYNC_COMPLETED_KEY: &str = "full_sync_completed";
const WEB_TAGS_FULL_SYNC_COMPLETED_KEY: &str = "web_tags_full_sync_completed";
const WEB_AJAX_PAGE_LIMIT: usize = 100;
const ADAPTIVE_RATE_LIMIT_DELAY: Duration = Duration::from_secs(1);

const fn resume_next_url_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_next_url",
        BookmarkRestrict::Private => "resume_private_next_url",
    }
}

const fn resume_prev_max_id_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_prev_max_id",
        BookmarkRestrict::Private => "resume_private_prev_max_id",
    }
}

const fn resume_stream_done_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_done",
        BookmarkRestrict::Private => "resume_private_done",
    }
}

const fn resume_web_tags_offset_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_web_tags_offset",
        BookmarkRestrict::Private => "resume_private_web_tags_offset",
    }
}

const fn resume_tags_done_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_tags_done",
        BookmarkRestrict::Private => "resume_private_tags_done",
    }
}

async fn load_stream_cursor(
    store: &BookmarkStore,
    restrict: BookmarkRestrict,
) -> Result<(Option<String>, Option<i64>), String> {
    let saved_url = store
        .get_sync_state(resume_next_url_key(restrict))
        .await
        .map_err(|error| error.to_string())?
        .filter(|url| !url.trim().is_empty());
    let saved_prev_max_id = store
        .get_sync_state(resume_prev_max_id_key(restrict))
        .await
        .map_err(|error| error.to_string())?
        .and_then(|raw| raw.parse::<i64>().ok());
    Ok((saved_url, saved_prev_max_id))
}

async fn save_stream_cursor(
    store: &BookmarkStore,
    restrict: BookmarkRestrict,
    next_url: Option<&str>,
    prev_max_id: Option<i64>,
) -> Result<(), String> {
    if let Some(cursor) = next_url {
        store
            .set_sync_state(resume_next_url_key(restrict), cursor)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(max_id) = prev_max_id {
            store
                .set_sync_state(resume_prev_max_id_key(restrict), &max_id.to_string())
                .await
                .map_err(|error| error.to_string())?;
        }
    } else {
        clear_stream_cursor(store, restrict).await;
    }
    Ok(())
}

async fn clear_stream_cursor(store: &BookmarkStore, restrict: BookmarkRestrict) {
    let _ = store.delete_sync_state(resume_next_url_key(restrict)).await;
    let _ = store
        .delete_sync_state(resume_prev_max_id_key(restrict))
        .await;
}

async fn clear_bookmarks_resume_state(store: &BookmarkStore) {
    for restrict in [BookmarkRestrict::Public, BookmarkRestrict::Private] {
        clear_stream_cursor(store, restrict).await;
        let _ = store
            .delete_sync_state(resume_stream_done_key(restrict))
            .await;
    }
}

async fn clear_web_tags_resume_state(store: &BookmarkStore) {
    for restrict in [BookmarkRestrict::Public, BookmarkRestrict::Private] {
        let _ = store
            .delete_sync_state(resume_web_tags_offset_key(restrict))
            .await;
        let _ = store
            .delete_sync_state(resume_tags_done_key(restrict))
            .await;
    }
}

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
    },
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

    fn refresh_auth(
        &self,
        refresh_token: &RefreshToken,
    ) -> impl Future<Output = Result<AuthSession, ApiError>> + Send {
        self.refresh_session(refresh_token)
    }
}

fn illust_to_upsert(
    illust: PixivIllust,
    bookmark_private: bool,
    bookmark_order: i64,
) -> UpsertBookmark {
    let image_urls_json = serde_json::to_string(&illust.image_urls).unwrap_or_else(|_| "{}".into());
    let meta_pages_json = serde_json::to_string(&illust.meta_pages).unwrap_or_else(|_| "[]".into());
    let tools_json = serde_json::to_string(&illust.tools).unwrap_or_else(|_| "[]".into());
    let square_medium_url = if illust.image_urls.square_medium.is_empty() {
        illust.image_urls.medium.clone()
    } else {
        illust.image_urls.square_medium
    };

    UpsertBookmark {
        id: illust.id,
        user: UpsertUser {
            id: illust.user.id,
            name: illust.user.name,
            account: illust.user.account,
            profile_image_url: illust.user.profile_image_urls.medium,
            is_followed: illust.user.is_followed,
        },
        title: illust.title,
        illust_type: illust.illust_type,
        caption: illust.caption,
        create_date: illust.create_date,
        page_count: illust.page_count,
        width: illust.width,
        height: illust.height,
        sanity_level: illust.sanity_level,
        total_view: illust.total_view,
        total_bookmarks: illust.total_bookmarks,
        visible: illust.visible,
        x_restrict: illust.x_restrict,
        illust_ai_type: illust.illust_ai_type,
        bookmark_private,
        bookmark_order,
        square_medium_url,
        medium_url: illust.image_urls.medium,
        large_url: illust.image_urls.large,
        image_urls_json,
        meta_pages_json,
        tools_json,
        tags: illust
            .tags
            .into_iter()
            .map(|tag| UpsertTag {
                name: tag.name,
                translated_name: tag.translated_name,
            })
            .collect(),
    }
}

struct SyncTotals {
    fetched: usize,
    new_count: usize,
    page_delay: Duration,
}

async fn ensure_owner_matches(store: &BookmarkStore, user_id: i64) -> Result<(), String> {
    let user_id_str = user_id.to_string();
    let existing_owner = store
        .get_sync_state(OWNER_USER_ID_KEY)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(owner) = existing_owner
        && owner != user_id_str
    {
        store
            .clear_all_bookmarks()
            .await
            .map_err(|error| error.to_string())?;
    }
    store
        .set_sync_state(OWNER_USER_ID_KEY, &user_id_str)
        .await
        .map_err(|error| error.to_string())
}

fn retry_reason(error: &ApiError) -> String {
    match error {
        ApiError::RateLimited { .. } => "Rate limited by Pixiv".to_owned(),
        ApiError::HttpStatus {
            code,
            detail: Some(detail),
        } => format!("HTTP {code}: {detail}"),
        ApiError::HttpStatus { code, detail: None } => format!("HTTP {code}"),
        other => other.to_string(),
    }
}

async fn refresh_session_and_notify<A: BookmarkApi>(
    api: &A,
    session: &mut AuthSession,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    phase: &str,
    trigger: &str,
) -> Result<(), ApiError> {
    eprintln!("[pixiview][sync] refreshing session ({trigger})");
    let _ = progress_tx.unbounded_send(SyncProgress::Phase(phase.to_owned()));
    let saved_cookie = session.php_session_id.clone();
    let mut new_session = api.refresh_auth(&session.refresh_token).await?;
    if new_session.php_session_id.is_none() {
        new_session.php_session_id = saved_cookie;
    }
    *session = new_session.clone();
    let _ = progress_tx.unbounded_send(SyncProgress::SessionRefreshed(new_session));
    Ok(())
}

async fn schedule_retry_wait(
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    error: &ApiError,
    attempt: usize,
    max_attempts: usize,
    wait: Duration,
) {
    let retry_at = Instant::now()
        .checked_add(wait)
        .unwrap_or_else(Instant::now);
    eprintln!(
        "[pixiview][sync] retry {attempt}/{max_attempts} in {}s — error={error:?} ({error})",
        wait.as_secs()
    );
    let _ = progress_tx.unbounded_send(SyncProgress::Retrying {
        reason: retry_reason(error),
        attempt,
        max_attempts,
        retry_at,
    });
    sleep_abortable(wait).await;
}

fn slow_down_after_rate_limit(totals: &mut SyncTotals) {
    if !totals.page_delay.is_zero() {
        totals.page_delay = totals.page_delay.max(ADAPTIVE_RATE_LIMIT_DELAY);
    }
}

async fn run_with_auth_and_rate_limit<A, T, F, Fut>(
    api: &A,
    session: &mut AuthSession,
    config: SyncConfig,
    totals: &mut SyncTotals,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    mut request: F,
) -> Result<T, ApiError>
where
    A: BookmarkApi,
    F: FnMut(AccessToken, i64) -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut refreshed_for_call = false;
    let mut rate_limit_attempt: usize = 0;

    loop {
        if session.needs_refresh() && !refreshed_for_call {
            refresh_session_and_notify(
                api,
                session,
                progress_tx,
                "Refreshing Pixiv session…",
                "access token expiring soon",
            )
            .await?;
            refreshed_for_call = true;
        }

        match request(session.access_token.clone(), session.user.id).await {
            Ok(value) => return Ok(value),
            Err(ApiError::Unauthorized) if !refreshed_for_call => {
                refresh_session_and_notify(
                    api,
                    session,
                    progress_tx,
                    "Session expired, refreshing…",
                    "received Unauthorized",
                )
                .await?;
                refreshed_for_call = true;
            }
            Err(error) if error.is_bad_request() && !refreshed_for_call => {
                let trigger = format!("received {error:?} ({error})");
                refresh_session_and_notify(
                    api,
                    session,
                    progress_tx,
                    "HTTP 400, refreshing session…",
                    &trigger,
                )
                .await?;
                refreshed_for_call = true;
            }
            Err(error @ ApiError::RateLimited { retry_after })
                if rate_limit_attempt < config.max_rate_limit_retries =>
            {
                slow_down_after_rate_limit(totals);
                rate_limit_attempt = rate_limit_attempt.saturating_add(1);
                let multiplier = u32::try_from(rate_limit_attempt).unwrap_or(1);
                let wait = retry_after
                    .unwrap_or_else(|| config.base_rate_limit_backoff.saturating_mul(multiplier))
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    rate_limit_attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error)
                if error.is_bad_request() && rate_limit_attempt < config.max_rate_limit_retries =>
            {
                rate_limit_attempt = rate_limit_attempt.saturating_add(1);
                let multiplier = u32::try_from(rate_limit_attempt).unwrap_or(1);
                let wait = config
                    .base_rate_limit_backoff
                    .saturating_mul(multiplier)
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    rate_limit_attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error) => {
                eprintln!(
                    "[pixiview][sync] request failed after {rate_limit_attempt} retries (refreshed={refreshed_for_call}): {error:?} ({error})"
                );
                return Err(error);
            }
        }
    }
}

async fn run_web_with_rate_limit<T, F, Fut>(
    config: SyncConfig,
    totals: &mut SyncTotals,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    mut request: F,
) -> Result<T, ApiError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut attempt: usize = 0;
    loop {
        match request().await {
            Ok(value) => return Ok(value),
            Err(error @ ApiError::RateLimited { retry_after })
                if attempt < config.max_rate_limit_retries =>
            {
                slow_down_after_rate_limit(totals);
                attempt = attempt.saturating_add(1);
                let multiplier = u32::try_from(attempt).unwrap_or(1);
                let wait = retry_after
                    .unwrap_or_else(|| config.base_rate_limit_backoff.saturating_mul(multiplier))
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error) => {
                eprintln!(
                    "[pixiview][sync] web-ajax request failed after {attempt} retries: {error:?} ({error})"
                );
                return Err(error);
            }
        }
    }
}

struct SyncContext<'a, A: BookmarkApi> {
    api: &'a A,
    store: &'a BookmarkStore,
    config: SyncConfig,
    progress_tx: &'a mpsc::UnboundedSender<SyncProgress>,
}

fn build_page_batch(
    illusts: Vec<PixivIllust>,
    orders: Vec<i64>,
    restrict: BookmarkRestrict,
    known_ids: &mut HashSet<i64>,
) -> (Vec<UpsertBookmark>, usize) {
    let mut page_new: usize = 0;
    let mut batch = Vec::with_capacity(illusts.len());
    for (illust, bookmark_order) in illusts.into_iter().zip(orders) {
        if known_ids.insert(illust.id) {
            page_new = page_new.saturating_add(1);
        }
        batch.push(illust_to_upsert(
            illust,
            restrict.is_private(),
            bookmark_order,
        ));
    }
    (batch, page_new)
}

enum PhaseOutcome {
    Done,
    ReauthRequired(String),
}

async fn sync_stream<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let mut known_ids: HashSet<i64> = ctx
        .store
        .existing_illust_ids(restrict.is_private())
        .await
        .map_err(|error| error.to_string())?;

    let (mut next_url, prev_max_id) = if incremental {
        (None, None)
    } else {
        load_stream_cursor(ctx.store, restrict).await?
    };

    if next_url.is_some() {
        let scope = restrict.as_api_str();
        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(format!("Resuming {scope} bookmarks…")));
    }

    let mut tracker = PageOrderTracker::with_previous_max_id(prev_max_id);
    let mut consecutive_duplicate_pages: usize = 0;

    loop {
        let next_cursor = next_url.clone();
        let page = match run_with_auth_and_rate_limit(
            ctx.api,
            session,
            ctx.config,
            totals,
            ctx.progress_tx,
            |token, user_id| {
                let cursor = next_cursor.clone();
                async move {
                    ctx.api
                        .fetch_bookmarks_page(&token, user_id, restrict, cursor.as_deref())
                        .await
                }
            },
        )
        .await
        {
            Ok(page) => page,
            Err(error) if error.requires_reauth() => {
                return Ok(PhaseOutcome::ReauthRequired(error.to_string()));
            }
            Err(error) if next_url.is_some() && error.is_bad_request() => {
                eprintln!(
                    "[pixiview][sync] ending {} stream early after persistent HTTP 400 on cursor={next_url:?}: {error}",
                    restrict.as_api_str()
                );
                break;
            }
            Err(error) => return Err(error.to_string()),
        };

        if page.illusts.is_empty() {
            break;
        }

        let orders = tracker.assign_page(page.illusts.len(), page.next_url.as_deref());
        let (batch, page_new) = build_page_batch(page.illusts, orders, restrict, &mut known_ids);

        ctx.store
            .upsert_bookmarks(&batch)
            .await
            .map_err(|error| error.to_string())?;

        next_url = page.next_url.filter(|url| !url.trim().is_empty());
        if !incremental {
            save_stream_cursor(
                ctx.store,
                restrict,
                next_url.as_deref(),
                tracker.previous_max_id(),
            )
            .await?;
        }

        totals.fetched = totals.fetched.saturating_add(batch.len());
        totals.new_count = totals.new_count.saturating_add(page_new);
        let _ = ctx.progress_tx.unbounded_send(SyncProgress::BatchSaved {
            fetched: totals.fetched,
            new_count: totals.new_count,
        });

        consecutive_duplicate_pages = if page_new == 0 {
            consecutive_duplicate_pages.saturating_add(1)
        } else {
            0
        };

        if (incremental && consecutive_duplicate_pages >= ctx.config.duplicate_page_stop_threshold)
            || next_url.is_none()
        {
            break;
        }

        sleep_abortable(totals.page_delay).await;
    }

    if !incremental {
        clear_stream_cursor(ctx.store, restrict).await;
    }

    Ok(PhaseOutcome::Done)
}

fn web_tags_progress_label(scope: &str, offset: usize, total: usize) -> String {
    if total > 0 {
        format!(
            "Syncing {scope} bookmark tags ({}/{total})…",
            offset.min(total)
        )
    } else {
        format!("Syncing {scope} bookmark tags ({offset})…")
    }
}

async fn sync_web_bookmark_tags<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    php_session_id: &PhpSessionId,
    user_id: i64,
    restrict: BookmarkRestrict,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let scope = restrict.as_api_str();
    let mut offset: usize = if incremental {
        0
    } else {
        ctx.store
            .get_sync_state(resume_web_tags_offset_key(restrict))
            .await
            .map_err(|error| error.to_string())?
            .and_then(|raw| raw.parse::<usize>().ok())
            .unwrap_or(0)
    };
    let mut consecutive_unchanged_pages: usize = 0;

    loop {
        let current_offset = offset;
        let page = match run_web_with_rate_limit(
            ctx.config,
            totals,
            ctx.progress_tx,
            || async move {
                ctx.api
                    .fetch_web_bookmark_tags_page(
                        php_session_id,
                        user_id,
                        restrict,
                        current_offset,
                        WEB_AJAX_PAGE_LIMIT,
                    )
                    .await
            },
        )
        .await
        {
            Ok(page) => page,
            Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                eprintln!(
                    "[pixiview][sync] PHPSESSID web session expired or rejected while fetching {scope} bookmark tags — requesting reconnect"
                );
                return Ok(PhaseOutcome::ReauthRequired(
                    "Your Pixiv web session expired. Sign in again to sync bookmark tags."
                        .to_owned(),
                ));
            }
            Err(error) => return Err(error.to_string()),
        };

        if page.works_count == 0 {
            break;
        }

        let batch: Vec<(i64, Vec<String>)> = page
            .entries
            .into_iter()
            .map(|entry| (entry.illust_id, entry.tags))
            .collect();
        let changed = ctx
            .store
            .upsert_user_bookmark_tags_batch(&batch)
            .await
            .map_err(|error| error.to_string())?;

        offset = offset.saturating_add(page.works_count);
        if !incremental {
            ctx.store
                .set_sync_state(resume_web_tags_offset_key(restrict), &offset.to_string())
                .await
                .map_err(|error| error.to_string())?;
        }

        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(web_tags_progress_label(
                scope, offset, page.total,
            )));

        if changed > 0 {
            let _ = ctx.progress_tx.unbounded_send(SyncProgress::BatchSaved {
                fetched: totals.fetched,
                new_count: totals.new_count,
            });
            consecutive_unchanged_pages = 0;
        } else {
            consecutive_unchanged_pages = consecutive_unchanged_pages.saturating_add(1);
        }

        let reached_end =
            page.works_count < WEB_AJAX_PAGE_LIMIT || (page.total > 0 && offset >= page.total);
        if reached_end
            || (incremental
                && consecutive_unchanged_pages >= ctx.config.duplicate_page_stop_threshold)
        {
            break;
        }

        sleep_abortable(totals.page_delay).await;
    }

    if !incremental {
        let _ = ctx
            .store
            .delete_sync_state(resume_web_tags_offset_key(restrict))
            .await;
    }

    Ok(PhaseOutcome::Done)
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
                .ok()
                .flatten()
                .as_deref()
                == Some("1");
        if stream_done {
            continue;
        }
        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(format!("Syncing {scope} bookmarks…")));
        if let PhaseOutcome::ReauthRequired(reason) =
            sync_stream(ctx, session, restrict, incremental, totals).await?
        {
            return Ok(PhaseOutcome::ReauthRequired(reason));
        }
        if !incremental {
            let _ = ctx
                .store
                .set_sync_state(resume_stream_done_key(restrict), "1")
                .await;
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
                .ok()
                .flatten()
                .as_deref()
                == Some("1");
        if tags_done {
            continue;
        }
        let _ = ctx.progress_tx.unbounded_send(SyncProgress::Phase(format!(
            "Syncing {scope} bookmark tags…"
        )));
        if let PhaseOutcome::ReauthRequired(reason) = sync_web_bookmark_tags(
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
            let _ = ctx
                .store
                .set_sync_state(resume_tags_done_key(restrict), "1")
                .await;
        }
    }
    Ok(PhaseOutcome::Done)
}

/// Synchronizes all `public` and `private` Pixiv bookmarks (via App API) followed by
/// user-added bookmark tags (via Web Ajax `limit=100`), emitting live [`SyncProgress`] updates.
pub async fn run_bookmark_sync<A: BookmarkApi>(
    api: &A,
    store: &BookmarkStore,
    mut session: AuthSession,
    config: SyncConfig,
    progress_tx: mpsc::UnboundedSender<SyncProgress>,
) {
    if let Err(error) = ensure_owner_matches(store, session.user.id).await {
        eprintln!("[pixiview][sync] owner check failed: {error}");
        let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
        return;
    }

    let bookmarks_full_done = store
        .get_sync_state(FULL_SYNC_COMPLETED_KEY)
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("1");
    let web_tags_full_done = store
        .get_sync_state(WEB_TAGS_FULL_SYNC_COMPLETED_KEY)
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("1");

    let mut totals = SyncTotals {
        fetched: 0,
        new_count: 0,
        page_delay: config.page_delay,
    };
    let ctx = SyncContext {
        api,
        store,
        config,
        progress_tx: &progress_tx,
    };

    match run_bookmarks_phase(&ctx, &mut session, bookmarks_full_done, &mut totals).await {
        Ok(PhaseOutcome::Done) => {
            if !bookmarks_full_done {
                let _ = store.set_sync_state(FULL_SYNC_COMPLETED_KEY, "1").await;
                clear_bookmarks_resume_state(store).await;
            }
        }
        Ok(PhaseOutcome::ReauthRequired(reason)) => {
            let _ = progress_tx.unbounded_send(SyncProgress::ReauthRequired(reason));
            return;
        }
        Err(error) => {
            eprintln!("[pixiview][sync] bookmarks sync failed: {error}");
            let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
            return;
        }
    }

    match run_web_tags_phase(&ctx, &session, web_tags_full_done, &mut totals).await {
        Ok(PhaseOutcome::Done) => {
            if !web_tags_full_done {
                let _ = store
                    .set_sync_state(WEB_TAGS_FULL_SYNC_COMPLETED_KEY, "1")
                    .await;
                clear_web_tags_resume_state(store).await;
            }
        }
        Ok(PhaseOutcome::ReauthRequired(reason)) => {
            let _ = progress_tx.unbounded_send(SyncProgress::ReauthRequired(reason));
            return;
        }
        Err(error) => {
            eprintln!("[pixiview][sync] web bookmark tags sync failed: {error}");
            let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
            return;
        }
    }

    let _ = progress_tx.unbounded_send(SyncProgress::Completed {
        fetched: totals.fetched,
        new_count: totals.new_count,
    });
}

#[cfg(test)]
#[allow(clippy::significant_drop_tightening, clippy::too_many_lines)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use futures::StreamExt as _;
    use futures::channel::mpsc;

    use super::*;
    use crate::db::FilterState;
    use crate::pixiv::{
        PixivAccount, PixivImageUrls, PixivTag, PixivUser, PixivUserProfileImages,
        WebBookmarkTagEntry,
    };

    type PageQueue = VecDeque<Result<BookmarkPage, ApiError>>;
    type WebTagPageQueue = VecDeque<Result<WebBookmarkTagsPage, ApiError>>;

    struct MockApi {
        public_pages: Mutex<PageQueue>,
        private_pages: Mutex<PageQueue>,
        web_public_pages: Mutex<WebTagPageQueue>,
        web_private_pages: Mutex<WebTagPageQueue>,
        received_next_urls: Mutex<Vec<Option<String>>>,
        received_web_offsets: Mutex<Vec<usize>>,
        refresh_count: Mutex<usize>,
    }

    impl MockApi {
        fn new(
            public_pages: Vec<Result<BookmarkPage, ApiError>>,
            private_pages: Vec<Result<BookmarkPage, ApiError>>,
        ) -> Self {
            Self {
                public_pages: Mutex::new(VecDeque::from(public_pages)),
                private_pages: Mutex::new(VecDeque::from(private_pages)),
                web_public_pages: Mutex::new(VecDeque::new()),
                web_private_pages: Mutex::new(VecDeque::new()),
                received_next_urls: Mutex::new(Vec::new()),
                received_web_offsets: Mutex::new(Vec::new()),
                refresh_count: Mutex::new(0),
            }
        }

        fn with_web_pages(
            self,
            public_pages: Vec<Result<WebBookmarkTagsPage, ApiError>>,
            private_pages: Vec<Result<WebBookmarkTagsPage, ApiError>>,
        ) -> Self {
            if let Ok(mut guard) = self.web_public_pages.lock() {
                *guard = VecDeque::from(public_pages);
            }
            if let Ok(mut guard) = self.web_private_pages.lock() {
                *guard = VecDeque::from(private_pages);
            }
            self
        }
    }

    impl BookmarkApi for MockApi {
        fn fetch_bookmarks_page(
            &self,
            _access_token: &AccessToken,
            _user_id: i64,
            restrict: BookmarkRestrict,
            next_url: Option<&str>,
        ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send {
            if let Ok(mut recorded) = self.received_next_urls.lock() {
                recorded.push(next_url.map(ToOwned::to_owned));
            }
            let queue = match restrict {
                BookmarkRestrict::Public => &self.public_pages,
                BookmarkRestrict::Private => &self.private_pages,
            };
            let next = queue
                .lock()
                .ok()
                .and_then(|mut guard| guard.pop_front())
                .unwrap_or_else(|| Ok(BookmarkPage::default()));
            std::future::ready(next)
        }

        fn fetch_web_bookmark_tags_page(
            &self,
            _php_session_id: &PhpSessionId,
            _user_id: i64,
            restrict: BookmarkRestrict,
            offset: usize,
            _limit: usize,
        ) -> impl Future<Output = Result<WebBookmarkTagsPage, ApiError>> + Send {
            if let Ok(mut recorded) = self.received_web_offsets.lock() {
                recorded.push(offset);
            }
            let queue = match restrict {
                BookmarkRestrict::Public => &self.web_public_pages,
                BookmarkRestrict::Private => &self.web_private_pages,
            };
            let next = queue
                .lock()
                .ok()
                .and_then(|mut guard| guard.pop_front())
                .unwrap_or_else(|| Ok(WebBookmarkTagsPage::default()));
            std::future::ready(next)
        }

        fn refresh_auth(
            &self,
            _refresh_token: &RefreshToken,
        ) -> impl Future<Output = Result<AuthSession, ApiError>> + Send {
            if let Ok(mut guard) = self.refresh_count.lock() {
                *guard = guard.saturating_add(1);
            }
            std::future::ready(Ok(test_session(1)))
        }
    }

    fn test_session(user_id: i64) -> AuthSession {
        AuthSession {
            access_token: AccessToken::from("access-fresh"),
            refresh_token: RefreshToken::from("refresh-fresh"),
            php_session_id: Some(PhpSessionId::from("12345_test_cookie")),
            expires_at: Instant::now()
                .checked_add(Duration::from_secs(3600))
                .unwrap_or_else(Instant::now),
            user: PixivAccount {
                id: user_id,
                name: "Tester".to_owned(),
                account: "tester".to_owned(),
                avatar_url: None,
            },
        }
    }

    fn test_illust(id: i64, title: &str) -> PixivIllust {
        PixivIllust {
            id,
            title: title.to_owned(),
            illust_type: "illust".to_owned(),
            caption: String::new(),
            create_date: "2025-01-01T00:00:00+09:00".to_owned(),
            page_count: 1,
            width: 1000,
            height: 1000,
            sanity_level: 2,
            total_view: 100,
            total_bookmarks: 50,
            visible: true,
            x_restrict: 0,
            illust_ai_type: 1,
            image_urls: PixivImageUrls {
                square_medium: format!("https://i.pximg.net/c/360x360_70/{id}_square1200.jpg"),
                medium: format!("https://i.pximg.net/c/540x540_70/{id}_master1200.jpg"),
                large: None,
            },
            meta_pages: Vec::new(),
            tools: Vec::new(),
            user: PixivUser {
                id: 99,
                name: "Artist".to_owned(),
                account: "artist".to_owned(),
                profile_image_urls: PixivUserProfileImages::default(),
                is_followed: false,
            },
            tags: vec![PixivTag {
                name: "風景".to_owned(),
                translated_name: Some("scenery".to_owned()),
            }],
        }
    }

    fn fast_config() -> SyncConfig {
        SyncConfig {
            page_delay: Duration::ZERO,
            stream_delay: Duration::ZERO,
            base_rate_limit_backoff: Duration::ZERO,
            max_rate_limit_retries: 2,
            duplicate_page_stop_threshold: 2,
        }
    }

    #[tokio::test]
    async fn full_sync_fetches_bookmarks_and_web_ajax_user_tags_with_retries() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let api = MockApi::new(
            vec![
                Err(ApiError::Unauthorized),
                Err(ApiError::RateLimited {
                    retry_after: Some(Duration::ZERO),
                }),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(10, "First Public")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=500"
                            .to_owned(),
                    ),
                }),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(11, "Second Public")],
                    next_url: None,
                }),
            ],
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(20, "Private Item")],
                next_url: None,
            })],
        )
        .with_web_pages(
            vec![Ok(WebBookmarkTagsPage {
                works_count: 2,
                total: 2,
                entries: vec![
                    WebBookmarkTagEntry {
                        illust_id: 10,
                        tags: vec!["my-wallpapers".to_owned()],
                    },
                    WebBookmarkTagEntry {
                        illust_id: 11,
                        tags: Vec::new(),
                    },
                ],
            })],
            vec![Ok(WebBookmarkTagsPage {
                works_count: 1,
                total: 1,
                entries: vec![WebBookmarkTagEntry {
                    illust_id: 20,
                    tags: vec!["secret-folder".to_owned()],
                }],
            })],
        );

        let (tx, rx) = mpsc::unbounded();
        run_bookmark_sync(&api, &store, test_session(1), fast_config(), tx).await;
        let events: Vec<SyncProgress> = rx.collect().await;

        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::SessionRefreshed(_)))
        );
        assert!(events.iter().any(|event| matches!(
            event,
            SyncProgress::Completed {
                fetched: 3,
                new_count: 3
            }
        )));
        assert_eq!(api.refresh_count.lock().ok().map(|guard| *guard), Some(1));
        assert_eq!(
            store
                .get_sync_state(FULL_SYNC_COMPLETED_KEY)
                .await
                .unwrap_or_else(|_| std::process::abort()),
            Some("1".to_owned())
        );

        let mut filter = FilterState {
            show_public: true,
            show_private: true,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.total_count, 3);
        assert!(
            res.tags
                .iter()
                .any(|tag| tag.name == "my-wallpapers" && tag.count == 1)
        );
        assert!(
            res.tags
                .iter()
                .any(|tag| tag.name == "secret-folder" && tag.count == 1)
        );

        filter.toggle_include_tag("my-wallpapers");
        let by_user_tag = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            by_user_tag.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![10]
        );
    }

    #[tokio::test]
    async fn incremental_sync_stops_early_after_duplicate_threshold() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());

        let initial_api = MockApi::new(
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(1, "One"), test_illust(2, "Two")],
                next_url: None,
            })],
            vec![],
        );
        let (tx1, rx1) = mpsc::unbounded();
        run_bookmark_sync(&initial_api, &store, test_session(1), fast_config(), tx1).await;
        let _: Vec<_> = rx1.collect().await;

        let inc_api = MockApi::new(
            vec![
                Ok(BookmarkPage {
                    illusts: vec![test_illust(1, "One")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=200"
                            .to_owned(),
                    ),
                }),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(2, "Two")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=100"
                            .to_owned(),
                    ),
                }),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(3, "Should Not Be Reached")],
                    next_url: None,
                }),
            ],
            vec![],
        );
        let (tx2, rx2) = mpsc::unbounded();
        run_bookmark_sync(&inc_api, &store, test_session(1), fast_config(), tx2).await;
        let events: Vec<SyncProgress> = rx2.collect().await;

        assert!(events.iter().any(|event| matches!(
            event,
            SyncProgress::Completed {
                fetched: 2,
                new_count: 0
            }
        )));
        let remaining = inc_api.public_pages.lock().ok().map(|guard| guard.len());
        assert_eq!(remaining, Some(1));
    }

    #[tokio::test]
    async fn recovers_from_http_400_and_requests_reauth_on_expired_web_cookie() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let bad_request = ApiError::HttpStatus {
            code: 400,
            detail: Some("bad cursor".to_owned()),
        };
        let api = MockApi::new(
            vec![
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(100, "Recovered")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=900"
                            .to_owned(),
                    ),
                }),
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Err(bad_request),
            ],
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(200, "Private Still Synced")],
                next_url: None,
            })],
        )
        .with_web_pages(vec![Err(ApiError::Unauthorized)], vec![]);

        let (tx, rx) = mpsc::unbounded();
        run_bookmark_sync(&api, &store, test_session(1), fast_config(), tx).await;
        let events: Vec<SyncProgress> = rx.collect().await;

        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::Retrying { .. }))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::ReauthRequired(_)))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, SyncProgress::Failed(_)))
        );
        assert_eq!(
            store
                .get_sync_state(FULL_SYNC_COMPLETED_KEY)
                .await
                .unwrap_or_else(|_| std::process::abort())
                .as_deref(),
            Some("1")
        );
        assert_eq!(
            store
                .get_sync_state(WEB_TAGS_FULL_SYNC_COMPLETED_KEY)
                .await
                .unwrap_or_else(|_| std::process::abort()),
            None
        );
    }

    #[tokio::test]
    async fn resumes_interrupted_initial_sync_from_saved_cursor_and_web_offset() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let cursor = "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1&restrict=public&max_bookmark_id=500";

        let first_api = MockApi::new(
            vec![
                Ok(BookmarkPage {
                    illusts: vec![test_illust(10, "Page 1 Item")],
                    next_url: Some(cursor.to_owned()),
                }),
                Err(ApiError::HttpStatus {
                    code: 503,
                    detail: None,
                }),
            ],
            vec![],
        );
        let (tx1, rx1) = mpsc::unbounded();
        run_bookmark_sync(&first_api, &store, test_session(1), fast_config(), tx1).await;
        let events1: Vec<SyncProgress> = rx1.collect().await;
        assert!(
            events1
                .iter()
                .any(|event| matches!(event, SyncProgress::Failed(_)))
        );
        assert_eq!(
            store
                .get_sync_state(resume_next_url_key(BookmarkRestrict::Public))
                .await
                .unwrap_or_else(|_| std::process::abort())
                .as_deref(),
            Some(cursor)
        );

        // Resume bookmark sync, save 100-item web page, then interrupt web tag sync at offset 100
        let second_api = MockApi::new(
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(11, "Page 2 Item")],
                next_url: None,
            })],
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(20, "Private Item")],
                next_url: None,
            })],
        )
        .with_web_pages(
            vec![
                Ok(WebBookmarkTagsPage {
                    works_count: 100,
                    total: 150,
                    entries: vec![WebBookmarkTagEntry {
                        illust_id: 10,
                        tags: vec!["tag-page-1".to_owned()],
                    }],
                }),
                Err(ApiError::HttpStatus {
                    code: 503,
                    detail: None,
                }),
            ],
            vec![],
        );
        let (tx2, rx2) = mpsc::unbounded();
        run_bookmark_sync(&second_api, &store, test_session(1), fast_config(), tx2).await;
        let events2: Vec<SyncProgress> = rx2.collect().await;
        assert!(
            events2
                .iter()
                .any(|event| matches!(event, SyncProgress::Failed(_)))
        );
        assert_eq!(
            store
                .get_sync_state(resume_web_tags_offset_key(BookmarkRestrict::Public))
                .await
                .unwrap_or_else(|_| std::process::abort())
                .as_deref(),
            Some("100")
        );

        let recorded_urls = second_api
            .received_next_urls
            .lock()
            .ok()
            .map_or_default(|guard| guard.clone());
        assert_eq!(
            recorded_urls.first().cloned().flatten().as_deref(),
            Some(cursor)
        );

        // Third run skips already-finished App API bookmarks and resumes Web Ajax at offset 100
        let third_api = MockApi::new(vec![], vec![]).with_web_pages(
            vec![Ok(WebBookmarkTagsPage {
                works_count: 50,
                total: 150,
                entries: vec![WebBookmarkTagEntry {
                    illust_id: 11,
                    tags: vec!["tag-page-2".to_owned()],
                }],
            })],
            vec![],
        );
        let (tx3, rx3) = mpsc::unbounded();
        run_bookmark_sync(&third_api, &store, test_session(1), fast_config(), tx3).await;
        let events3: Vec<SyncProgress> = rx3.collect().await;
        assert!(
            events3
                .iter()
                .any(|event| matches!(event, SyncProgress::Completed { .. }))
        );

        let recorded_offsets = third_api
            .received_web_offsets
            .lock()
            .ok()
            .map_or_default(|guard| guard.clone());
        assert_eq!(recorded_offsets.first().copied(), Some(100));
        assert_eq!(
            store
                .get_sync_state(FULL_SYNC_COMPLETED_KEY)
                .await
                .unwrap_or_else(|_| std::process::abort())
                .as_deref(),
            Some("1")
        );

        let res = store
            .query_workspace(&FilterState::default())
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![10, 11]
        );
        assert!(res.tags.iter().any(|t| t.name == "tag-page-1"));
        assert!(res.tags.iter().any(|t| t.name == "tag-page-2"));
    }
}
