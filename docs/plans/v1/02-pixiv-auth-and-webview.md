# Milestone 2: Pixiv Authentication & Embedded GPUI WebView

## Goal

Allow users to sign in to Pixiv directly inside Pixiview using an embedded `gpui-webview` (`wry`) browser via Pixiv's OAuth2 PKCE flow, securely persist the refresh token locally, and automatically restore sessions on subsequent app launches.

## How Pixiv Auth Works

Unlike SoundCloud (which sets an `oauth_token` cookie read from the webview), Pixiv's App API (`app-api.pixiv.net`) uses **OAuth2 PKCE**:
1. Generate a cryptographically random `code_verifier` (base64url) and `code_challenge = BASE64URL(SHA256(code_verifier))`.
2. Open the Pixiv OAuth login URL in the embedded WebView:
   ```text
   https://app-api.pixiv.net/web/v1/login?code_challenge=<CHALLENGE>&code_challenge_method=S256&client=pixiv-android
   ```
3. The user completes Pixiv's sign-in (including email/password, CAPTCHA, 2FA, or social OAuth popups).
4. On success, Pixiv redirects to:
   ```text
   pixiv://account/login?code=<AUTH_CODE>&via=login
   ```
   (or `https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback?code=<AUTH_CODE>`).
5. Intercept the callback URL in `wry`'s `with_navigation_handler`, extract `code`, block the external `pixiv://` scheme from handing off to the OS, and send `code` over an async channel to the GPUI entity.
6. Exchange `code` + `code_verifier` via `POST https://oauth.secure.pixiv.net/auth/token` to obtain `access_token`, `refresh_token`, `expires_in`, and the authenticated `user` (`id`, `name`, `account`, `profile_image_urls`).

## Scope & Deliverables

### 1. PKCE & Callback Parsing (`src/auth/pkce.rs`)
- Pure, unit-tested module:
  - `PkceChallenge { verifier: String, challenge: String }` generated from 32 random bytes using URL-safe unpadded base64 and SHA-256.
  - `build_login_url(&PkceChallenge) -> Url` targeting `https://app-api.pixiv.net/web/v1/login`.
  - `extract_auth_code(raw_url: &str) -> Option<String>` matching both `pixiv://account/login` and `https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback` and extracting non-empty `code` query parameter.

### 2. Embedded Sign-In WebView (`src/auth/login.rs`)
- Follow WaveCloud's `LoginView` architecture closely:
  - Ephemeral incognito `WebContext` (`WebViewBuilder::new_with_web_context(&mut web_context).with_incognito(true)`).
  - Strict navigation handler (`is_allowed_navigation_url`):
    - First checks `extract_auth_code(&url)`: if matched, sends the code through a `futures::channel::mpsc::UnboundedSender<String>` (or oneshot-guarded sender) and returns `false` so the WebView doesn't navigate to `pixiv://`.
    - Otherwise allows only safe HTTPS domain URLs plus `about:blank`, `about:srcdoc`, and `blob:https://...` (so Pixiv's login widgets, reCAPTCHA/Turnstile, and Google/Apple OAuth iframes work while blocking `http://`, `file://`, `javascript:`, IP literals, and userinfo URLs).
  - Download handler: blocks all downloads (`with_download_started_handler(|_, _| false)`).
  - Popup handler (`with_new_window_req_handler`): allows only `about:blank` and safe HTTPS URLs (for Google/Apple/X sign-in popups).
  - Apply `webview.set_theme(wry::Theme::Dark)`.
  - Expose `view(&self) -> Entity<WebView>` and `set_visible(&mut self, visible: bool, cx: &App)` for clean lifecycle management.

### 3. OAuth Token Exchange & Refresh (`src/pixiv/types.rs`, `src/pixiv/client.rs` — Auth Subset)
- Redacted token newtypes (`AccessToken`, `RefreshToken`) whose `Debug` impl prints `[REDACTED]` (never leaking secrets to logs).
- `AuthSession { access_token, refresh_token, expires_at, user: PixivAccount }` where `PixivAccount` stores `id: i64`, `name: String`, `account: String`, `avatar_url: Option<String>`.
- Implement `exchange_authorization_code(code, code_verifier)` and `refresh_session(refresh_token)` against `https://oauth.secure.pixiv.net/auth/token`:
  - Form payload: `client_id`, `client_secret`, `grant_type` (`authorization_code` or `refresh_token`), `include_policy=true`, plus `code` + `code_verifier` + `redirect_uri=https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback` (for auth code) or `refresh_token` (for refresh).
  - Include Pixiv Android `User-Agent` and `App-OS` / `App-OS-Version` headers.

### 4. Secure Local Session Persistence (`src/auth/token_store.rs`)
- Mirror WaveCloud's `token_store.rs` pattern:
  - Store at `dirs::data_local_dir()/Pixiview/session.json` (contains `refresh_token` + cached `PixivAccount`).
  - Enforce `0o700` on parent directory and `0o600` on the session file on Unix.
  - Provide `load_session()`, `save_session(&StoredSession)`, and `clear_session()`.

### 5. Auth Lifecycle in `WorkspaceView` (`src/ui/mod.rs`, `src/ui/shell.rs`)
- On launch:
  1. Attempt `load_session()`.
  2. If a saved `refresh_token` exists, call `refresh_session` in background (using `Generation` guard to prevent stale updates).
  3. On success, transition to authenticated workspace state (and trigger automatic bookmark sync in Milestone 4).
  4. If no saved session exists or refresh fails with `Unauthorized` / invalid grant, clear the stale token and open `LoginView` directly in the window.
- When `LoginView` captures an auth `code`, close/drop the WebView, exchange the code for tokens, persist the session, and enter the authenticated workspace (triggering automatic bookmark sync in Milestone 4).
- Include a compact account / sign-out button in the `TitleBar` (clear stored token, reset auth state, return to `LoginView`) and a retry button if WebView init or token exchange fails.

## Verification

- Unit tests in `src/auth/pkce.rs`:
  - Verifier/challenge format (valid base64url, no padding, deterministic S256 check against RFC 7636 test vector).
  - Callback URL extraction for `pixiv://account/login?code=...`, `https://app-api.pixiv.net/web/v1/users/auth/pixiv/callback?code=...`, and rejection of unrelated/empty-code URLs.
- Unit tests in `src/auth/login.rs`:
  - Navigation and popup allowlist/blocklist tests (HTTPS + OAuth/captcha domains allowed; `http://`, `file://`, `javascript:`, IP literals, `mailto:` blocked).
- Unit tests in `src/auth/token_store.rs`:
  - Round-trip save/load/clear in `tempfile::tempdir()` and Unix `0o600` / `0o700` permission verification.
- Unit tests in `src/pixiv/types.rs`:
  - Token `Debug` redaction and OAuth JSON response deserialization.
- Manual smoke check: launch app → Pixiv login page loads in embedded WebView → sign in → callback intercepted → tokens persisted → relaunch skips login and restores session automatically.
