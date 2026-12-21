# Pixiview v1 Implementation Plan

Desktop application built in Rust with **GPUI Kit**, **GPUI WebView**, and **Turso** (local embedded SQLite) to browse, search, and filter Pixiv bookmarks.

## Reference Architecture

This plan synthesizes patterns from two reference repositories:

- **[WaveCloud](https://github.com/rom100main/WaveCloud)** — Rust + GPUI Kit desktop architecture:
  - Edition 2024, strict panic-free Clippy lints (`pedantic`, `nursery`, `unwrap_used = "deny"`, `expect_used = "deny"`, `indexing_slicing = "deny"`, etc.).
  - `gpui-kit` shell with custom `TitleBar`, `ThemeMode::Dark`, custom product primary color, and `icon_assets!` icon extension.
  - `gpui-webview` (`wry`) ephemeral incognito sign-in with strict URL/navigation filtering and `0o600` private token persistence.
  - Shared Tokio runtime with `AbortOnDrop` cancellation guards, `Generation` counters for stale async responses, and pure projection modules separated from GPUI entities.
- **[pixiv-bookmarks-visualizer](https://github.com/rayriffy/pixiv-bookmarks-visualizer)** — Pixiv App API & local SQLite bookmark indexing:
  - Pixiv App API (`app-api.pixiv.net/v1/user/bookmarks/illust`) for both `public` and `private` bookmarks with `Accept-Language: en-US` for translated tags.
  - Normalized SQLite schema (`illusts`, `users`, `tags`, `illust_tags`) with indexed filtering on bookmark visibility, AI type (`illust_ai_type == 2`), and age rating (`x_restrict`).
  - Dynamic tag frequency counts scoped to the currently active filter set, plus `Referer: https://www.pixiv.net/` image fetching and disk caching.

## Confirmed v1 Decisions

| Area | Decision |
| --- | --- |
| **Layout** | Vertical stack: top bar → filter checkboxes → tag search + scrollable virtualized tag list → 6-wide virtualized illustration grid |
| **Illustration click** | No click action in v1 (deferred to v2) |
| **Main search scope** | Matches title, artist (name/account), caption, and tags (Japanese + translated) |
| **Tag counts & sort** | Sorted by usage count descending; counts update dynamically based on active filters |
| **Checkboxes (7)** | `Public`, `Private`, `Non-AI`, `AI`, `Safe`, `R-18`, `R-18G` — default checked: **`Public`**, **`Non-AI`**, **`Safe`** |
| **Database** | Local-only embedded SQLite file via the Rust `turso` crate |
| **Theme** | Dark mode (`ThemeMode::Dark`) with Pixiv Blue (`#0096FA`) primary accent |

## System Architecture

```mermaid
flowchart TD
    Main["main.rs (GPUI App, AppAssets, PixivHttpClient)"] --> Workspace["ui::WorkspaceView (GPUI Entity)"]
    Workspace --> Login["auth::LoginView (gpui-webview / OAuth2 PKCE)"]
    Workspace --> Sync["sync::SyncEngine (Background Task)"]
    Workspace --> Query["db::BookmarkStore (Turso Embedded SQLite)"]
    Workspace --> Grid["ui::GridProjection (Pure 6-Wide Row Chunker)"]

    Login --> TokenStore["auth::token_store (0o600 Local File)"]
    Sync --> PixivClient["pixiv::PixivClient (reqwest + Tokio AbortOnDrop)"]
    Sync --> Query
    PixivClient --> PixivAPI["app-api.pixiv.net & oauth.secure.pixiv.net"]
    Main --> ImgCache["pixiv::image_cache (i.pximg.net + Referer + Disk Cache)"]
```

## Planned Module Layout

```text
src/
├── main.rs                  # GPUI entry point, AppAssets, PixivHttpClient, Pixiv blue theme, WindowOptions
├── auth/
│   ├── mod.rs               # LoginError & public exports
│   ├── pkce.rs              # PKCE verifier/challenge (S256) & OAuth callback URL parsing
│   ├── login.rs             # Embedded gpui-webview (wry) Pixiv sign-in & navigation guard
│   └── token_store.rs       # 0o600 persistent session (refresh_token + user metadata)
├── pixiv/
│   ├── mod.rs               # Public exports
│   ├── types.rs             # Redacted tokens, Illust, User, Tag, ImageUrls, ApiError
│   ├── client.rs            # Async Pixiv OAuth + App API client (shared Tokio runtime + AbortOnDrop)
│   └── image_http.rs        # GPUI HttpClient wrapper injecting Referer for pximg.net + disk cache
├── db/
│   ├── mod.rs               # Turso Builder::new_local connection & schema migrations
│   ├── queries.rs           # Bookmark search/filter/sort queries & dynamic tag aggregation
│   └── types.rs             # FilterState, SortOrder, TagRow, IllustCard, QueryResult
├── sync/
│   ├── mod.rs               # Bookmark sync coordinator (public + private, incremental, rate-limit backoff)
│   └── order.rs             # Monotonic bookmark_order calculation for newest/oldest liked sorting
└── ui/
    ├── mod.rs               # WorkspaceView entity, Generation counters, async DB & sync coordination
    ├── shell.rs             # TitleBar, root layout, auth screen vs workspace body
    ├── toolbar.rs           # Search input, Sort select, rotating disabled Sync button
    ├── filters.rs           # 7 filter checkboxes (Public/Private/Non-AI/AI/Safe/R-18/R-18G)
    ├── tag_panel.rs         # Tag search input + virtualized tag list (JP + greyed EN, include/exclude)
    ├── grid.rs              # 6-wide virtualized illustration grid & square rounded card component
    └── projection.rs        # Pure state projection & diffing for virtual lists (no GPUI dependency)
```

## Milestones

| # | Milestone | Focus | File |
| --- | --- | --- | --- |
| 1 | **Project Scaffold & Theme** | Cargo setup, strict lints, GPUI Kit dark shell, Pixiv Blue theme, extended icons, Referer-aware image `HttpClient` | [01-project-scaffold-and-theme.md](./01-project-scaffold-and-theme.md) |
| 2 | **Pixiv Auth & Embedded WebView** | `gpui-webview` OAuth2 PKCE flow, callback interception, token exchange, `0o600` token store, session restore | [02-pixiv-auth-and-webview.md](./02-pixiv-auth-and-webview.md) |
| 3 | **Turso Database & Query Engine** | Embedded `turso` SQLite schema, migrations, full-text/tag/checkbox/sort SQL queries, dynamic tag counts | [03-turso-database-and-query-engine.md](./03-turso-database-and-query-engine.md) |
| 4 | **Pixiv API Client & Bookmark Sync** | Async `reqwest` App API client, public/private pagination, `bookmark_order`, rate-limit backoff, auto-sync | [04-pixiv-api-client-and-bookmark-sync.md](./04-pixiv-api-client-and-bookmark-sync.md) |
| 5 | **Workspace UI Controls & Tag Panel** | Top bar (`search`, `sort`, rotating `sync` button), 7 checkboxes with defaults, tag search & virtualized tag list | [05-workspace-ui-controls-and-tag-panel.md](./05-workspace-ui-controls-and-tag-panel.md) |
| 6 | **Virtualized 6-Wide Grid & Polish** | 6-wide virtualized square card grid, disk thumbnail caching, empty/error states, full test & lint verification | [06-virtualized-grid-and-polish.md](./06-virtualized-grid-and-polish.md) |

## Dependency Order

```mermaid
flowchart LR
    M1["M1: Scaffold & Theme"] --> M2["M2: Auth & WebView"]
    M1 --> M3["M3: Turso DB & Queries"]
    M2 --> M4["M4: Pixiv API & Sync"]
    M3 --> M4
    M3 --> M5["M5: Controls & Tag Panel"]
    M4 --> M5
    M5 --> M6["M6: 6-Wide Grid & Polish"]
```
