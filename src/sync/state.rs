//! Persisted `sync_state` keys and resume cursor helpers for interrupted syncs.
use crate::db::BookmarkStore;
use crate::pixiv::BookmarkRestrict;

pub const OWNER_USER_ID_KEY: &str = "owner_user_id";
pub const FULL_SYNC_COMPLETED_KEY: &str = "full_sync_completed";
pub const WEB_TAGS_FULL_SYNC_COMPLETED_KEY: &str = "web_tags_full_sync_completed";

pub const fn resume_next_url_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_next_url",
        BookmarkRestrict::Private => "resume_private_next_url",
    }
}

pub const fn resume_prev_max_id_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_prev_max_id",
        BookmarkRestrict::Private => "resume_private_prev_max_id",
    }
}

pub const fn resume_stream_done_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_done",
        BookmarkRestrict::Private => "resume_private_done",
    }
}

pub const fn resume_web_tags_offset_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_web_tags_offset",
        BookmarkRestrict::Private => "resume_private_web_tags_offset",
    }
}

pub const fn resume_tags_done_key(restrict: BookmarkRestrict) -> &'static str {
    match restrict {
        BookmarkRestrict::Public => "resume_public_tags_done",
        BookmarkRestrict::Private => "resume_private_tags_done",
    }
}

pub async fn load_stream_cursor(
    store: &BookmarkStore,
    restrict: BookmarkRestrict,
) -> Result<(Option<String>, Option<i64>), String> {
    let saved_url = store
        .get_sync_state(resume_next_url_key(restrict))
        .await
        .map_err(|error| error.to_string())?
        .filter(|url| !url.trim().is_empty());
    let saved_prev_max_id = store
        .get_sync_state(resume_prev_max_id_key(restrict))
        .await
        .map_err(|error| error.to_string())?
        .and_then(|raw| raw.parse::<i64>().ok());
    Ok((saved_url, saved_prev_max_id))
}

pub async fn save_stream_cursor(
    store: &BookmarkStore,
    restrict: BookmarkRestrict,
    next_url: Option<&str>,
    prev_max_id: Option<i64>,
) -> Result<(), String> {
    if let Some(cursor) = next_url {
        store
            .set_sync_state(resume_next_url_key(restrict), cursor)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(max_id) = prev_max_id {
            store
                .set_sync_state(resume_prev_max_id_key(restrict), &max_id.to_string())
                .await
                .map_err(|error| error.to_string())?;
        }
    } else {
        clear_stream_cursor(store, restrict).await;
    }
    Ok(())
}

pub async fn clear_stream_cursor(store: &BookmarkStore, restrict: BookmarkRestrict) {
    let _ = store.delete_sync_state(resume_next_url_key(restrict)).await;
    let _ = store
        .delete_sync_state(resume_prev_max_id_key(restrict))
        .await;
}

pub async fn clear_bookmarks_resume_state(store: &BookmarkStore) {
    for restrict in [BookmarkRestrict::Public, BookmarkRestrict::Private] {
        clear_stream_cursor(store, restrict).await;
        let _ = store
            .delete_sync_state(resume_stream_done_key(restrict))
            .await;
    }
}

pub async fn clear_web_tags_resume_state(store: &BookmarkStore) {
    for restrict in [BookmarkRestrict::Public, BookmarkRestrict::Private] {
        let _ = store
            .delete_sync_state(resume_web_tags_offset_key(restrict))
            .await;
        let _ = store
            .delete_sync_state(resume_tags_done_key(restrict))
            .await;
    }
}

pub async fn ensure_owner_matches(store: &BookmarkStore, user_id: i64) -> Result<(), String> {
    let user_id_str = user_id.to_string();
    let existing_owner = store
        .get_sync_state(OWNER_USER_ID_KEY)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(owner) = existing_owner
        && owner != user_id_str
    {
        store
            .clear_all_bookmarks()
            .await
            .map_err(|error| error.to_string())?;
    }
    store
        .set_sync_state(OWNER_USER_ID_KEY, &user_id_str)
        .await
        .map_err(|error| error.to_string())
}
