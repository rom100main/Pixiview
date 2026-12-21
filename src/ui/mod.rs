//! Desktop UI workspace composed of isolated GPUI entities and pure modules.
mod shell;

use futures::StreamExt as _;
use gpui_kit::{Context, Task, Window};

use crate::auth::{LoginView, StoredSession, clear_session, load_session, save_session};
use crate::db::BookmarkStore;
use crate::pixiv::{AuthSession, PixivClient, RefreshToken};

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

/// Root desktop view for Pixiview.
pub struct WorkspaceView {
    client: PixivClient,
    #[allow(dead_code)]
    store: BookmarkStore,
    auth: AuthState,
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
        result: Result<AuthSession, crate::pixiv::ApiError>,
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

    fn apply_authenticated_session(&mut self, session: AuthSession, _cx: &mut Context<Self>) {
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
    }

    /// Signs out, clears persisted tokens, and reopens the Pixiv sign-in `WebView`.
    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auth.login_task = None;
        self.auth.auth_task = None;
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
