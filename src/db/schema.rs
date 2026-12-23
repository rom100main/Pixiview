//! Embedded Turso `SQLite` DDL statements and read-only schema verification queries.

pub const SCHEMA_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS users (
        id                INTEGER PRIMARY KEY NOT NULL,
        name              TEXT NOT NULL,
        account           TEXT NOT NULL,
        profile_image_url TEXT,
        is_followed       INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE INDEX IF NOT EXISTS idx_users_name ON users (name)",
    "CREATE INDEX IF NOT EXISTS idx_users_account ON users (account)",
    "CREATE TABLE IF NOT EXISTS illusts (
        id                  INTEGER PRIMARY KEY NOT NULL,
        user_id             INTEGER NOT NULL REFERENCES users(id),
        title               TEXT NOT NULL,
        illust_type         TEXT NOT NULL,
        caption             TEXT NOT NULL,
        create_date         TEXT NOT NULL,
        page_count          INTEGER NOT NULL,
        width               INTEGER NOT NULL,
        height              INTEGER NOT NULL,
        sanity_level        INTEGER NOT NULL,
        total_view          INTEGER NOT NULL,
        total_bookmarks     INTEGER NOT NULL,
        visible             INTEGER NOT NULL,
        x_restrict          INTEGER NOT NULL,
        illust_ai_type      INTEGER NOT NULL,
        bookmark_private    INTEGER NOT NULL,
        bookmark_order      INTEGER NOT NULL,
        square_medium_url   TEXT NOT NULL,
        medium_url          TEXT NOT NULL,
        large_url           TEXT,
        image_urls_json     TEXT NOT NULL,
        meta_pages_json     TEXT NOT NULL,
        tools_json          TEXT NOT NULL,
        search_text         TEXT NOT NULL DEFAULT ''
    )",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_order ON illusts (bookmark_private, x_restrict, illust_ai_type, bookmark_order DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_popular ON illusts (bookmark_private, x_restrict, illust_ai_type, total_bookmarks DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_filter_date ON illusts (bookmark_private, x_restrict, illust_ai_type, create_date DESC, id DESC)",
    "CREATE INDEX IF NOT EXISTS idx_illusts_user_id ON illusts (user_id)",
    "CREATE TABLE IF NOT EXISTS tags (
        id                    INTEGER PRIMARY KEY AUTOINCREMENT,
        name                  TEXT NOT NULL UNIQUE,
        translated_name       TEXT,
        name_lower            TEXT NOT NULL DEFAULT '',
        translated_name_lower TEXT
    )",
    "CREATE INDEX IF NOT EXISTS idx_tags_name_lower ON tags (name_lower)",
    "CREATE INDEX IF NOT EXISTS idx_tags_translated_name_lower ON tags (translated_name_lower)",
    "CREATE TABLE IF NOT EXISTS illust_tags (
        illust_id     INTEGER NOT NULL REFERENCES illusts(id) ON DELETE CASCADE,
        tag_id        INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
        from_illust   INTEGER NOT NULL DEFAULT 0,
        from_bookmark INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (illust_id, tag_id)
    )",
    "CREATE INDEX IF NOT EXISTS idx_illust_tags_tag_id ON illust_tags (tag_id, illust_id)",
    "CREATE TABLE IF NOT EXISTS sync_state (
        key   TEXT PRIMARY KEY NOT NULL,
        value TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS followed_artists (
        user_id           INTEGER PRIMARY KEY NOT NULL,
        name              TEXT NOT NULL,
        account           TEXT NOT NULL,
        profile_image_url TEXT,
        restrict          TEXT NOT NULL DEFAULT 'public',
        follow_order      INTEGER NOT NULL DEFAULT 0
    )",
];

pub const SCHEMA_VERIFY_QUERIES: &[&str] = &[
    "SELECT id, name, account, profile_image_url, is_followed FROM users LIMIT 0",
    "SELECT id, user_id, title, illust_type, caption, create_date, page_count, width, height, \
            sanity_level, total_view, total_bookmarks, visible, x_restrict, illust_ai_type, \
            bookmark_private, bookmark_order, square_medium_url, medium_url, large_url, \
            image_urls_json, meta_pages_json, tools_json, search_text \
     FROM illusts LIMIT 0",
    "SELECT id, name, translated_name, name_lower, translated_name_lower FROM tags LIMIT 0",
    "SELECT illust_id, tag_id, from_illust, from_bookmark FROM illust_tags LIMIT 0",
    "SELECT key, value FROM sync_state LIMIT 0",
    "SELECT user_id, name, account, profile_image_url, restrict, follow_order \
     FROM followed_artists LIMIT 0",
];
