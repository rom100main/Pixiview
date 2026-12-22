//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
mod filters;
mod grid;
mod projection;
mod shell;
mod tag_panel;
mod toolbar;

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, ListAlignment, ListState, Subscription,
    Task, UniformListScrollHandle, Window, px,
};

use self::projection::{GRID_GAP_PX, compute_tile_px, grid_row_count};

use crate::auth::{LoginView, StoredSession, clear_session, load_session, save_session};
use crate::db::{BookmarkStore, FilterState, IllustCard, SortOrder, TagRow};
use crate::pixiv::{ApiError, AuthSession, PhpSessionId, PixivClient, RefreshToken, run_on_tokio};
use crate::sync::{SyncConfig, SyncProgress, run_bookmark_sync};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(160);
const TAG_SEARCH_DEBOUNCE: Duration = Duration::from_millis(160);
/// Symmetric `px_4` left + right padding (16px each) matching the header controls.
const GRID_HORIZONTAL_PADDING_PX: f32 = 32.0;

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

#[derive(Clone, Debug)]
struct RetryNotice {
    reason: String,
    attempt: usize,
    max_attempts: usize,
    retry_at: Instant,
}

#[derive(Default)]
struct SyncState {
    syncing: bool,
    fetched_count: usize,
    new_count: usize,
    phase: Option<String>,
    retry: Option<RetryNotice>,
    last_status: Option<String>,
    status: Option<String>,
    task: Option<Task<()>>,
    countdown_task: Option<Task<()>>,
}

impl SyncState {
    fn live_status(&self, now: Instant) -> Option<String> {
        if let Some(retry) = &self.retry {
            let remaining = retry.retry_at.checked_duration_since(now).map_or(0, |dur| {
                dur.as_secs()
                    .saturating_add(u64::from(dur.subsec_nanos() > 0))
            });
            let when = if remaining == 0 {
                "now".to_owned()
            } else {
                format!("in {remaining}s")
            };
            return Some(format!(
                "Retrying ({}/{}) {when}: {}",
                retry.attempt, retry.max_attempts, retry.reason
            ));
        }
        if self.syncing {
            return Some(
                self.phase
                    .clone()
                    .unwrap_or_else(|| "Syncing bookmarks…".to_owned()),
            );
        }
        self.last_status.clone()
    }

    fn toolbar_summary(&self, total_shown: usize, now: Instant) -> String {
        if self.syncing {
            let headline = self
                .live_status(now)
                .unwrap_or_else(|| "Syncing…".to_owned());
            if self.fetched_count > 0 {
                return format!(
                    "{headline} · {} fetched ({} new) · {total_shown} shown",
                    self.fetched_count, self.new_count
                );
            }
            return format!("{headline} · {total_shown} shown");
        }
        if let Some(last) = &self.last_status {
            return format!("{total_shown} bookmarks · {last}");
        }
        format!("{total_shown} bookmarks")
    }
}

