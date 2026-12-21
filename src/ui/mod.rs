//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
mod shell;

use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{Context, Task, Window};

use crate::auth::{LoginView, StoredSession, clear_session, load_session, save_session};
use crate::db::{BookmarkStore, FilterState, IllustCard, TagRow};
use crate::pixiv::{ApiError, AuthSession, PixivClient, RefreshToken, run_on_tokio};
use crate::sync::{SyncConfig, SyncProgress, run_bookmark_sync};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Generation(pub u64);

impl Generation {
    #[must_use]
    pub const fn bump(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }

    pub const fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}

#[derive(Default)]
struct AuthState {
    session: Option<AuthSession>,
    login: Option<LoginView>,
    login_task: Option<Task<()>>,
    auth_task: Option<Task<()>>,
    restoring: bool,
    status: Option<String>,
    generation: Generation,
}

#[derive(Default)]
struct SyncState {
    syncing: bool,
    fetched_count: usize,
    new_count: usize,
    status: Option<String>,
    task: Option<Task<()>>,
}

struct BrowseState {
    filter: FilterState,
    #[allow(dead_code)]
    illusts: Arc<[IllustCard]>,
    #[allow(dead_code)]
    tags: Arc<[TagRow]>,
    total_count: usize,
    query_generation: Generation,
    query_task: Option<Task<()>>,
    status: Option<String>,
}

impl Default for BrowseState {
    fn default() -> Self {
        Self {
            filter: FilterState::default(),
            illusts: Arc::from([]),
            tags: Arc::from([]),
            total_count: 0,
            query_generation: Generation::default(),
            query_task: None,
            status: None,
        }
    }
}

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    client: PixivClient,
    store: BookmarkStore,
    auth: AuthState,
    sync: SyncState,
    browse: BrowseState,
}

