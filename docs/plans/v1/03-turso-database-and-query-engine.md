# Milestone 3: Turso Embedded SQLite Database & Query Engine

## Goal

Build the local embedded SQLite storage layer powered by the Rust **`turso`** crate, including schema migrations, transactional upserts, the full bookmark search/filter/sort query engine, and dynamic contextual tag frequency aggregation.

## Database Location & Engine

- Engine: Rust **`turso`** crate (`turso::Builder::new_local(path).build().await`), local-only embedded SQLite file (no cloud sync in v1).
- File path: `dirs::data_local_dir()/Pixiview/pixiview.db` (creating parent directory if needed).
- All `turso` async operations execute on the shared multi-thread Tokio runtime (same `AbortOnDrop` bridge pattern as WaveCloud so GPUI never blocks the UI thread).

## Schema Design

Adapted from `pixiv-bookmarks-visualizer`'s Drizzle schema and improved for Pixiview v1 requirements (composite primary keys, explicit `bookmark_order`, and clean artist foreign key):

```sql
CREATE TABLE IF NOT EXISTS users (
    id                 INTEGER PRIMARY KEY NOT NULL,
    name               TEXT NOT NULL,
    account            TEXT NOT NULL,
    profile_image_url  TEXT,
    is_followed        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_users_name    ON users (name);
CREATE INDEX IF NOT EXISTS idx_users_account ON users (account);

CREATE TABLE IF NOT EXISTS illusts (
    id                  INTEGER PRIMARY KEY NOT NULL,
    user_id             INTEGER NOT NULL REFERENCES users(id),
    title               TEXT NOT NULL,
    illust_type         TEXT NOT NULL,          -- 'illust' | 'manga' | 'ugoira'
    caption             TEXT NOT NULL,
    create_date         TEXT NOT NULL,          -- ISO-8601 UTC string from Pixiv
    page_count          INTEGER NOT NULL,
    width               INTEGER NOT NULL,
    height              INTEGER NOT NULL,
    sanity_level        INTEGER NOT NULL,
    total_view          INTEGER NOT NULL,
    total_bookmarks     INTEGER NOT NULL,
    visible             INTEGER NOT NULL,       -- 0 | 1
    x_restrict          INTEGER NOT NULL,       -- 0 = Safe, 1 = R-18, 2 = R-18G
    illust_ai_type      INTEGER NOT NULL,       -- 0 | 1 = Non-AI, 2 = AI
    bookmark_private    INTEGER NOT NULL,       -- 0 = Public, 1 = Private
    bookmark_order      INTEGER NOT NULL,       -- Monotonic order for newest/oldest liked
    square_medium_url   TEXT NOT NULL,
    medium_url          TEXT NOT NULL,
    large_url           TEXT,
    image_urls_json     TEXT NOT NULL,
    meta_pages_json     TEXT NOT NULL,
    tools_json          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_illusts_bookmark_order   ON illusts (bookmark_order DESC);
CREATE INDEX IF NOT EXISTS idx_illusts_create_date      ON illusts (create_date DESC);
CREATE INDEX IF NOT EXISTS idx_illusts_total_bookmarks  ON illusts (total_bookmarks DESC);
CREATE INDEX IF NOT EXISTS idx_illusts_bookmark_private ON illusts (bookmark_private);
CREATE INDEX IF NOT EXISTS idx_illusts_ai_type          ON illusts (illust_ai_type);
CREATE INDEX IF NOT EXISTS idx_illusts_x_restrict       ON illusts (x_restrict);
CREATE INDEX IF NOT EXISTS idx_illusts_user_id          ON illusts (user_id);

CREATE TABLE IF NOT EXISTS tags (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL UNIQUE,
    translated_name TEXT
);
CREATE INDEX IF NOT EXISTS idx_tags_name            ON tags (name);
CREATE INDEX IF NOT EXISTS idx_tags_translated_name ON tags (translated_name);

CREATE TABLE IF NOT EXISTS illust_tags (
    illust_id INTEGER NOT NULL REFERENCES illusts(id) ON DELETE CASCADE,
    tag_id    INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (illust_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_illust_tags_tag_id ON illust_tags (tag_id, illust_id);

CREATE TABLE IF NOT EXISTS sync_state (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
```