struct BrowseState {
    filter: FilterState,
    illusts: Arc<[IllustCard]>,
    tags: Arc<[TagRow]>,
    total_count: usize,
    query_generation: Generation,
    query_task: Option<Task<()>>,
    search_debounce_task: Option<Task<()>>,
    tag_search_debounce_task: Option<Task<()>>,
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
            search_debounce_task: None,
            tag_search_debounce_task: None,
            status: None,
        }
    }
}

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    client: PixivClient,
    store: BookmarkStore,
    window_handle: AnyWindowHandle,
    auth: AuthState,
    sync: SyncState,
    browse: BrowseState,
    search_input: Entity<InputState>,
    tag_search_input: Entity<InputState>,
    sort_select: Entity<SelectState<Vec<&'static str>>>,
    tag_list_scroll: UniformListScrollHandle,
    content_scroll: ListState,
    synced_grid_rows: usize,
    last_tile_px: f32,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
    #[must_use]
    pub fn new(
        client: PixivClient,
        store: BookmarkStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search bookmarks (title, artist, caption, tags)…")
        });
        let tag_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter tags (Japanese or English)…")
        });

        let sort_labels: Vec<&'static str> =
            SortOrder::ALL.iter().map(|sort| sort.label()).collect();
        let sort_select =
            cx.new(|cx| SelectState::new(sort_labels, Some(IndexPath::default()), window, cx));

        let search_sub = cx.subscribe_in(&search_input, window, Self::on_search_input_event);
        let tag_search_sub =
            cx.subscribe_in(&tag_search_input, window, Self::on_tag_search_input_event);
        let sort_sub = cx.subscribe_in(&sort_select, window, Self::on_sort_select_event);

        Self {
            client,
            store,
            window_handle: window.window_handle(),
            auth: AuthState::default(),
            sync: SyncState::default(),
            browse: BrowseState::default(),
            search_input,
            tag_search_input,
            sort_select,
            tag_list_scroll: UniformListScrollHandle::new(),
            content_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_grid_rows: 0,
            last_tile_px: 180.0,
            _subscriptions: vec![search_sub, tag_search_sub, sort_sub],
        }
    }

    fn on_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => {
                self.browse.search_debounce_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.browse.filter.search_query != value {
                            this.browse.filter.search_query = value;
                            this.on_filter_changed(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => {
                self.browse.search_debounce_task = None;
                if self.browse.filter.search_query != value {
                    self.browse.filter.search_query = value;
                    self.on_filter_changed(cx);
                }
            }
            _ => {}
        }
    }

    fn on_tag_search_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => {
                self.browse.tag_search_debounce_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TAG_SEARCH_DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.browse.filter.tag_search_query != value {
                            this.browse.filter.tag_search_query = value;
                            this.on_filter_changed(cx);
                        }
                    });
                }));
            }
            InputEvent::PressEnter { .. } => {
                self.browse.tag_search_debounce_task = None;
                if self.browse.filter.tag_search_query != value {
                    self.browse.filter.tag_search_query = value;
                    self.on_filter_changed(cx);
                }
            }
            _ => {}
        }
    }

    fn on_sort_select_event(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&sort) = SortOrder::ALL.iter().find(|sort| sort.label() == *label)
            && self.browse.filter.sort != sort
        {
            self.browse.filter.sort = sort;
            self.on_filter_changed(cx);
        }
    }

    pub(super) fn sync_content_list(&mut self, window: &Window) {
        let viewport_width: f32 = window.viewport_size().width.into();
        let available_width = (viewport_width - GRID_HORIZONTAL_PADDING_PX).max(0.0);
        let tile_px = compute_tile_px(available_width, GRID_GAP_PX);
        let row_count = grid_row_count(self.browse.illusts.len());
        let tile_changed = (tile_px - self.last_tile_px).abs() >= 0.5;

        if row_count != self.synced_grid_rows || tile_changed {
            let old_end = 1_usize.saturating_add(self.synced_grid_rows);
            self.content_scroll.splice(1..old_end, row_count);
            self.synced_grid_rows = row_count;
            self.last_tile_px = tile_px;
        }
    }

    pub(super) fn on_filter_changed(&mut self, cx: &mut Context<Self>) {
        self.schedule_query(cx);
        cx.notify();
    }

    pub(super) fn toggle_include_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_include_tag(name);
        self.on_filter_changed(cx);
    }

    pub(super) fn toggle_exclude_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.browse.filter.toggle_exclude_tag(name);
        self.on_filter_changed(cx);
    }

    /// Resets all search, sort, checkbox, and tag filters back to v1 defaults.
    pub fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse.search_debounce_task = None;
        self.browse.tag_search_debounce_task = None;
        self.browse.filter.reset();
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tag_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.sort_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::default()), window, cx);
        });
        self.on_filter_changed(cx);
    }

    /// Attempts to restore a saved Pixiv session from disk.
    ///
    /// Returns
    /// - `true` when a saved refresh token was found and background refresh has been started,
    /// - `false` when interactive sign-in is needed.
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
        if stored.php_session_id.is_none() {
            let _ = clear_session();
            self.auth.status = Some(
                "Sign in again to capture your Pixiv web session for user bookmark tags."
                    .to_owned(),
            );
            return false;
        }
        self.schedule_query(cx);
        self.refresh_with_token(stored.refresh_token, stored.php_session_id, window, cx);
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
        let php_session_id = self
            .auth
            .login
            .as_ref()
            .and_then(|login| login.php_session_id(cx));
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
                    Ok(mut session) => {
                        session.php_session_id = php_session_id;
                        this.apply_authenticated_session(session, cx);
                    }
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
        php_session_id: Option<PhpSessionId>,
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
            let result = client.refresh_session(&refresh_token).await.map(|mut s| {
                if s.php_session_id.is_none() {
                    s.php_session_id = php_session_id;
                }
                s
            });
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
            php_session_id: session.php_session_id.clone(),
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
        self.sync.phase = Some("Starting sync…".to_owned());
        self.sync.retry = None;
        self.sync.countdown_task = None;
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
                this.sync.retry = None;
                this.sync.countdown_task = None;
                this.sync.task = None;
                cx.notify();
            });
        }));
    }

    fn start_retry_countdown(&mut self, retry_at: Instant, cx: &Context<Self>) {
        self.sync.countdown_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.sync.retry.is_some()
                            && retry_at.checked_duration_since(Instant::now()).is_some()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn handle_sync_event(&mut self, event: SyncProgress, cx: &mut Context<Self>) -> bool {
        match event {
            SyncProgress::Phase(phase) => {
                self.sync.phase = Some(phase);
                self.sync.retry = None;
                self.sync.countdown_task = None;
                cx.notify();
                true
            }
            SyncProgress::Retrying {
                reason,
                attempt,
                max_attempts,
                retry_at,
            } => {
                self.sync.retry = Some(RetryNotice {
                    reason,
                    attempt,
                    max_attempts,
                    retry_at,
                });
                self.start_retry_countdown(retry_at, cx);
                cx.notify();
                true
            }
            SyncProgress::BatchSaved { fetched, new_count } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                self.schedule_query(cx);
                cx.notify();
                true
            }
            SyncProgress::SessionRefreshed(session) => {
                let stored = StoredSession {
                    refresh_token: session.refresh_token.clone(),
                    php_session_id: session.php_session_id.clone(),
                    user: session.user.clone(),
                };
                let _ = save_session(&stored);
                self.auth.session = Some(session);
                true
            }
            SyncProgress::ReauthRequired(reason) => {
                self.request_reconnect(reason, cx);
                false
            }
            SyncProgress::Completed { fetched, new_count } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.sync.syncing = false;
                self.sync.phase = None;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                self.sync.status = None;
                self.sync.last_status = Some(if new_count > 0 {
                    format!("Last sync: +{new_count} new ({fetched} checked)")
                } else {
                    format!("Last sync: up to date ({fetched} checked)")
                });
                self.schedule_query(cx);
                cx.notify();
                false
            }
            SyncProgress::Failed(message) => {
                self.sync.syncing = false;
                self.sync.phase = None;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                self.sync.last_status = Some(format!("Last sync failed: {message}"));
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

    fn request_reconnect(&mut self, reason: String, cx: &Context<Self>) {
        self.sync.task = None;
        self.sync.countdown_task = None;
        self.sync.syncing = false;
        self.sync.phase = None;
        self.sync.retry = None;
        self.auth.session = None;
        self.auth.restoring = false;
        self.auth.generation.advance();
        let _ = clear_session();

        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.start_login(window, cx);
                    this.auth.status = Some(reason);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Signs out, clears persisted tokens, and reopens the Pixiv sign-in `WebView`.
    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auth.login_task = None;
        self.auth.auth_task = None;
        self.sync.task = None;
        self.sync.countdown_task = None;
        self.sync.syncing = false;
        self.sync.fetched_count = 0;
        self.sync.new_count = 0;
        self.sync.phase = None;
        self.sync.retry = None;
        self.sync.last_status = None;
        self.sync.status = None;
        self.browse.query_task = None;
        self.browse.search_debounce_task = None;
        self.browse.tag_search_debounce_task = None;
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{RetryNotice, SyncState};

    #[test]
    fn formats_live_retry_countdown_phase_and_last_status() {
        let now = Instant::now();
        let retry_at = now.checked_add(Duration::from_secs(14)).unwrap_or(now);

        let mut state = SyncState {
            syncing: true,
            fetched_count: 90,
            new_count: 5,
            phase: Some("Syncing public bookmarks…".to_owned()),
            ..SyncState::default()
        };
        assert_eq!(
            state.toolbar_summary(42, now),
            "Syncing public bookmarks… · 90 fetched (5 new) · 42 shown"
        );

        state.retry = Some(RetryNotice {
            reason: "Rate limited by Pixiv".to_owned(),
            attempt: 2,
            max_attempts: 4,
            retry_at,
        });
        assert_eq!(
            state.live_status(now).as_deref(),
            Some("Retrying (2/4) in 14s: Rate limited by Pixiv")
        );

        state.syncing = false;
        state.retry = None;
        state.phase = None;
        state.last_status = Some("Last sync: +5 new (90 checked)".to_owned());
        assert_eq!(
            state.toolbar_summary(42, now),
            "42 bookmarks · Last sync: +5 new (90 checked)"
        );
    }
}
