# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-23

Initial release of Pixiview, a minimal dark desktop Pixiv explorer and bookmark organizer built with Rust, GPUI Kit, and Turso.

### Added

- **Sign-in & session persistence**: Embedded Pixiv OAuth2 PKCE + web session (`PHPSESSID`) sign-in via GPUI WebView with private local session storage, automatic session restore, token refresh, and sign-out.
- **Local Bookmarks sync & instant filtering**: Resumable incremental bookmark sync into an embedded Turso SQLite database (public bookmarks, private bookmarks, and user bookmark tags) paired with a compact in-memory index supporting sub-millisecond full-text search, 5 sort modes, visibility/AI/age-rating/tag-source checkboxes, and side-by-side tag & artist include/exclude filters.
- **Discovery, Rankings & Following Feed**: Infinite-scrolling 6-wide illustration grids across Discovery (Home), Rankings (All-ages and R-18 categories), and Following Feed (All, Public, Private).
- **Global Search**: Trending tags landing (with hover shortcut to open featured illustrations), tag autocomplete suggestions with keyboard navigation, Pixpedia tag banner, related tag chips, full filter bar (defaulting to Safe), Popular preview support, and artist search.
- **Artist profiles**: Banner, avatar, public/private follow controls, social links extracted from Pixiv profile/web/bio data, Illustrations/Manga/Bookmarks grids, and Similar artists.
- **Illustration detail & fullscreen lightbox**: High-resolution multi-page image viewer, fullscreen lightbox with arrow panning and `Cmd/Ctrl + + / - / 0` zoom, source-list previous/next navigation, comments, infinite-scroll recommended works, Like, and Save to Downloads.
- **Favorites editor sidebar**: Rapid tag curation with 10-tag cap, type-to-filter & custom tag creation, public/private toggle, and auto-applied Japanese tags with private R-18 default on first bookmark.
- **Image cache**: Local disk cache for Pixiv artwork and avatars capped at 3 GiB with automatic oldest-file eviction.
- **Keyboard navigation**: 3-pane keyboard navigation and shortcuts across the sidebar (`Cmd/Ctrl + 1`), content (`Cmd/Ctrl + 2`), favorites editor (`Cmd/Ctrl + 3`), tabs, search (`Cmd/Ctrl + K`), history (`Alt + Left/Right`), and detail actions (`Cmd/Ctrl + F/P/L/S/Enter/Arrows`).
- **Cross-platform releases**: Packaged builds for macOS (Apple Silicon `.dmg`), Windows (x86_64 and ARM64 NSIS installers), and Linux (x86_64 and ARM64 `.AppImage`) with SHA-256 checksums and bundled third-party license notices.
