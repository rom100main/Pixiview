# Pixiview Performance Audit

## Executive Summary

**Is the lag in the DB or GPUI?**  
**~95%+ of the lag is in the Turso SQL query layer**, amplified by unnecessary full re-queries and artificial 160 ms debouncing in the UI layer when typing in the tag filter box. GPUI itself is virtualized (`list` + `uniform_list`) and only renders ~30–42 visible illustration tiles and ~6 visible tag rows per frame (`< 2 ms`).

Measured directly against the real local database (**29,308 bookmarks**, **17,269 tags**, **325,281 `illust_tags` rows**) via [benches/query_bench.rs](../../benches/query_bench.rs):

| User Action | Current Turso SQL | Perceived Lag (incl. debounce) | In-Memory Rust Index | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Default load (`Public + Non-AI + Safe`) | 237.96 ms | ~240 ms | **1.79 ms** | **133×** |
| Checkbox toggle (`All enabled`) | 355.80 ms | ~358 ms | **2.61 ms** | **136×** |
| Sort change (`Popular`) | 235.48 ms | ~238 ms | **1.88 ms** *(0.3 ms without tag recount)* | **125×+** |
| Include 1 top tag (`Favorites`) | 388.27 ms | ~390 ms | **1.11 ms** | **350×** |
| Include 2 top tags (`Favorites` + `女の子`) | 597.51 ms | ~600 ms | **0.76 ms** | **786×** |
| Exclude 1 top tag | 426.20 ms | ~428 ms | **1.56 ms** | **273×** |
| Main search (`"orig"`) | 1,123.02 ms | **~1,283 ms** (160 ms debounce) | **3.91 ms** | **287×** |
| Tag search typing (`"ori"`) | 169.03 ms | **~329 ms** (160 ms debounce) | **0.72 ms** *(0 ms debounce)* | **235× (~450× perceived)** |

*(One-time index load from Turso: ~527 ms with SQL `DISTINCT`, reducible to ~120–150 ms by deduplicating the ≤ 20 tags/artwork in Rust; total core memory footprint: **~4.0 MB** for 29,308 bookmarks.)*

---

## Reproducible Benchmarks

Added [benches/query_bench.rs](../../benches/query_bench.rs) (registered in [Cargo.toml](../../Cargo.toml) via [src/lib.rs](../../src/lib.rs)):

```bash
# Run against a reproducible synthetic 20,000-bookmark database:
cargo bench --bench query_bench

# Run read-only against your real local Pixiview database:
cargo bench --bench query_bench -- --local
```

### Real Local Database Profile

