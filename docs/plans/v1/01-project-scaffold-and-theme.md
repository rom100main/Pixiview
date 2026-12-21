# Milestone 1: Project Scaffold, Theme & Image HTTP Client

## Goal

Establish a clean, compiling Rust + GPUI Kit application shell following WaveCloud's project conventions, dark theme with Pixiv Blue (`#0096FA`) accent, extended GPUI Kit icon assets, and a Pixiv-compatible GPUI `HttpClient` so `i.pximg.net` images load without HTTP `403` errors.

## Scope & Deliverables

### 1. Cargo & Toolchain Configuration
- Create `Cargo.toml` (Rust edition `2024`, binary `pixiview` at `src/main.rs`) with initial dependencies:
  - UI & WebView: `gpui-kit`, `gpui-webview`, `gpui-pre-reqwest-client`, `wry`
  - Async & HTTP: `tokio` (`rt`, `rt-multi-thread`, `sync`, `time`), `reqwest` (`json`, `query`, `rustls`, `stream`), `futures`, `url`, `bytes`
  - Storage & Serialization: `turso`, `serde` (`derive`), `serde_json`, `dirs`
  - Crypto / PKCE (for M2): `base64`, `sha2`, `rand` (or `getrandom`)
  - Testing: `tempfile` (dev-dependency)
- Mirror WaveCloud's strict `[lints.clippy]` policy in `Cargo.toml`:
  - `pedantic = { level = "deny", priority = -1 }`
  - `nursery = { level = "deny", priority = -1 }`
  - `excessive_nesting = "deny"`
  - Panic-denial lints: `unwrap_used`, `expect_used`, `indexing_slicing`, `arithmetic_side_effects`, `unreachable`, `unimplemented`, `unchecked_time_subtraction`, `todo`, `string_slice`, `panic_in_result_fn`, `panic`, `exit`, `as_conversions`
- Add `clippy.toml` (`excessive-nesting-threshold = 6`), `rust-toolchain.toml`, and `.gitignore` (`/target`, `.DS_Store`, local DB/cache artifacts).
- Add dev/release build profiles matching WaveCloud (`debug = "line-tables-only"` for dev, `strip = true` for release).

### 2. GPUI Application Entrypoint & Platform Guards (`src/main.rs`)
- Platform initialization mirroring WaveCloud:
  - Windows: set `GPUI_DISABLE_DIRECT_COMPOSITION=true` before threads start so WebView2 renders properly in `gpui-webview`.
  - Linux: `gpui_kit::platform::linux(gpui_kit::WindowingModes::X11)`.
  - macOS / Windows: `gpui_kit::application()`.
- Configure `WindowOptions`:
  - Default maximized or `1440x900` centered, `window_min_size` (`960x640`).
  - `WindowDecorations::Client` with `TitleBar::title_bar_options()` and macOS `traffic_light_position` centered in the toolbar.
- Theme setup:
  - `gpui_kit::component::Theme::change(ThemeMode::Dark, None, cx);`
  - Apply **Pixiv Blue** semantic tokens via `Theme::update`:
    - `primary`: `#0096FA` (`rgb(0x0000_96FA)`)
    - `primary_hover`: `#0086E0` (`rgb(0x0000_86E0)`)
    - `primary_active`: `#0076C7` (`rgb(0x0000_76C7)`)
    - Wire `button_primary`, `button_primary_hover`, `button_primary_active` (and focus ring if appropriate) to the Pixiv Blue palette.

### 3. GPUI Kit Icons Extension (`AppAssets`)
- Use `gpui_kit::assets::icon_assets!(ExtraIcons, [...])` to extend built-in `gpui-kit` icons for all icons needed across v1:
  - Sync / refresh (`RefreshCw`), tag include (`Plus`), tag exclude (`Minus`), search (`Search`), sort (`ArrowUpDown`), sign-out (`LogOut`), user (`UserRound`), image placeholder (`Image`).
  - Only include icons not already present in `gpui_kit::assets::IconName` to keep the binary lean.
- Implement `AssetSource` on `AppAssets`, delegating first to `ExtraIcons` and falling back to `gpui_kit::assets::Assets`.

### 4. Pixiv-Aware GPUI `HttpClient` (`src/pixiv/image_http.rs`)
- Pixiv's image CDN (`i.pximg.net`, `s.pximg.net`) rejects requests without `Referer: https://www.pixiv.net/` (HTTP `403`).
- Implement a lightweight `PixivHttpClient` wrapping `reqwest_client::ReqwestClient` (from `gpui-pre-reqwest-client`) that implements GPUI's `HttpClient` trait:
  - Inspects outgoing request URI host; if host matches `*.pximg.net`, injects `Referer: https://www.pixiv.net/` (and an appropriate `User-Agent`).
  - Leaves all non-Pixiv requests untouched.
  - Provides a clean extension point for disk thumbnail caching in Milestone 6 (transparent cache lookup/write for `i.pximg.net` GET responses).
- Register it via `app.with_http_client(Arc::new(PixivHttpClient::new(...)))`.

### 5. Placeholder Shell (`src/ui/mod.rs`, `src/ui/shell.rs`)
- Minimal `WorkspaceView` GPUI entity rendering the `TitleBar` ("Pixiview") and an empty themed workspace body so the app launches and renders cleanly on day one.

## Verification

- `cargo build` compiles cleanly.
- `cargo fmt --check` passes.
- `cargo clippy --all-targets -- -D warnings` passes with zero warnings under the strict lints.
- Unit tests verify:
  - `pximg.net` host matching logic (allows `i.pximg.net`, `s.pximg.net`; rejects `evilpximg.net`, `pximg.net.evil.test`, HTTP scheme).
- Manual smoke check: `cargo run` opens a dark-themed Pixiview window with Pixiv Blue accent and native client-side title bar.