### Schema Notes
- `bookmark_order`: Solves a gap in `pixiv-bookmarks-visualizer` (which sorted by `illusts.id DESC`, i.e., artwork creation ID rather than when the user liked it). Milestone 4 populates `bookmark_order` from Pixiv's bookmark stream order / `max_bookmark_id` cursor so **Newest liked** and **Oldest liked** are accurate across both public and private bookmarks.
- `illust_tags` uses a composite `PRIMARY KEY (illust_id, tag_id)` instead of synthetic integer concatenation, avoiding ID collisions on large Pixiv IDs.
- `tags.translated_name` is updated on upsert (`COALESCE(excluded.translated_name, tags.translated_name)`) so newly translated tags backfill older rows.
- `sync_state` stores metadata such as `last_sync_at`, `owner_user_id`, and `full_sync_completed` (also allowing clean DB reset if the user signs into a different Pixiv account).

## Scope & Deliverables

### 1. Database Connection & Migrations (`src/db/mod.rs`)
- `BookmarkStore` wrapping `turso::Database` (cheaply cloneable via `Arc`).
- `BookmarkStore::open(path: &Path)` and `BookmarkStore::open_in_memory()` (for fast unit/integration tests).
- Run `CREATE TABLE IF NOT EXISTS` and index DDL idempotently on startup (`PRAGMA foreign_keys = ON;`).
- Batch upsert API (`upsert_bookmark_batch`) wrapped in a transaction:
  - Upserts `users`, `illusts` (preserving or updating `bookmark_private`, `bookmark_order`, `total_bookmarks`, `total_view`, etc.), `tags`, and `illust_tags`.
- Reconcile helper (`delete_removed_bookmarks`) to prune illustrations no longer bookmarked after a full sync pass.

### 2. Filter & Sort Domain Model (`src/db/types.rs`)
- `SortOrder`:
  - `NewestLiked` (`ORDER BY i.bookmark_order DESC, i.id DESC`) — **default**
  - `OldestLiked` (`ORDER BY i.bookmark_order ASC, i.id ASC`)
  - `Newer` (`ORDER BY i.create_date DESC, i.id DESC`)
  - `Oldest` (`ORDER BY i.create_date ASC, i.id ASC`)
  - `Popular` (`ORDER BY i.total_bookmarks DESC, i.id DESC`)
- `FilterState`:
  - `search_query: String`
  - `sort: SortOrder`
  - `show_public: bool` (default: `true`)
  - `show_private: bool` (default: `false`)
  - `show_non_ai: bool` (default: `true`)
  - `show_ai: bool` (default: `false`)
  - `show_safe: bool` (default: `true`)
  - `show_r18: bool` (default: `false`)
  - `show_r18g: bool` (default: `false`)
  - `include_tags: Vec<String>` (canonical Japanese `tags.name`, AND semantics — illustration must have ALL included tags)
  - `exclude_tags: Vec<String>` (canonical Japanese `tags.name`, NOT-ANY semantics — illustration must have NONE of the excluded tags)
  - `tag_search_query: String` (filters displayed tag list)
- `IllustCard`: lightweight projection struct for the grid (`id`, `title`, `square_medium_url`, `bookmark_private`, `x_restrict`, `illust_ai_type`, `page_count`).
- `TagRow`: `{ name: String, translated_name: Option<String>, count: u64, state: TagFilterState }` (`Neutral | Included | Excluded`).

### 3. SQL Query Engine (`src/db/queries.rs`)
Build parameterized SQL queries safely (no string interpolation of user input; bound parameters only):