- `illusts`: **29,308**
- `users`: **4,842**
- `tags`: **17,269**
- `illust_tags`: **325,281** total rows → **224,749** distinct `(illust_id, tag_id)` pairs (**30.9% duplicate rows** from the same tag appearing in both `source = 'illust'` and `source = 'bookmark'`)
- `max_distinct_tags_per_illust`: **17** (average **7.67** distinct tags/artwork — confirming Pixiv's hard cap of ≤ 10 illust tags + ≤ 10 user tags = **≤ 20 tags/artwork**)

### SQL Breakdown & Query Plan (Default Filter)

- `query_illusts`: **46.91 ms** (18,652 rows)
- `query_dynamic_tags`: **221.44 ms** (13,188 rows — **82.5% of total query time**)

```text
--- EXPLAIN QUERY PLAN: query_illusts (default) ---
  SEARCH i USING INDEX idx_illusts_x_restrict (x_restrict=?)
  SEARCH u USING INTEGER PRIMARY KEY (rowid=?)
  USE SORTER FOR ORDER BY

--- EXPLAIN QUERY PLAN: query_dynamic_tags (default) ---
  SEARCH i USING INDEX idx_illusts_x_restrict (x_restrict=?)
  SEARCH u USING INTEGER PRIMARY KEY (rowid=?)
  SEARCH it USING COVERING INDEX sqlite_autoindex_illust_tags_1 (illust_id=?)
  SEARCH t USING INTEGER PRIMARY KEY (rowid=?)
  USE SORTER FOR GROUP BY
  USE HASH TABLE FOR count(DISTINCT)
  USE SORTER FOR ORDER BY
```

---

## Bottleneck Audit

### 1. [P0] `query_dynamic_tags` Performs a 4-Table Join + `COUNT(DISTINCT)` + Double Sort on Every Interaction
**Location:** [src/db/queries.rs](../../src/db/queries.rs#L276-L363)

On every checkbox click, tag toggle, sort change, or keystroke, `query_dynamic_tags` executes:
```sql
SELECT t.name, t.translated_name, COUNT(DISTINCT it.illust_id) AS usage_count
FROM illusts i
JOIN users u ON u.id = i.user_id
JOIN illust_tags it ON it.illust_id = i.id
JOIN tags t ON t.id = it.tag_id
WHERE ...
GROUP BY t.id, t.name, t.translated_name
ORDER BY usage_count DESC, t.name ASC
```
- Scans up to ~325k `illust_tags` rows, joins `users` (even when no search text is entered!), joins `tags`, runs a `SORTER FOR GROUP BY`, builds a `HASH TABLE FOR count(DISTINCT)` to deduplicate `'illust'` vs `'bookmark'` rows, and runs a second `SORTER FOR ORDER BY`.
- Takes **221 ms** on the default filter and **350–1,000+ ms** when combined with `include_tags`, `exclude_tags`, or `search_query`.

### 2. [P0] Typing in the Tag Filter Box Re-Runs the Entire Grid & Dynamic Tag SQL Queries + 160 ms Debounce
**Location:** [src/ui/mod.rs](../../src/ui/mod.rs#L166-L192), [src/db/queries.rs](../../src/db/queries.rs#L369-L408)

- Typing in `tag_search_input` waits `TAG_SEARCH_DEBOUNCE = 160 ms`, then calls `on_filter_changed(cx)` → `schedule_query(cx)` → `execute_workspace_query`.
- That re-executes `query_illusts` (fetching & allocating all 18,652 `IllustCard` rows even though **the grid never changes** when filtering the tag list!) AND re-executes `query_dynamic_tags` across 325k `illust_tags` rows (**169 ms**), totaling **~329 ms per keystroke pause**.
- Because the full dynamic tag list for the current grid is already in memory (~13k rows), filtering it in Rust with pre-lowercased strings takes **0.72 ms** — allowing **0 ms debounce** and instant per-keystroke updates.

### 3. [P1] Correlated `EXISTS` Subqueries & Duplicate Evaluation of `WHERE` Clauses
**Location:** [src/db/queries.rs](../../src/db/queries.rs#L94-L147)

- `execute_workspace_query` runs `query_illusts` and `query_dynamic_tags` **sequentially**, evaluating the exact same `WHERE` predicates twice.
- Every included/excluded tag runs a correlated `EXISTS (SELECT 1 FROM illust_tags it JOIN tags t ON t.id = it.tag_id WHERE it.illust_id = i.id AND t.name = ?)` instead of resolving `tag_id` once; including 2 tags takes **597.5 ms**.
- Main search runs 6 `lower(...) LIKE '%...%'` checks + a correlated tag `EXISTS` scan across all 29,308 artworks twice → **1,123 ms**.
- Changing `SortOrder` re-runs `query_dynamic_tags` (**221 ms**) even though sorting never changes which artworks match or any tag counts.

### 4. [P1] Repeated Per-Query Heap Allocations & Card Cloning
**Location:** [src/db/queries.rs](../../src/db/queries.rs#L179-L217), [src/ui/grid.rs](../../src/ui/grid.rs#L27-L31)

- Every filter change allocates up to 29,308 `IllustCard` structs (58,616 `String`s) + 17,269 `TagRow` structs (30k+ `String`s) when reading from Turso.
- In [src/ui/grid.rs](../../src/ui/grid.rs#L28), `SharedString::from(illust.square_medium_url.clone())` allocates a fresh `String` on every render of every visible tile instead of storing `SharedString` (O(1) ref-counted clone) once per artwork.

### 5. [P2] GPUI & Disk-Cache Thumbnail Pipeline Observations
**Location:** [src/ui/grid.rs](../../src/ui/grid.rs), [src/ui/mod.rs](../../src/ui/mod.rs#L209-L223), [src/pixiv/image_http.rs](../../src/pixiv/image_http.rs)

- **GPUI layout/rendering is NOT the bottleneck:** `list` and `uniform_list` virtualize both the 6-wide grid and the tag panel, only rendering visible rows (~36 tiles + ~6 tag rows).
- **Small GPUI/image wins worth including:**
  - `PixivHttpClient` uses `worker_threads(2)` for both network fetches and disk-cache reads (`tokio::fs::read`); when 36 visible tiles swap simultaneously after a filter click, increasing worker threads (e.g. `4`) and avoiding `path.with_extension("tmp")` filename collisions (use a unique temp suffix) keeps cached thumbnail swaps smooth.
  - Resetting `content_scroll` to top when filters change prevents landing mid-way down an unrelated scroll offset after narrowing results.
  - Only calling `content_scroll.splice` when `illusts` actually changed (not on tag-search typing).

---

## How the `<= 20` Tags-Per-Artwork Cap Unlocks 130×–780× Speedups

Because every artwork has at most 20 unique tags (confirmed max **17**, average **7.67** on the real 29k DB):

1. **Deduplicate `(illust_id, tag_id)` once in memory (CSR flat array):**
   - Packing all unique tag IDs into one contiguous `Vec<u32>` (`224,749 × 4 bytes ≈ 878 KB`) with `(tag_start: u32, tag_len: u8)` per artwork eliminates 100,532 duplicate `'illust'`/`'bookmark'` link rows completely.
   - Each artwork's tags occupy **~31 bytes on average (≤ 80 bytes max)** — fitting inside 1–2 CPU L1 cache lines.
   - Dynamic tag counting becomes a branchless inner loop `counts[tid] += 1` with **zero `COUNT(DISTINCT)` hashing** (**1–2 ms** across all 29,308 artworks).
2. **Fast tag membership & inverted posting lists (`tag_id -> Vec<u32>`):**
   - For `include_tags`, intersect the smallest posting list first (e.g. clicking 2 tags intersects directly down to ~2,192 candidates instead of scanning 29,308 rows → **< 0.5 ms**).
   - For `exclude_tags`, a linear scan over `<= 20` contiguous `u32`s in L1 cache is faster than a hash lookup.
3. **Bit-packed checkbox flags + 5 pre-sorted order vectors:**
   - Pack `bookmark_private` (1 bit), `is_ai` (1 bit), and `x_restrict` (2 bits) into a single `u8` per artwork.
   - Pre-compute the 5 sort orders (`NewestLiked`, `OldestLiked`, `Newer`, `Oldest`, `Popular`) as `Vec<u32>` once on load. Changing `SortOrder` skips tag recounting entirely (**< 0.5 ms**).
4. **Zero-allocation query results:**
   - Store `IllustCard` (with `SharedString` URL & title) and `TagMeta` (with `SharedString` name, `Option<SharedString>` translation, and pre-lowercased search strings) **once** inside an `Arc<BookmarkIndex>`.
   - A query only returns `Arc<[u32]>` matching artwork indices (~74 KB vs ~4 MB of fresh `String`s) and `Vec<(u32, u32)>` `(tag_idx, count)` pairs!

---

## Recommended Optimization Plan

### Step 1 — DB Schema & SQL Optimizations (`src/db/mod.rs`, `src/db/writes.rs`, `src/db/queries.rs`)
*(Alpha software: no legacy migration code — `BookmarkStore::open` automatically rebuilds the local DB when the schema changes.)*

1. **Deduplicate `illust_tags` while keeping source separation:**
   - Replace `PRIMARY KEY (illust_id, tag_id, source)` with `PRIMARY KEY (illust_id, tag_id)` plus `from_illust INTEGER NOT NULL DEFAULT 0` and `from_bookmark INTEGER NOT NULL DEFAULT 0`.
   - Cuts `illust_tags` by ~31% (325k → 224k rows on the 29k DB), removes `COUNT(DISTINCT)` from SQL queries and startup loading, and still lets bookmark-tag sync and illustration-tag sync update independently (pruning rows only when both flags become `0`).
2. **Pre-lowercased search columns & composite indexes:**
   - Store a pre-lowercased `search_text` column on `illusts` (`title + caption + artist name + account`) and `name_lower` / `translated_name_lower` on `tags` so queries never `JOIN users` or call `lower()` repeatedly.
   - Add composite filter+sort indexes on `illusts` (e.g. `(bookmark_private, x_restrict, illust_ai_type, bookmark_order DESC, id DESC)`) to eliminate `USE SORTER FOR ORDER BY` on common views.
3. **Resolve tag IDs once up front:**
   - Look up `include_tags` / `exclude_tags` names to `tag_id` once before executing `WHERE` so `EXISTS` / `NOT EXISTS` probe `illust_tags(illust_id, tag_id)` directly without joining `tags`.

### Step 2 — In-Memory `BookmarkIndex` Backed by Turso (`src/db/index.rs`)
- Keep Turso as the durable on-disk store (and v2 write target) and load a compact `Arc<BookmarkIndex>` once on startup (~100–130 ms load now that `illust_tags` is already deduplicated, ~4 MB RAM for 29k bookmarks).
- Pack each artwork's ≤ 20 `u32` tag IDs into a contiguous CSR `Vec<u32>` (L1-cache-friendly), build inverted posting lists (`tag_id -> Vec<u32>`), bit-pack checkbox flags into `u8`, pre-sort all 5 `SortOrder` `Vec<u32>` permutations, and reuse pre-lowercased text from Step 1.
- Implement `BookmarkIndex::query(&self, filter: &FilterState)` returning `(Arc<[u32]>, Arc<[IndexedTagRow]>)` and `BookmarkIndex::filter_tags(&self, unfiltered: &[IndexedTagRow], query: &str)`.
- Refresh the index automatically whenever sync commits dirty batches (or single-bookmark/tag edits in v2).

### Step 3 — Decouple Tag Typing, Sort Changes, and Grid Queries in GPUI (`src/ui/`)
- Split `BrowseState` into:
  - `index: Option<Arc<BookmarkIndex>>`
  - `visible_illusts: Arc<[u32]>`
  - `unfiltered_tags: Arc<[TagRow]>` (cached for the active grid filter)
  - `visible_tags: Arc<[TagRow]>` (filtered instantaneously by `tag_search_query`)
- **Tag search typing**: remove the 160 ms debounce and filter `unfiltered_tags` synchronously on the UI thread (`< 0.7 ms`, zero DB calls, zero grid re-render).
- **Checkbox / tag / sort clicks**: execute synchronously against `BookmarkIndex` (`0.7–2.6 ms`, zero Tokio round-trip!) — and skip tag recounting when only `SortOrder` changes.
- **Main search typing**: lower debounce from 160 ms to ~30 ms (query takes `< 4 ms`, down from `1,123 ms`).
- Store `SharedString` on `IllustCard` / `TagRow` so GPUI cards clone zero heap strings during render, and reset `content_scroll` to top when grid filters change.

### Step 4 — Image Cache Pipeline Polish & Benchmark Verification (`src/pixiv/image_http.rs`, `benches/query_bench.rs`)
- Bump `pixiview-http` Tokio runtime worker threads from `2` to `4` for snappier parallel disk-cache reads when flipping 36 visible thumbnails.
- Make `write_cache_atomic` use a unique temp filename (avoiding `.tmp` collisions on concurrent writes).
- Re-run `cargo bench --bench query_bench` (and `-- --local`) plus parity unit tests verifying SQL and `BookmarkIndex` produce identical results across every filter combination.

---

## Implemented Results (Measured on Real 29,308-Bookmark DB)

Converted a read-only copy of the real local DB (`29,308` illusts, `4,842` users, `17,269` tags, `325,281` → `224,749` deduplicated `illust_tags`) to the new schema and benchmarked with `cargo bench --bench query_bench -- --db /tmp/pixiview_bench_new_schema.db`:

- **One-time `BookmarkIndex` load:** `527.23 ms` → **`96.82 ms`** (**5.4× faster** startup load)

| Scenario | Old SQL (before) | New SQL (schema + SQL) | Production `BookmarkIndex` | Total Speedup |
| --- | ---: | ---: | ---: | ---: |
| Default (`public+nonAI+safe`) | 237.96 ms | 146.12 ms (1.6×) | **2.58 ms** | **92×** |
| All checkboxes enabled | 355.80 ms | 239.69 ms (1.5×) | **3.35 ms** | **106×** |
| Sort = `Popular` (sort-only) | 235.48 ms | 144.29 ms (1.6×) | **0.34 ms** | **693×** |
| Include 1 top tag (`Favorites`) | 388.27 ms | 122.19 ms (3.2×) | **1.32 ms** | **294×** |
| Include 2 top tags | 597.51 ms | 117.01 ms (5.1×) | **0.73 ms** | **818×** |
| Exclude 1 top tag | 426.20 ms | 189.96 ms (2.2×) | **2.07 ms** | **206×** |
| Main search (`"orig"`) | 1,123.02 ms (+160 ms) | 533.86 ms (2.1×) | **2.11 ms** (+30 ms) | **532× query** |
| Tag search typing (`"ori"`) | 169.03 ms (+160 ms) | 90.35 ms (1.9×) | **0.64 ms** (0 ms debounce) | **264× query (~514× perceived)** |
