//! Resilient Pixiv bookmark synchronization coordinator for `public` and `private`
//! bookmark streams into the local embedded Turso database.
mod order;

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use futures::channel::mpsc;

use self::order::PageOrderTracker;
use crate::db::{BookmarkStore, UpsertBookmark, UpsertTag, UpsertUser};
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PixivClient, PixivIllust,
    RefreshToken, sleep_abortable,
};

const OWNER_USER_ID_KEY: &str = "owner_user_id";
const FULL_SYNC_COMPLETED_KEY: &str = "full_sync_completed";

/// Live events emitted by [`run_bookmark_sync`] to keep the UI synchronized.
#[derive(Clone, Debug)]
pub enum SyncProgress {
    BatchSaved { fetched: usize, new_count: usize },
    SessionRefreshed(AuthSession),
    Completed { fetched: usize, new_count: usize },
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
            page_delay: Duration::from_millis(250),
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

async fn fetch_page_with_retry<A: BookmarkApi>(
    api: &A,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
    next_url: Option<&str>,
    config: SyncConfig,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
) -> Result<BookmarkPage, ApiError> {
    let mut refreshed_for_page = false;
    let mut rate_limit_attempt: usize = 0;

    loop {
        if session.needs_refresh() && !refreshed_for_page {
            let new_session = api.refresh_auth(&session.refresh_token).await?;
            *session = new_session.clone();
            let _ = progress_tx.unbounded_send(SyncProgress::SessionRefreshed(new_session));
            refreshed_for_page = true;
        }

        match api
            .fetch_bookmarks_page(&session.access_token, session.user.id, restrict, next_url)
            .await
        {
            Ok(page) => return Ok(page),
            Err(ApiError::Unauthorized) if !refreshed_for_page => {
                let new_session = api.refresh_auth(&session.refresh_token).await?;
                *session = new_session.clone();
                let _ = progress_tx.unbounded_send(SyncProgress::SessionRefreshed(new_session));
                refreshed_for_page = true;
            }
            Err(ApiError::RateLimited { retry_after })
                if rate_limit_attempt < config.max_rate_limit_retries =>
            {
                rate_limit_attempt = rate_limit_attempt.saturating_add(1);
                let multiplier = u32::try_from(rate_limit_attempt).unwrap_or(1);
                let wait = retry_after
                    .unwrap_or_else(|| config.base_rate_limit_backoff.saturating_mul(multiplier))
                    .min(Duration::from_secs(60));
                sleep_abortable(wait).await;
            }
            Err(error) => return Err(error),
        }
    }
}

struct SyncContext<'a, A: BookmarkApi> {
    api: &'a A,
    store: &'a BookmarkStore,
    config: SyncConfig,
    progress_tx: &'a mpsc::UnboundedSender<SyncProgress>,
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
    let mut tracker = PageOrderTracker::new();
    let mut next_url: Option<String> = None;
    let mut consecutive_duplicate_pages: usize = 0;

    loop {
        let page = fetch_page_with_retry(
            ctx.api,
            session,
            restrict,
            next_url.as_deref(),
            ctx.config,
            ctx.progress_tx,
        )
        .await
        .map_err(|error| error.to_string())?;

        if page.illusts.is_empty() {
            break;
        }

        let orders = tracker.assign_page(page.illusts.len(), page.next_url.as_deref());
        let mut page_new: usize = 0;
        let mut batch = Vec::with_capacity(page.illusts.len());

        for (illust, bookmark_order) in page.illusts.into_iter().zip(orders) {
            if known_ids.insert(illust.id) {
                page_new = page_new.saturating_add(1);
            }
            batch.push(illust_to_upsert(
                illust,
                restrict.is_private(),
                bookmark_order,
            ));
        }

        ctx.store
            .upsert_bookmarks(&batch)
            .await
            .map_err(|error| error.to_string())?;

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

        next_url = page.next_url.filter(|url| !url.trim().is_empty());
        if next_url.is_none() {
            break;
        }

        sleep_abortable(ctx.config.page_delay).await;
    }

    Ok(())
}

/// Synchronizes all `public` and `private` Pixiv bookmarks into `store`,
/// emitting incremental [`SyncProgress`] notifications.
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

    if let Err(error) = sync_stream(
        &ctx,
        &mut session,
        BookmarkRestrict::Public,
        incremental,
        &mut totals,
    )
    .await
    {
        let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
        return;
    }

    sleep_abortable(config.stream_delay).await;

    if let Err(error) = sync_stream(
        &ctx,
        &mut session,
        BookmarkRestrict::Private,
        incremental,
        &mut totals,
    )
    .await
    {
        let _ = progress_tx.unbounded_send(SyncProgress::Failed(error));
        return;
    }

    if !full_done {
        let _ = store.set_sync_state(FULL_SYNC_COMPLETED_KEY, "1").await;
    }

    let _ = progress_tx.unbounded_send(SyncProgress::Completed {
        fetched: totals.fetched,
        new_count: totals.new_count,
    });
}

#[cfg(test)]
#[allow(clippy::significant_drop_tightening)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use futures::StreamExt as _;
    use futures::channel::mpsc;

    use super::*;
    use crate::db::FilterState;
    use crate::pixiv::{PixivAccount, PixivImageUrls, PixivTag, PixivUser, PixivUserProfileImages};

    struct MockApi {
        public_pages: Mutex<VecDeque<Result<BookmarkPage, ApiError>>>,
        private_pages: Mutex<VecDeque<Result<BookmarkPage, ApiError>>>,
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
                refresh_count: Mutex::new(0),
            }
        }
    }

    impl BookmarkApi for MockApi {
        fn fetch_bookmarks_page(
            &self,
            _access_token: &AccessToken,
            _user_id: i64,
            restrict: BookmarkRestrict,
            _next_url: Option<&str>,
        ) -> impl Future<Output = Result<BookmarkPage, ApiError>> + Send {
            let queue = match restrict {
                BookmarkRestrict::Public => &self.public_pages,
                BookmarkRestrict::Private => &self.private_pages,
            };
            let next = queue
                .lock()
                .ok()
                .and_then(|mut guard| guard.pop_front())
                .unwrap_or_else(|| {
                    Ok(BookmarkPage {
                        illusts: Vec::new(),
                        next_url: None,
                    })
                });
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
    async fn full_sync_fetches_public_and_private_and_retries_401_and_429() {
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

        let all = FilterState {
            show_public: true,
            show_private: true,
            ..FilterState::default()
        };
        let res = store
            .query_workspace(&all)
            .await
            .unwrap_or_else(|_| std::process::abort());
        assert_eq!(res.total_count, 3);
    }

    #[tokio::test]
    async fn incremental_sync_stops_early_after_duplicate_threshold() {
        let store = BookmarkStore::open_in_memory()
            .await
            .unwrap_or_else(|_| std::process::abort());

        // First full sync seeds IDs 1 and 2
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

        // Second (incremental) sync returns 2 duplicate pages + a 3rd page that should NEVER be fetched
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
}
