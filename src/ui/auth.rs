//! Pixiv authentication lifecycle, session restore, reconnect, and sign-out for [`AppServices`].
use futures::StreamExt as _;
use gpui_kit::{Context, Task, Window};

use super::Generation;
use super::events::AppEvent;
use super::services::AppServices;
use crate::auth::{LoginView, StoredSession, clear_session, load_session, save_session};
use crate::pixiv::{ApiError, AuthSession, PhpSessionId, RefreshToken};

#[derive(Default)]
pub struct AuthState {
    pub session: Option<AuthSession>,
    pub login: Option<LoginView>,
    pub login_task: Option<Task<()>>,
    pub auth_task: Option<Task<()>>,
    pub restoring: bool,
    pub status: Option<String>,
    pub generation: Generation,
}

impl AppServices {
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
                cx.emit(AppEvent::SessionUpdated);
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
            cx.emit(AppEvent::SessionUpdated);
            return false;
        }
        self.schedule_index_reload(cx);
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
                cx.emit(AppEvent::SessionUpdated);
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
        cx.emit(AppEvent::SessionUpdated);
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
        cx.emit(AppEvent::SessionUpdated);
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
                        cx.emit(AppEvent::SessionUpdated);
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
        cx.emit(AppEvent::SessionUpdated);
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
                cx.emit(AppEvent::SessionUpdated);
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
        self.schedule_index_reload(cx);
        self.start_sync(cx);
        cx.emit(AppEvent::SessionAuthenticated);
        cx.notify();
    }

    pub fn request_reconnect(&mut self, reason: String, cx: &mut Context<Self>) {
        self.sync.task = None;
        self.sync.countdown_task = None;
        self.sync.syncing = false;
        self.sync.phase = None;
        self.sync.retry = None;
        self.auth.session = None;
        self.auth.restoring = false;
        self.auth.generation.advance();
        self.client.clear_auth_caches();
        let _ = clear_session();
        cx.emit(AppEvent::SessionUpdated);

        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.start_login(window, cx);
                    this.auth.status = Some(reason);
                    cx.emit(AppEvent::SessionUpdated);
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
        self.index_task = None;
        self.index_generation.advance();
        self.followed_artists = std::sync::Arc::from([]);
        self.followed_overrides.clear();
        self.read_cache.clear();

        if let Some(login) = &mut self.auth.login {
            login.set_visible(false, cx);
        }
        self.auth.login = None;
        self.auth.session = None;
        self.auth.restoring = false;
        self.auth.status = None;
        self.auth.generation.advance();
        self.client.clear_auth_caches();
        let _ = clear_session();
        cx.emit(AppEvent::SessionSignedOut);
        self.start_login(window, cx);
    }
}
