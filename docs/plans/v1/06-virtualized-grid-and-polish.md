# Milestone 6: 6-Wide Virtualized Illustration Grid, Image Cache & Polish

## Goal

Implement the high-performance 6-wide virtualized illustration grid with square rounded cards, add local disk thumbnail caching to the Pixiv image HTTP client, wire clean empty/loading/error states, and pass the full v1 quality gate.

## Scope & Deliverables

### 1. Pure Grid Projection (`src/ui/projection.rs`)
- Following WaveCloud's pure `CatalogProjection` architecture (no GPUI rendering dependencies, 100% unit-testable):
  - Fixed grid width constant: `pub const GRID_COLUMNS: usize = 6;`
  - Row chunking: given `illusts: Arc<[IllustCard]>`, computes `row_count = illusts.len().div_ceil(GRID_COLUMNS)` and maps `row_index` → slice range `(row_index * 6)..((row_index + 1) * 6).min(len)`.
  - Tracks query revision / `Generation` so filter or sort changes cleanly reset the grid scroll position to the top, while incremental sync appends preserve the user's scroll position when appropriate.

### 2. 6-Wide Virtualized Grid & Illustration Card (`src/ui/grid.rs`)
- **Virtualized List**:
  - Render rows via GPUI's virtual list (`uniform_list` with `UniformListScrollHandle` + `Scrollbar::vertical`, or `list` with `ListState` if row height dynamically tracks viewport width so square tiles resize cleanly with the window!).
  - **Square aspect-ratio sizing**:
    - Compute tile size from the available grid container width (`(viewport_width - horizontal_padding - 5 * gap) / 6.0`) using GPUI layout/window bounds (or responsive width tracking) so every card is an exact square (`size(tile_px)`) and every virtualized row has uniform height `tile_px + row_gap`.
    - When window width changes, update `tile_px` and notify the virtual list so rows remain crisp squares without distortion.
  - Each row is a 6-slot `h_flex().gap_3()`:
    - Renders up to 6 illustration cards; on the final partial row, fills remaining slots with invisible equal-width spacers (`flex_1()`) so cards stay aligned in a strict 6-column grid.
- **Illustration Card Component**:
  - Square image container with rounded corners (`rounded_lg` / `rounded_md`, `overflow_hidden()`), subtle surface background (`cx.theme().muted`) while the image loads.
  - Loads `illust.square_medium_url` via `gpui_kit::img(...)` with `ObjectFit::Cover` (fallback placeholder icon from `AppAssets` if an image fails to load).
  - **No click action in v1** (non-interactive browse card; detail view / external open deferred to v2).

### 3. Disk Thumbnail Cache (`src/pixiv/image_http.rs`)
- Extend the Milestone 1 `PixivHttpClient` with a lightweight disk cache for `i.pximg.net` thumbnail URLs (inspired by `pixiv-bookmarks-visualizer/app/packlets/api/getPixivImageAndCache.ts`):
  - Cache directory: `dirs::cache_dir()/Pixiview/images/<shard>/<filename>` (sharded by `illust_id / 1_000_000` so a single directory never holds tens of thousands of files).
  - On GET to an allowlisted `pximg.net` image URL:
    1. Check disk cache first; if present, return cached bytes immediately with `200 OK` and detected `Content-Type` (zero network latency when scrolling or re-filtering!).
    2. On cache miss, fetch with `Referer: https://www.pixiv.net/`, write atomically (temp file + rename) to cache, and return the response.
  - Enforce bounded concurrency (semaphore, e.g., max 16–24 concurrent CDN fetches) so scrolling rapidly through thousands of thumbnails doesn't trigger Pixiv CDN throttling.

### 4. States & Visual Polish (`src/ui/shell.rs`, `src/ui/grid.rs`)
- **Initial empty DB + syncing**: show a centered `Empty` state with Pixiv Blue spinner (`"Syncing your Pixiv bookmarks..."` + live fetched count) until the first page of bookmarks lands, then immediately switch to the live grid.
- **No matches for current filters**: show a clear `Empty` state (`"No bookmarks match your filters"`) with a convenient **"Reset filters"** button that restores defaults (`Public`, `Non-AI`, `Safe`, clears search & tag filters).
- **Offline launch with cached DB**: if the user launches offline, display cached Turso bookmarks immediately and show a non-blocking alert that sync couldn't reach Pixiv (with Retry via the Sync button).
- **Dark theme & Pixiv Blue polish**: verify focus rings, checkbox checked states, active Include tag highlights, and scrollbar contrast all feel cohesive in `ThemeMode::Dark`.

### 5. Final v1 Verification Gate
Run the full WaveCloud-style quality bar across the entire repository:
1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings` (with all strict panic-denial, pedantic, and nursery lints enabled)
3. `cargo test` (unit + in-memory Turso integration tests + mock sync tests)
4. End-to-end manual acceptance checklist:
   - Fresh launch → embedded WebView Pixiv login → automatic full sync → 6-wide square rounded grid populates.
   - Relaunch → automatic session restore → cached grid appears immediately → automatic incremental sync runs with rotating, disabled Sync icon.
   - Search input filters across title, artist, caption, and JP/EN tags.
   - All 5 sort modes (`Newest liked`, `Oldest liked`, `Newer`, `Oldest`, `Popular`) work accurately.
   - All 7 checkboxes (`Public`, `Private`, `Non-AI`, `AI`, `Safe`, `R-18`, `R-18G`) start with only `Public`, `Non-AI`, `Safe` checked and filter accurately.
   - Tag search filters by Japanese and translated English; tag list shows Japanese + greyed English translation sorted by dynamic usage count; Include/Exclude buttons filter accurately.
   - Scrolling smoothly through thousands of bookmarks uses virtualized lists (both tag list and 6-wide grid) with cached thumbnails and responsive square cards.
   - Sign out clears the stored session and returns cleanly to the embedded WebView login.
