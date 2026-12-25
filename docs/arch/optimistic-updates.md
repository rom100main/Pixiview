---
commit: 88fb0b0
---

# Optimistic vs. Non-Optimistic Operations

Snapshot of which main user actions update the UI immediately before Pixiv / local DB confirmation, and which wait for completion.

## Optimistic

| Element | Immediate UI update | On failure | Code |
| --- | --- | --- | --- |
| **Heart / Favorite (add)** | Flips heart on cards & detail view immediately (`AppEvent::BookmarkMutated`) | Rolls back heart to unbookmarked + shows error | `src/ui/mod.rs`, `src/ui/favorites_panel/mod.rs` |
| **Favorites editor mutations** (tags, public/private, remove) | Updates editor state & card hearts immediately | Shows error alert (no local rollback of editor tags/visibility) | `src/ui/favorites_panel/mod.rs` |
| **Artist Follow / Unfollow** | Flips Follow button via `followed_overrides` (`AppEvent::ArtistFollowMutated`) | Rolls back `followed_overrides` (artist profile local `follow_state` does not roll back) | `src/ui/services.rs`, `src/ui/pages/artist_profile/mod.rs` |
| **Like (いいね)** | Marks artwork as `"Liked"` immediately (`liked_ids`) | Removes from `liked_ids` + shows error if still on that artwork | `src/ui/pages/illust_detail/mod.rs` |

## Non-Optimistic

| Element | Behavior | Code |
| --- | --- | --- |
| **Save to Downloads** | Shows `"Saving…"` until files finish writing to disk, then `"Saved"` | `src/ui/pages/illust_detail/mod.rs` |
| **Local Bookmarks grid & `FOLLOWING` sidebar** | Wait for Pixiv API + Turso write-through + `schedule_index_reload` after bookmark/follow mutations | `src/ui/services.rs`, `src/ui/sync.rs` |
| **Opening Favorites editor** | Clears panel and shows loading state until `illust_bookmark_detail` returns | `src/ui/favorites_panel/mod.rs` |
| **Auth (OAuth login & token refresh)** | Shows restoring/login state until token exchange succeeds | `src/ui/auth.rs` |
| **Bookmark Sync** | Streams live progress while syncing Pixiv → Turso | `src/ui/sync.rs` |
| **Read / browse views** | Feeds, rankings, search, autocomplete, artist profile, illust detail, comments, related works, and images wait for data | `src/ui/pages/` |
