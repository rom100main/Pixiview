# Milestone 4: Pixiv App API Client & Automatic Bookmark Sync

## Goal

Implement the async Pixiv App API client (modeled on `pixiv.ts` in `pixiv-bookmarks-visualizer` and WaveCloud's `SoundCloudClient`) and a resilient bookmark synchronization engine that fetches all `public` and `private` bookmarks into Turso SQLite automatically on app launch, immediately after sign-in, and on manual sync trigger.

## Scope & Deliverables

### 1. Async Pixiv API Client (`src/pixiv/client.rs`, `src/pixiv/types.rs`)
- Follow WaveCloud's `SoundCloudClient` architecture:
  - Dedicated `OnceLock<tokio::runtime::Runtime>` (`pixiview-net`, 2 worker threads) + `AbortOnDrop` join-handle wrapper so dropping a GPUI `Task` cleanly aborts in-flight HTTP requests.
  - Strict URL validation allowing only `https://app-api.pixiv.net/...` and `https://oauth.secure.pixiv.net/...` (preventing open redirects or malformed `next_url` traversal).
  - Structured `ApiError`: `Unauthorized`, `Forbidden`, `RateLimited { retry_after }`, `HttpStatus(u16)`, `Network(TransportErrorKind)`, `ProtocolViolation(&'static str)`, `Decode`.
- Required headers on App API calls:
  - `Authorization: Bearer <access_token>`
  - `Accept-Language: en-US` (ensures Pixiv returns English `translated_name` on tags, matching `pixiv.ts`'s `en: true` option)
  - `User-Agent: PixivAndroidApp/5.0.234 (Android 11; Pixel 5)`
  - `App-OS: android`, `App-OS-Version: 11`, `App-Version: 5.0.234`
- Bookmark endpoint support:
  - Initial page: `GET https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id={user_id}&restrict={public|private}`
  - Subsequent pages: follow `response.next_url` after validating host (`app-api.pixiv.net`) and path (`/v1/user/bookmarks/illust`).
- Deserialization types matching Pixiv App API response (`illusts` array + `next_url: Option<String>`):
  - `PixivIllust`: `id`, `title`, `type`, `caption`, `create_date`, `page_count`, `width`, `height`, `sanity_level`, `total_view`, `total_bookmarks`, `visible`, `x_restrict`, `illust_ai_type`, `image_urls` (`square_medium`, `medium`, `large`), `meta_single_page`, `meta_pages`, `tools`, `user`, `tags` (`name`, `translated_name`).
  - Tolerant deserialization (`#[serde(default)]` / null-to-default helpers like WaveCloud's `types.rs`) so partial or deleted artworks never fail an entire page.

### 2. Bookmark Ordering Strategy (`src/sync/order.rs`)
Pixiv's `/v1/user/bookmarks/illust` returns bookmarks newest-liked first, and `next_url` includes `max_bookmark_id=<u64>` (Pixiv's actual global bookmark ID cursor for the last item of the current page).

To make **Newest liked** and **Oldest liked** accurate across **both** `public` and `private` streams AND across future incremental syncs:
- Extract `max_bookmark_id` from `next_url` whenever present.
- Each page contains up to 30 illustrations (`index` `0..page.len()`).
  - For any page with a `next_url` containing `max_bookmark_id = M`, items on that page were bookmarked at or after `M`. Using the previous page's `max_bookmark_id` (`prev_M`, or `M + 1_000_000` on page 1) we assign strictly decreasing monotonic `bookmark_order` keys within `[M, prev_M)` — OR even simpler and exact across interleaved streams:
    - Anchor each page using Pixiv's actual `max_bookmark_id` scaled by a fixed stride (`max_bookmark_id * 64 + (page_len - index)`), with the final page (where `next_url` is `None`) anchored below the previous page's `max_bookmark_id` (or using a clean fallback descending counter when a user has only 1 page of bookmarks).
  - Because Pixiv's `bookmark_id` comes from a single monotonically increasing sequence across both public and private bookmarks, scaling from `max_bookmark_id` naturally interleaves public and private bookmarks in true chronological liked order!
- Document and unit-test edge cases:
  - Single-page bookmark list (`next_url == None` on page 1).
  - Multi-page list across both `public` and `private`.
  - Incremental sync discovering brand-new bookmarks at the top (their `next_url` has a higher `max_bookmark_id`, so they automatically sort above older bookmarks).

### 3. Sync Coordinator (`src/sync/mod.rs`)
- Sync lifecycle:
  1. Ensure `access_token` is valid; proactively refresh via `refresh_token` if expired or on HTTP `401` (persisting rotated `refresh_token` if Pixiv issues a new one).
  2. Fetch `public` bookmarks page-by-page, upserting each page into `BookmarkStore` immediately so the UI can progressively show newly synced items.
  3. Brief polite delay between pages (e.g. `250ms`–`500ms`) and between `public` and `private` streams (e.g. `1s`) to stay well within Pixiv rate limits.
  4. Fetch `private` bookmarks page-by-page, upserting into `BookmarkStore`.
- Incremental vs. Full Sync behavior:
  - **Initial sync** (when `sync_state.full_sync_completed != "1"`): walks all pages of `public` and `private` until `next_url` is `None`, then marks `full_sync_completed = "1"`.
  - **Incremental sync** (subsequent launches & normal sync button clicks): tracks existing IDs; like `pixiv-bookmarks-visualizer`'s `fetcher.ts`, stops early after encountering 2–3 consecutive pages with 100% already-known IDs (still upserting touched pages so `bookmark_private` flips and updated `total_bookmarks` counts are captured).
  - **Rate-limit (`429`) & transient error handling**: exponential backoff respecting `Retry-After` (capped sensibly, abortable on drop/sign-out), surfacing a clear non-fatal status message if retries exhaust.
  - **Progress reporting**: emit lightweight `SyncProgress { phase, fetched_count, new_count }` updates over an `mpsc` channel to `WorkspaceView` so the UI can refresh query results smoothly as new batches land (throttled so we don't re-query on every single item).

### 4. Auto-Sync Triggers in `WorkspaceView`
- Guard against concurrent syncs: a single `sync_task: Option<Task<()>>` + `syncing: bool` state on `WorkspaceView`; calling `start_sync()` while already syncing is a no-op.
- Automatically invoke `start_sync()`:
  1. Immediately after restoring a saved session on app launch (while immediately querying and displaying any already-cached SQLite bookmarks so launch feels instant!).
  2. Immediately after completing embedded WebView sign-in.
  3. Whenever the user clicks the Sync button (wired in Milestone 5).
- On sign-out or account switch: cancel any active `sync_task` cleanly (dropping the task triggers `AbortOnDrop`). If signing into a different `user_id` than `sync_state.owner_user_id`, clear the previous user's bookmark tables before syncing.

## Verification

- Unit tests in `src/pixiv/client.rs`:
  - URL validation for `next_url` (accepts `https://app-api.pixiv.net/v1/user/bookmarks/illust?...`, rejects other hosts/paths/schemes).
  - Deserialization of real-shaped Pixiv bookmark JSON payloads (including null `translated_name`, empty `meta_pages`, `x_restrict` values `0/1/2`, `illust_ai_type` `0/1/2`).
- Unit tests in `src/sync/order.rs`:
  - Single-page, multi-page, public+private interleaving, and incremental prepend ordering invariants.
- Unit tests in `src/sync/mod.rs` (against a mock/trait Pixiv API + in-memory Turso DB):
  - Full sync inserts all public and private bookmarks and sets `full_sync_completed`.
  - Incremental sync stops early after consecutive duplicate pages while updating changed `bookmark_private` flags.
  - `401` triggers token refresh and resumes; `429` triggers backoff and retries; concurrent `start_sync` calls are deduplicated.
- Manual smoke check: connect Pixiv account → auto-sync populates `pixiview.db` → relaunch immediately shows cached DB count and runs fast incremental sync.
