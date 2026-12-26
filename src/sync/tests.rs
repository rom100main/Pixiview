use std::collections::VecDeque;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc;

use super::state::{
    FULL_SYNC_COMPLETED_KEY, WEB_TAGS_FULL_SYNC_COMPLETED_KEY, resume_next_url_key,
    resume_web_tags_offset_key,
};
use super::{BookmarkApi, SyncConfig, SyncProgress, run_bookmark_sync};
use crate::db::{BookmarkStore, FilterState};
use crate::pixiv::{
    AccessToken, ApiError, AuthSession, BookmarkPage, BookmarkRestrict, PhpSessionId, PixivAccount,
    PixivIllust, PixivImageUrls, PixivMetaSinglePage, PixivTag, PixivUser, PixivUserProfileImages,
    RefreshToken, UserPreviewsPage, WebBookmarkTagEntry, WebBookmarkTagsPage,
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

    fn fetch_following_page(
        &self,
        _access_token: &AccessToken,
        _user_id: i64,
        _restrict: BookmarkRestrict,
        _next_url: Option<&str>,
    ) -> impl Future<Output = Result<UserPreviewsPage, ApiError>> + Send {
        std::future::ready(Ok(UserPreviewsPage::default()))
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
            is_premium: false,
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
        is_bookmarked: true,
        visible: true,
        x_restrict: 0,
        illust_ai_type: 1,
        image_urls: PixivImageUrls {
            square_medium: format!("https://i.pximg.net/c/360x360_70/{id}_square1200.jpg"),
            medium: format!("https://i.pximg.net/c/540x540_70/{id}_master1200.jpg"),
            large: None,
        },
        meta_single_page: PixivMetaSinglePage::default(),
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
    let index = store
        .load_index()
        .await
        .unwrap_or_else(|_| std::process::abort());
    let res = index.query(&filter);
    assert_eq!(res.illust_indices.len(), 3);
    assert!(res.unfiltered_tags.iter().any(|entry| {
        index
            .tag(entry.tag_idx)
            .is_some_and(|meta| meta.name == "my-wallpapers")
            && entry.count == 1
    }));
    assert!(res.unfiltered_tags.iter().any(|entry| {
        index
            .tag(entry.tag_idx)
            .is_some_and(|meta| meta.name == "secret-folder")
            && entry.count == 1
    }));

    filter.toggle_include_tag("my-wallpapers");
    let by_user_tag = index.query(&filter);
    let ids: Vec<i64> = by_user_tag
        .illust_indices
        .iter()
        .filter_map(|&idx| index.illust(idx).map(|c| c.id))
        .collect();
    assert_eq!(ids, vec![10]);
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

    let index = store
        .load_index()
        .await
        .unwrap_or_else(|_| std::process::abort());
    let res = index.query(&FilterState::default());
    let ids: Vec<i64> = res
        .illust_indices
        .iter()
        .filter_map(|&idx| index.illust(idx).map(|c| c.id))
        .collect();
    assert_eq!(ids, vec![10, 11]);
    assert!(res.unfiltered_tags.iter().any(|entry| {
        index
            .tag(entry.tag_idx)
            .is_some_and(|meta| meta.name == "tag-page-1")
    }));
    assert!(res.unfiltered_tags.iter().any(|entry| {
        index
            .tag(entry.tag_idx)
            .is_some_and(|meta| meta.name == "tag-page-2")
    }));
}

#[tokio::test]
async fn closing_during_incremental_fast_sync_keeps_next_launch_incremental() {
    let dir = tempfile::tempdir().unwrap_or_else(|_| std::process::abort());
    let db_path = dir.path().join("pixiview.db");

    // 1. Complete initial full sync on disk
    {
        let store = BookmarkStore::open(&db_path)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let initial_api = MockApi::new(
            vec![Ok(BookmarkPage {
                illusts: vec![test_illust(1, "One"), test_illust(2, "Two")],
                next_url: None,
            })],
            vec![],
        )
        .with_web_pages(
            vec![Ok(WebBookmarkTagsPage {
                works_count: 2,
                total: 2,
                entries: vec![
                    WebBookmarkTagEntry {
                        illust_id: 1,
                        tags: vec!["fav".to_owned()],
                    },
                    WebBookmarkTagEntry {
                        illust_id: 2,
                        tags: Vec::new(),
                    },
                ],
            })],
            vec![],
        );
        let (tx, rx) = mpsc::unbounded();
        run_bookmark_sync(&initial_api, &store, test_session(1), fast_config(), tx).await;
        let events: Vec<SyncProgress> = rx.collect().await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::Completed { .. }))
        );
    }

    // 2. Reopen DB, start an incremental fast sync check, and abort mid-flight (app closed)
    {
        let store = BookmarkStore::open(&db_path)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let interrupted_api = MockApi::new(
            vec![
                Ok(BookmarkPage {
                    illusts: vec![test_illust(1, "One")],
                    next_url: Some(
                        "https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=200"
                            .to_owned(),
                    ),
                }),
                Err(ApiError::HttpStatus {
                    code: 503,
                    detail: None,
                }),
            ],
            vec![],
        );
        let (tx, rx) = mpsc::unbounded();
        run_bookmark_sync(&interrupted_api, &store, test_session(1), fast_config(), tx).await;
        let events: Vec<SyncProgress> = rx.collect().await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SyncProgress::Failed(_)))
        );
    }

    // 3. Reopen DB again: must still run incremental fast sync check (NOT full resync)
    let store = BookmarkStore::open(&db_path)
        .await
        .unwrap_or_else(|_| std::process::abort());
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
            .unwrap_or_else(|_| std::process::abort())
            .as_deref(),
        Some("1")
    );

    let next_api = MockApi::new(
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
                illusts: vec![test_illust(3, "Should Not Be Reached In Fast Check")],
                next_url: None,
            }),
        ],
        vec![],
    )
    .with_web_pages(
        vec![
            Ok(WebBookmarkTagsPage {
                works_count: 100,
                total: 500,
                entries: vec![WebBookmarkTagEntry {
                    illust_id: 1,
                    tags: vec!["fav".to_owned()],
                }],
            }),
            Ok(WebBookmarkTagsPage {
                works_count: 100,
                total: 500,
                entries: vec![WebBookmarkTagEntry {
                    illust_id: 2,
                    tags: Vec::new(),
                }],
            }),
            Ok(WebBookmarkTagsPage {
                works_count: 100,
                total: 500,
                entries: vec![WebBookmarkTagEntry {
                    illust_id: 999,
                    tags: vec!["should-not-be-reached".to_owned()],
                }],
            }),
        ],
        vec![],
    );

    let (tx, rx) = mpsc::unbounded();
    run_bookmark_sync(&next_api, &store, test_session(1), fast_config(), tx).await;
    let events: Vec<SyncProgress> = rx.collect().await;
    assert!(events.iter().any(|event| matches!(
        event,
        SyncProgress::Completed {
            fetched: 2,
            new_count: 0
        }
    )));
    assert_eq!(next_api.public_pages.lock().ok().map(|g| g.len()), Some(1));
    assert_eq!(
        next_api.web_public_pages.lock().ok().map(|g| g.len()),
        Some(1)
    );
}