1. **Checkbox filter clauses**:
   - Visibility (`show_public`, `show_private`):
     - Both `true` → no clause; only `public` → `i.bookmark_private = 0`; only `private` → `i.bookmark_private = 1`; both `false` → early return empty result (`0` rows).
   - AI (`show_non_ai`, `show_ai`):
     - Both `true` → no clause; only `non_ai` → `i.illust_ai_type != 2`; only `ai` → `i.illust_ai_type = 2`; both `false` → early return empty result.
   - Rating (`show_safe`, `show_r18`, `show_r18g`):
     - Build allowed `x_restrict` set (`0` for Safe, `1` for R-18, `2` for R-18G); if empty → early return empty result; if all 3 → no clause; otherwise `i.x_restrict IN (...)`.

2. **Main search query (`search_query`)**:
   - Split whitespace-separated terms (AND across terms) or match trimmed phrase case-insensitively (`LIKE '%' || ? || '%'` with escaped `%` and `_`) across:
     - `i.title`
     - `i.caption`
     - `u.name` and `u.account` (via `JOIN users u ON u.id = i.user_id`)
     - `EXISTS (SELECT 1 FROM illust_tags it JOIN tags t ON t.id = it.tag_id WHERE it.illust_id = i.id AND (lower(t.name) LIKE ? OR lower(COALESCE(t.translated_name, '')) LIKE ?))`

3. **Include / Exclude tag filters**:
   - Include (AND): for each included tag, `EXISTS (SELECT 1 FROM illust_tags it JOIN tags t ON t.id = it.tag_id WHERE it.illust_id = i.id AND t.name = ?)` (or `GROUP BY` + `HAVING COUNT(DISTINCT t.id) = N` — single clean SQL pass leveraging `idx_illust_tags_tag_id`!).
   - Exclude (NOT ANY): `NOT EXISTS (SELECT 1 FROM illust_tags it JOIN tags t ON t.id = it.tag_id WHERE it.illust_id = i.id AND t.name IN (...))`.

4. **Dynamic Tag List Query (`query_tags`)**:
   - Computes tag usage counts over the **currently filtered illustration set** (matching all checkboxes, main search query, included tags, and excluded tags).
   - Also ensures currently `included` or `excluded` tags remain visible (or easily removable) even if their count drops to `0`, and applies `tag_search_query` against both `lower(t.name)` and `lower(COALESCE(t.translated_name, ''))`.
   - Orders by `count DESC, t.name ASC`.

5. **Combined Query Entrypoint**:
   - `query_workspace(&self, filter: &FilterState) -> Result<WorkspaceQueryResult, DbError>` returning both the ordered `Vec<IllustCard>` (and total count) and `Vec<TagRow>` cleanly in a single async call so grid and tag counts stay 100% in sync.

## Verification

- Comprehensive integration tests using `BookmarkStore::open_in_memory()` with realistic synthetic fixtures (public/private, AI/non-AI, Safe/R-18/R-18G, Japanese + translated tags, multiple artists, varied dates/bookmark counts/bookmark orders):
  - Default `FilterState` returns only `public + non-AI + safe` bookmarks in `NewestLiked` order.
  - Every checkbox combination works, including unchecking all options in a group returning `0` results.
  - All 5 sort orders (`NewestLiked`, `OldestLiked`, `Newer`, `Oldest`, `Popular`) return exact expected IDs.
  - Main search matches `title`, `caption`, artist `name`/`account`, Japanese tag `name`, and English `translated_name`.
  - Multiple `include_tags` use AND intersection; `exclude_tags` remove matching illusts; combining both works.
  - Dynamic tag list counts update when checkboxes, main search, or include/exclude tags change, and `tag_search_query` matches both JP and EN names.
  - Re-upserting an illustration updates `bookmark_private` and `total_bookmarks` without duplicating tags or rows.
