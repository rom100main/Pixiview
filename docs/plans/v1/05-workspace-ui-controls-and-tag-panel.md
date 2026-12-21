# Milestone 5: Workspace UI Controls, Filters & Tag Panel

## Goal

Build the complete interactive filtering and sync control surface stacked above the grid in `WorkspaceView`, matching `docs/plans/v1.md` and the confirmed layout/default decisions using semantic `gpui-kit` components and Pixiv Blue styling.

## Visual Structure (Top-to-Bottom Stack)

```text
┌──────────────────────────────────────────────────────────────────────┐
│ TitleBar: Pixiview                                    [User / SignOut]│
├──────────────────────────────────────────────────────────────────────┤
│ [ Search title, artist, caption, tags... ] [ Sort ▾ ]   [ ↻ Sync ]   │
├──────────────────────────────────────────────────────────────────────┤
│ [✓] Public  [ ] Private  │  [✓] Non-AI  [ ] AI  │  [✓] Safe [ ] R-18 [ ] R-18G │
├──────────────────────────────────────────────────────────────────────┤
│ [ Filter tags (Japanese or English)... ]       Active: +tag1  -tag2  │
│ ┌──────────────────────────────────────────────────────────────────┐ │
│ │ オリジナル  original                              142   [+]  [-] │ │
│ │ 風景        scenery                                89   [+]  [-] │ │
│ │ 女の子      girl                                   64   [+]  [-] │ │
│ │ ... (virtualized scrollable tag list)                            │ │
│ └──────────────────────────────────────────────────────────────────┘ │
├──────────────────────────────────────────────────────────────────────┤
│ Result Grid (6 wide — implemented in Milestone 6)                    │
└──────────────────────────────────────────────────────────────────────┘
```

## Scope & Deliverables

### 1. Top Control Bar (`src/ui/toolbar.rs`)
```text
[ search input                ] [ sort button ] [ sync button ]
```
- **Search Input**:
  - `gpui_kit::component::input::{Input, InputState, InputEvent}` with placeholder `"Search bookmarks (title, artist, caption, tags)..."` and clear button.
  - Debounced (~150–200ms via GPUI `cx.spawn` + timer with `Generation` cancellation) on `InputEvent::Change`, immediate query on `InputEvent::PressEnter`.
- **Sort Button**:
  - `gpui_kit::component::select::{Select, SelectState}` (or dropdown button menu) with the 5 exact options:
    1. `Newest liked` (default)
    2. `Oldest liked`
    3. `Newer`
    4. `Oldest`
    5. `Popular`
  - Changing selection immediately updates `FilterState.sort` and triggers a DB re-query.
- **Sync Button**:
  - GPUI Kit icon button using `RefreshCw` (extended via `icon_assets!`) with tooltip (`"Sync bookmarks"` / `"Syncing bookmarks..."`).
  - While `syncing == true`:
    - Button is **disabled / not clickable** (`.disabled(true)` and click handler guards against `self.sync.syncing`).
    - Icon **continuously rotates** using GPUI's `AnimationExt::with_animation` (repeating 360° transform / rotation animation, or `gpui_kit::component::spinner::Spinner` styled with the sync icon rotation — verify `with_animation` + `Transformation::rotate` in `gpui-kit` so the exact sync icon rotates smoothly).
  - While idle: clicking triggers `self.start_sync(cx)` to update the Turso DB.
- Show a compact inline status / error banner (`gpui_kit::component::alert::Alert`) beneath the top bar when a sync or DB error occurs, with a dismiss or retry action.

### 2. Filter Checkboxes Row (`src/ui/filters.rs`)
- Horizontal flex row (`h_flex`) with subtle visual separators between the 3 semantic groups, using `gpui_kit::component::checkbox::Checkbox`:
  - **Bookmark visibility**:
    - `Public` — **checked by default**
    - `Private` — unchecked by default
  - **AI classification**:
    - `Non-AI` — **checked by default**
    - `AI` — unchecked by default
  - **Age rating**:
    - `Safe` — **checked by default**
    - `R-18` — unchecked by default
    - `R-18G` — unchecked by default
- Toggling any checkbox immediately updates `FilterState` and re-runs `BookmarkStore::query_workspace` (refreshing both the result set and the dynamic tag counts).
- Display a lightweight result summary on the right of the checkbox row (e.g. `"1,240 bookmarks"` or `"Syncing… 340 fetched"`).

### 3. Tag Search & Virtualized Tag List (`src/ui/tag_panel.rs`)
- Stacked vertically between the checkboxes row and the 6-wide result grid, with a bounded height (e.g., `h_48` / ~`12rem`–`14rem`, or collapsible height budget so the 6-wide grid below always gets ample viewport space).
- **Tag Search Input**:
  - `Input::new(&self.tag_search_input)` with placeholder `"Filter tags..."`, matching Japanese `name` and English `translated_name` (case-insensitive, debounced ~100ms).
  - Next to or beneath the tag search input, optionally render compact active filter pills/badges for currently included (Pixiv Blue) and excluded (muted/destructive) tags with one-click removal so active tag filters remain visible even while typing another tag search.
- **Virtualized Tag List**:
  - Rendered with GPUI `uniform_list` + `Scrollbar::vertical` (same pattern as WaveCloud's sidebar playlist list) so thousands of tags scroll at 60+ fps.
  - Each row (`h_flex`, fixed uniform height e.g. `32px`):
    - Left: Japanese tag `name` (primary foreground text) followed inline by `translated_name` in muted/greyed text (`cx.theme().muted_foreground`), truncated cleanly with ellipsis on narrow windows.
    - Right: dynamic usage count (`cx.theme().muted_foreground`, tabular spacing), **Include** button (`+` icon, highlighted in Pixiv Blue when active), and **Exclude** button (`−` icon, highlighted in destructive/accent style when active).
  - Mutually exclusive toggle semantics:
    - Clicking Include on a Neutral tag → adds to `include_tags`.
    - Clicking Include on an Included tag → removes from `include_tags` (returns to Neutral).
    - Clicking Include on an Excluded tag → moves from `exclude_tags` to `include_tags`.
    - Symmetric behavior for Exclude.
  - List order: sorted by dynamic usage count descending (most used by the user under current filters first).

### 4. Reactive Query Pipeline (`src/ui/mod.rs`)
- Maintain a `query_generation: Generation` counter (WaveCloud pattern) so rapid typing or checkbox clicking discards out-of-order async Turso responses.
- Any change to `FilterState` OR any completed sync batch triggers `schedule_query(cx)` which queries Turso off the UI thread and updates `self.results` (`Arc<[IllustCard]>`) and `self.tags` (`Arc<[TagRow]>`).

## Verification

- Pure unit tests for tag toggle state transitions (`Neutral <-> Included <-> Excluded`) and `FilterState::default()` verifying exact defaults (`Public`, `Non-AI`, `Safe` checked; `Private`, `AI`, `R-18`, `R-18G` unchecked; `SortOrder::NewestLiked`).
- Pure unit tests for generation-guarded query invalidation.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Manual smoke check:
  - Typing in main search bar updates results and dynamic tag counts.
  - Changing sort order re-orders results across all 5 modes.
  - Clicking Sync disables the button and smoothly rotates the sync icon until completion.
  - Toggling any of the 7 checkboxes updates both counts and visible tags immediately.
  - Searching in the tag box filters by Japanese and English; clicking Include/Exclude updates the list and counts smoothly.