impl WorkspaceView {
    #[must_use]
    pub fn new(
        client: PixivClient,
        store: BookmarkStore,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            client,
            store,
            auth: AuthState::default(),
            sync: SyncState::default(),
            browse: BrowseState::default(),
        }
    }

    /// Attempts to restore a saved Pixiv session from disk.
    ///
    /// Returns `true` when a saved refresh token was found and background
    /// refresh has been started; returns `false` when interactive sign-in is needed.
    pub fn restore_saved_session(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let saved = match load_session() {
            Ok(saved) => saved,
            Err(error) => {
                self.auth.status = Some(error.to_string());
                cx.notify();
                return false;
            }
        };
        let Some(stored) = saved else {
            return false;
        };
        self.schedule_query(cx);
        self.refresh_with_token(stored.refresh_token, window, cx);
        true
    }

    /// Opens the embedded Pixiv `OAuth2` PKCE sign-in `WebView`.
    pub fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auth.auth_task = None;
        self.auth.restoring = false;
        let (login, mut codes) = match LoginView::new(window, cx) {
            Ok(pair) => pair,
            Err(error) => {
                self.auth.login = None;
                self.auth.status = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let verifier = login.code_verifier().to_owned();
        self.auth.login = Some(login);
        self.auth.status = None;
        self.auth.login_task = Some(cx.spawn(async move |this, cx| {
            if let Some(code) = codes.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.complete_oauth_login(code, verifier, cx);
                });
            }
        }));
        cx.notify();
    }

    fn complete_oauth_login(&mut self, code: String, verifier: String, cx: &mut Context<Self>) {
        if let Some(login) = &mut self.auth.login {
            login.set_visible(false, cx);
        }
        self.auth.login = None;
        self.auth.login_task = None;
        self.auth.restoring = true;
        self.auth.status = None;
        let generation = self.auth.generation.bump();
        let client = self.client.clone();
        cx.notify();

        self.auth.auth_task = Some(cx.spawn(async move |this, cx| {
            let result = client.exchange_authorization_code(&code, &verifier).await;
            let _ = this.update(cx, |this, cx| {
                if this.auth.generation != generation {
                    return;
                }
                this.auth.restoring = false;
                match result {
                    Ok(session) => this.apply_authenticated_session(session, cx),
                    Err(error) => {
                        this.auth.status = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refresh_with_token(
        &mut self,
        refresh_token: RefreshToken,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.auth.restoring = true;
        self.auth.status = None;
        let generation = self.auth.generation.bump();
        let client = self.client.clone();
        let window_handle = window.window_handle();
        cx.notify();

        self.auth.auth_task = Some(cx.spawn(async move |this, cx| {
            let result = client.refresh_session(&refresh_token).await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.handle_refresh_result(generation, result, window, cx);
                });
            });
        }));
    }

    fn handle_refresh_result(
        &mut self,
        generation: Generation,
        result: Result<AuthSession, ApiError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.auth.generation != generation {
            return;
        }
        self.auth.restoring = false;
        match result {
            Ok(session) => self.apply_authenticated_session(session, cx),
            Err(error) if error.requires_reauth() => {
                let _ = clear_session();
                self.start_login(window, cx);
            }
            Err(error) => {
                self.auth.status = Some(error.to_string());
            }
        }
        cx.notify();
    }

    fn apply_authenticated_session(&mut self, session: AuthSession, cx: &mut Context<Self>) {
        let stored = StoredSession {
            refresh_token: session.refresh_token.clone(),
            user: session.user.clone(),
        };
        if let Err(error) = save_session(&stored) {
            self.auth.status = Some(error.to_string());
        } else {
            self.auth.status = None;
        }
        self.auth.session = Some(session);
        self.schedule_query(cx);
        self.start_sync(cx);
    }

    /// Starts a background Pixiv bookmark sync unless one is already running.
    pub fn start_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync.syncing {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        self.sync.syncing = true;
        self.sync.fetched_count = 0;
        self.sync.new_count = 0;
        self.sync.status = None;
        cx.notify();

        let (progress_tx, mut progress_rx) = mpsc::unbounded();
        let client = self.client.clone();
        let store = self.store.clone();
        let worker = cx.spawn(async move |_, _| {
            let _ = run_on_tokio(async move {
                run_bookmark_sync(&client, &store, session, SyncConfig::default(), progress_tx)
                    .await;
            })
            .await;
        });

        self.sync.task = Some(cx.spawn(async move |this, cx| {
            let _worker_guard = worker;
            while let Some(event) = progress_rx.next().await {
                let should_continue = this
                    .update(cx, |this, cx| this.handle_sync_event(event, cx))
                    .unwrap_or(false);
                if !should_continue {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.sync.syncing = false;
                this.sync.task = None;
                cx.notify();
            });
        }));
    }

    fn handle_sync_event(&mut self, event: SyncProgress, cx: &mut Context<Self>) -> bool {
        match event {
            SyncProgress::BatchSaved { fetched, new_count } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.schedule_query(cx);
                cx.notify();
                true
            }
            SyncProgress::SessionRefreshed(session) => {
                let stored = StoredSession {
                    refresh_token: session.refresh_token.clone(),
                    user: session.user.clone(),
                };
                let _ = save_session(&stored);
                self.auth.session = Some(session);
                true
            }
            SyncProgress::Completed { fetched, new_count } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.sync.syncing = false;
                self.sync.status = None;
                self.schedule_query(cx);
                cx.notify();
                false
            }
            SyncProgress::Failed(message) => {
                self.sync.syncing = false;
                self.sync.status = Some(message);
                cx.notify();
                false
            }
        }
    }

    /// Queries the local Turso database for the current filter state off the UI thread.
    pub fn schedule_query(&mut self, cx: &Context<Self>) {
        let generation = self.browse.query_generation.bump();
        let store = self.store.clone();
        let filter = self.browse.filter.clone();

        self.browse.query_task = Some(cx.spawn(async move |this, cx| {
            let result = run_on_tokio(async move {
                store
                    .query_workspace(&filter)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .and_then(|inner| inner);

            let _ = this.update(cx, |this, cx| {
                if this.browse.query_generation != generation {
                    return;
                }
                match result {
                    Ok(res) => {
                        this.browse.illusts = Arc::from(res.illusts);
                        this.browse.tags = Arc::from(res.tags);
                        this.browse.total_count = res.total_count;
                        this.browse.status = None;
                    }
                    Err(error) => {
                        this.browse.status = Some(error);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Signs out, clears persisted tokens, and reopens the Pixiv sign-in `WebView`.
    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auth.login_task = None;
        self.auth.auth_task = None;
        self.sync.task = None;
        self.sync.syncing = false;
        self.sync.fetched_count = 0;
        self.sync.status = None;
        self.browse.query_task = None;
        self.browse.query_generation.advance();

        if let Some(login) = &mut self.auth.login {
            login.set_visible(false, cx);
        }
        self.auth.login = None;
        self.auth.session = None;
        self.auth.restoring = false;
        self.auth.status = None;
        self.auth.generation.advance();
        let _ = clear_session();
        self.start_login(window, cx);
    }
}
