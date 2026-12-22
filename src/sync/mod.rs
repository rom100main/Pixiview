//! Resilient Pixiv bookmark synchronization coordinator for `public` and `private`
//! bookmark streams and user-added bookmark tags into the local embedded Turso database.
mod order;

use std::collections::HashSet;
use std::future::Future;
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use self::order::PageOrderTracker;
use crate::db::{BookmarkStore, UpsertBookmark, UpsertTag, UpsertUser};
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, BookmarkTagsPage,
    PixivClient, PixivIllust, RefreshToken, sleep_abortable,
};

const OWNER_USER_ID_KEY: &str = "owner_user_id";
const FULL_SYNC_COMPLETED_KEY: &str = "full_sync_completed";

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

async fn clear_all_resume_state(store: &BookmarkStore) {
    for restrict in [BookmarkRestrict::Public, BookmarkRestrict::Private] {
        clear_stream_cursor(store, restrict).await;
        let _ = store
            .delete_sync_state(resume_stream_done_key(restrict))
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
        tag: Option<&str>,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send;

    fn fetch_bookmark_tags_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkTagsPage, ApiError>> + Send;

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
        tag: Option<&str>,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send {
        self.bookmarks_page(access_token, user_id, restrict, tag, next_url)
    }

    fn fetch_bookmark_tags_page(
        &self,
        access_token: &AccessToken,
        user_id: i64,
        restrict: BookmarkRestrict,
        next_url: Option<&str>,
    ) -> impl Future<Output = Result<BookmarkTagsPage, ApiError>> + Send {
        self.bookmark_tags_page(access_token, user_id, restrict, next_url)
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
    let new_session = api.refresh_auth(&session.refresh_token).await?;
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

async fn run_with_auth_and_rate_limit<A, T, F, Fut>(
    api: &A,
    session: &mut AuthSession,
    config: SyncConfig,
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

async fn sync_stream<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<(), String> {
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
            ctx.progress_tx,
            |token, user_id| {
                let cursor = next_cursor.clone();
                async move {
                    ctx.api
                        .fetch_bookmarks_page(&token, user_id, restrict, None, cursor.as_deref())
                        .await
                }
            },
        )
        .await
        {
            Ok(page) => page,
            // If a deep pagination `next_url` cursor still returns HTTP 400 after refresh
            // and backoff retries, end this stream gracefully instead of aborting sync.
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

        if page_new == 0 {
            consecutive_duplicate_pages = consecutive_duplicate_pages.saturating_add(1);
        } else {
            consecutive_duplicate_pages = 0;
        }

        if incremental && consecutive_duplicate_pages >= ctx.config.duplicate_page_stop_threshold {
            break;
        }

        if next_url.is_none() {
            break;
        }

        sleep_abortable(ctx.config.page_delay).await;
    }

    if !incremental {
        clear_stream_cursor(ctx.store, restrict).await;
    }

    Ok(())
}

async fn fetch_user_tag_names<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
) -> Result<Vec<String>, String> {
    let mut tag_names = Vec::new();
    let mut next_tags_url: Option<String> = None;

    loop {
        let cursor_opt = next_tags_url.clone();
        let page = match run_with_auth_and_rate_limit(
            ctx.api,
            session,
            ctx.config,
            ctx.progress_tx,
            |token, user_id| {
                let cursor = cursor_opt.clone();
                async move {
                    ctx.api
                        .fetch_bookmark_tags_page(&token, user_id, restrict, cursor.as_deref())
                        .await
                }
            },
        )
        .await
        {
            Ok(page) => page,
            Err(error) if error.is_bad_request() => {
                eprintln!(
                    "[pixiview][sync] ending {} bookmark tag list early after persistent HTTP 400 (cursor={next_tags_url:?}): {error}",
                    restrict.as_api_str()
                );
                break;
            }
            Err(error) => return Err(error.to_string()),
        };

        for bookmark_tag in page.bookmark_tags {
            let trimmed = bookmark_tag.name.trim();
            if !trimmed.is_empty() && bookmark_tag.count > 0 {
                tag_names.push(trimmed.to_owned());
            }
        }

        next_tags_url = page.next_url.filter(|url| !url.trim().is_empty());
        if next_tags_url.is_none() {
            break;
        }
        sleep_abortable(ctx.config.page_delay).await;
    }

    Ok(tag_names)
}

async fn sync_user_bookmark_tags<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
    totals: &SyncTotals,
) -> Result<(), String> {
    let tag_names = fetch_user_tag_names(ctx, session, restrict).await?;

    let mut assignments = Vec::with_capacity(tag_names.len());
    for tag_name in tag_names {
        let mut illust_ids = Vec::new();
        let mut next_illust_url: Option<String> = None;
        loop {
            let cursor_opt = next_illust_url.clone();
            let tag_clone = tag_name.clone();
            let page = match run_with_auth_and_rate_limit(
                ctx.api,
                session,
                ctx.config,
                ctx.progress_tx,
                |token, user_id| {
                    let cursor = cursor_opt.clone();
                    let tag_arg = tag_clone.clone();
                    async move {
                        ctx.api
                            .fetch_bookmarks_page(
                                &token,
                                user_id,
                                restrict,
                                Some(tag_arg.as_str()),
                                cursor.as_deref(),
                            )
                            .await
                    }
                },
            )
            .await
            {
                Ok(page) => page,
                Err(error) if error.is_bad_request() => {
                    eprintln!(
                        "[pixiview][sync] skipping {} bookmark tag {tag_name:?} after persistent HTTP 400 (cursor={next_illust_url:?}): {error}",
                        restrict.as_api_str()
                    );
                    break;
                }
                Err(error) => return Err(error.to_string()),
            };

            if page.illusts.is_empty() {
                break;
            }
            illust_ids.extend(page.illusts.into_iter().map(|illust| illust.id));

            next_illust_url = page.next_url.filter(|url| !url.trim().is_empty());
            if next_illust_url.is_none() {
                break;
            }
            sleep_abortable(ctx.config.page_delay).await;
        }
        if !illust_ids.is_empty() {
            assignments.push((tag_name, illust_ids));
        }
        sleep_abortable(ctx.config.page_delay).await;
    }

    ctx.store
        .replace_user_bookmark_tags(restrict.is_private(), &assignments)
        .await
        .map_err(|error| error.to_string())?;

    let _ = ctx.progress_tx.unbounded_send(SyncProgress::BatchSaved {
        fetched: totals.fetched,
        new_count: totals.new_count,
    });
    Ok(())
}

/// Synchronizes all `public` and `private` Pixiv bookmarks and user-added bookmark tags
/// into `store`, emitting incremental [`SyncProgress`] notifications.
pub async fn run_bookmark_sync<A: BookmarkApi>(
    api: &A,
    store: &BookmarkStore,
    mut session: AuthSession,
    config: SyncConfig,
    progress_tx: mpsc::UnboundedSender<SyncProgress>,
) {
    if let Err(error) = ensure_owner_matches(store, session.user.id).await {
        let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
        return;
    }

    let full_done = store
        .get_sync_state(FULL_SYNC_COMPLETED_KEY)
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("1");
    let incremental = full_done;
    let mut totals = SyncTotals {
        fetched: 0,
        new_count: 0,
    };
    let ctx = SyncContext {
        api,
        store,
        config,
        progress_tx: &progress_tx,
    };

    for (idx, restrict) in [BookmarkRestrict::Public, BookmarkRestrict::Private]
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            sleep_abortable(config.stream_delay).await;
        }
        let scope = restrict.as_api_str();
        let stream_done = !incremental
            && store
                .get_sync_state(resume_stream_done_key(restrict))
                .await
                .ok()
                .flatten()
                .as_deref()
                == Some("1");
        if !stream_done {
            let _ = progress_tx
                .unbounded_send(SyncProgress::Phase(format!("Syncing {scope} bookmarks…")));
            if let Err(error) =
                sync_stream(&ctx, &mut session, restrict, incremental, &mut totals).await
            {
                eprintln!("[pixiview][sync] {scope} bookmarks sync failed: {error}");
                let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
                return;
            }
            if !incremental {
                let _ = store
                    .set_sync_state(resume_stream_done_key(restrict), "1")
                    .await;
            }
        }

        let tags_done = !incremental
            && store
                .get_sync_state(resume_tags_done_key(restrict))
                .await
                .ok()
                .flatten()
                .as_deref()
                == Some("1");
        if !tags_done {
            let _ = progress_tx.unbounded_send(SyncProgress::Phase(format!(
                "Syncing {scope} bookmark tags…"
            )));
            if let Err(error) = sync_user_bookmark_tags(&ctx, &mut session, restrict, &totals).await
            {
                eprintln!("[pixiview][sync] {scope} bookmark tags sync failed: {error}");
                let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
                return;
            }
            if !incremental {
                let _ = store
                    .set_sync_state(resume_tags_done_key(restrict), "1")
                    .await;
            }
        }
    }

    if !full_done {
        let _ = store.set_sync_state(FULL_SYNC_COMPLETED_KEY, "1").await;
        clear_all_resume_state(store).await;
    }

    let _ = progress_tx.unbounded_send(SyncProgress::Completed {
        fetched: totals.fetched,
        new_count: totals.new_count,
    });
}

#[cfg(test)]
#[allow(clippy::significant_drop_tightening)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use futures::StreamExt as _;
    use futures::channel::mpsc;

    use super::*;
    use crate::db::FilterState;
    use crate::pixiv::{
        PixivAccount, PixivBookmarkTag, PixivImageUrls, PixivTag, PixivUser, PixivUserProfileImages,
    };

    type PageQueue = VecDeque<Result<BookmarkPage, ApiError>>;
    type TaggedPagesMap = HashMap<(bool, String), PageQueue>;

    struct MockApi {
        public_pages: Mutex<PageQueue>,
        private_pages: Mutex<PageQueue>,
        public_tags: Mutex<VecDeque<Result<BookmarkTagsPage, ApiError>>>,
        private_tags: Mutex<VecDeque<Result<BookmarkTagsPage, ApiError>>>,
        tagged_pages: Mutex<TaggedPagesMap>,
        received_next_urls: Mutex<Vec<Option<String>>>,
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
                public_tags: Mutex::new(VecDeque::new()),
                private_tags: Mutex::new(VecDeque::new()),
                tagged_pages: Mutex::new(HashMap::new()),
                received_next_urls: Mutex::new(Vec::new()),
                refresh_count: Mutex::new(0),
            }
        }

        fn with_user_bookmark_tags(
            self,
            is_private: bool,
            tags: Vec<PixivBookmarkTag>,
            tagged_illusts: Vec<(&str, Vec<PixivIllust>)>,
        ) -> Self {
            let target = if is_private {
                &self.private_tags
            } else {
                &self.public_tags
            };
            if let Ok(mut guard) = target.lock() {
                guard.push_back(Ok(BookmarkTagsPage {
                    bookmark_tags: tags,
                    next_url: None,
                }));
            }
            if let Ok(mut map) = self.tagged_pages.lock() {
                for (tag_name, illusts) in tagged_illusts {
                    map.insert(
                        (is_private, tag_name.to_owned()),
                        VecDeque::from(vec![Ok(BookmarkPage {
                            illusts,
                            next_url: None,
                        })]),
                    );
                }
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
            tag: Option<&str>,
            next_url: Option<&str>,
        ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send {
            if tag.is_none()
                && let Ok(mut recorded) = self.received_next_urls.lock()
            {
                recorded.push(next_url.map(ToOwned::to_owned));
            }
            if let Some(tag_name) = tag {
                let next = self
                    .tagged_pages
                    .lock()
                    .ok()
                    .and_then(|mut map| {
                        map.get_mut(&(restrict.is_private(), tag_name.to_owned()))
                            .and_then(VecDeque::pop_front)
                    })
                    .unwrap_or_else(|| Ok(BookmarkPage::default()));
                return std::future::ready(next);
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

        fn fetch_bookmark_tags_page(
            &self,
            _access_token: &AccessToken,
            _user_id: i64,
            restrict: BookmarkRestrict,
            _next_url: Option<&str>,
        ) -> impl Future<Output = Result<BookmarkTagsPage, ApiError>> + Send {
            let queue = match restrict {
                BookmarkRestrict::Public => &self.public_tags,
                BookmarkRestrict::Private => &self.private_tags,
            };
            let next = queue
                .lock()
                .ok()
                .and_then(|mut guard| guard.pop_front())
                .unwrap_or_else(|| Ok(BookmarkTagsPage::default()));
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
    async fn full_sync_fetches_public_private_user_bookmark_tags_and_retries() {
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
        .with_user_bookmark_tags(
            false,
            vec![PixivBookmarkTag {
                name: "my-wallpapers".to_owned(),
                count: 1,
            }],
            vec![("my-wallpapers", vec![test_illust(10, "First Public")])],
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
    async fn recovers_from_http_400_via_refresh_retry_and_skips_unrecoverable_tag_400() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let bad_request = ApiError::HttpStatus {
            code: 400,
            detail: Some("bad cursor or tag".to_owned()),
        };
        let api = MockApi::new(
            vec![
                // Transient 400 on page 1 recovers after token refresh + retry
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Ok(BookmarkPage {
                    illusts: vec![test_illust(100, "Recovered")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=900"
                            .to_owned(),
                    ),
                }),
                // Persistent 400 on page 2 stops stream gracefully instead of failing sync
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Err(bad_request.clone()),
                Err(bad_request.clone()),
            ],
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(200, "Private Still Synced")],
                next_url: None,
            })],
        )
        .with_user_bookmark_tags(
            false,
            vec![
                PixivBookmarkTag {
                    name: "broken-tag".to_owned(),
                    count: 1,
                },
                PixivBookmarkTag {
                    name: "good-tag".to_owned(),
                    count: 1,
                },
            ],
            vec![("good-tag", vec![test_illust(100, "Recovered")])],
        );

        // Inject persistent 400s for "broken-tag"
        if let Ok(mut map) = api.tagged_pages.lock() {
            map.insert(
                (false, "broken-tag".to_owned()),
                VecDeque::from(vec![
                    Err(bad_request.clone()),
                    Err(bad_request.clone()),
                    Err(bad_request.clone()),
                    Err(bad_request),
                ]),
            );
        }

        let (tx, rx) = mpsc::unbounded();
        run_bookmark_sync(&api, &store, test_session(1), fast_config(), tx).await;
        let events: Vec<SyncProgress> = rx.collect().await;

        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::Retrying { .. }))
        );
        assert!(events.iter().any(|event| matches!(
            event,
            SyncProgress::Completed {
                fetched: 2,
                new_count: 2
            }
        )));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, SyncProgress::Failed(_)))
        );

        let all = FilterState {
            show_public: true,
            show_private: true,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&all)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.total_count, 2);
        assert!(res.tags.iter().any(|tag| tag.name == "good-tag"));
    }

    #[tokio::test]
    async fn resumes_interrupted_initial_sync_from_saved_cursor_and_clears_state() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());
        let cursor = "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1&restrict=public&max_bookmark_id=500";

        // First run saves page 1 then fails on page 2 (simulating app close / outage)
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
        assert_eq!(
            store
                .get_sync_state(resume_prev_max_id_key(BookmarkRestrict::Public))
                .await
                .unwrap_or_else(|_| std::process::abort())
                .as_deref(),
            Some("500")
        );

        // Second run resumes directly from `cursor` and finishes cleanly
        let second_api = MockApi::new(
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(11, "Page 2 Item")],
                next_url: None,
            })],
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(20, "Private Item")],
                next_url: None,
            })],
        );
        let (tx2, rx2) = mpsc::unbounded();
        run_bookmark_sync(&second_api, &store, test_session(1), fast_config(), tx2).await;
        let events2: Vec<SyncProgress> = rx2.collect().await;
        assert!(events2.iter().any(|event| matches!(
            event,
            SyncProgress::Completed {
                fetched: 2,
                new_count: 2
            }
        )));

        // First public request of the resumed run MUST use the saved cursor
        let recorded = second_api
            .received_next_urls
            .lock()
            .ok()
            .map_or_default(|guard| guard.clone());
        assert_eq!(recorded.first().cloned().flatten().as_deref(), Some(cursor));

        // Resume keys cleared and full_sync_completed marked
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
                .get_sync_state(resume_next_url_key(BookmarkRestrict::Public))
                .await
                .unwrap_or_else(|_| std::process::abort()),
            None
        );

        // Page 1 (id 10) still sorts before Page 2 (id 11) in NewestLiked order
        let res = store
            .query_workspace(&FilterState::default())
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(
            res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![10, 11]
        );
    }
}
