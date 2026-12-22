//! Page-by-page App API bookmark stream and Web Ajax user-tag stream implementations.
use std::collections::HashSet;

use super::order::PageOrderTracker;
use super::retry::{run_web_with_rate_limit, run_with_auth_and_rate_limit};
use super::state::{
    clear_stream_cursor, load_stream_cursor, resume_web_tags_offset_key, save_stream_cursor,
};
use super::{BookmarkApi, PhaseOutcome, SyncContext, SyncProgress, SyncTotals};
use crate::db::{UpsertBookmark, UpsertFollowedArtist, UpsertTag, UpsertUser};
use crate::pixiv::{
    ApiError, AuthSession, BookmarkRestrict, PhpSessionId, PixivIllust, sleep_abortable,
};

const WEB_AJAX_PAGE_LIMIT: usize = 100;

pub fn illust_to_upsert(
    illust: PixivIllust,
    bookmark_private: bool,
    bookmark_order: i64,
) -> UpsertBookmark {
    let image_urls_json = serde_json::to_string(&illust.image_urls).unwrap_or_else(|_| "{}".into());
    let meta_pages_json = serde_json::to_string(&illust.meta_pages).unwrap_or_else(|_| "[]".into());
    let tools_json = serde_json::to_string(&illust.tools).unwrap_or_else(|_| "[]".into());
    let square_medium_url = if illust.image_urls.square_medium.is_empty() {
        illust.image_urls.medium.clone()
    } else {
        illust.image_urls.square_medium
    };

    UpsertBookmark {
        id: illust.id,
        user: UpsertUser {
            id: illust.user.id,
            name: illust.user.name,
            account: illust.user.account,
            profile_image_url: illust.user.profile_image_urls.medium,
            is_followed: illust.user.is_followed,
        },
        title: illust.title,
        illust_type: illust.illust_type,
        caption: illust.caption,
        create_date: illust.create_date,
        page_count: illust.page_count,
        width: illust.width,
        height: illust.height,
        sanity_level: illust.sanity_level,
        total_view: illust.total_view,
        total_bookmarks: illust.total_bookmarks,
        visible: illust.visible,
        x_restrict: illust.x_restrict,
        illust_ai_type: illust.illust_ai_type,
        bookmark_private,
        bookmark_order,
        square_medium_url,
        medium_url: illust.image_urls.medium,
        large_url: illust.image_urls.large,
        image_urls_json,
        meta_pages_json,
        tools_json,
        tags: illust
            .tags
            .into_iter()
            .map(|tag| UpsertTag {
                name: tag.name,
                translated_name: tag.translated_name,
            })
            .collect(),
    }
}

fn build_page_batch(
    illusts: Vec<PixivIllust>,
    orders: Vec<i64>,
    restrict: BookmarkRestrict,
    known_ids: &mut HashSet<i64>,
) -> (Vec<UpsertBookmark>, usize) {
    let mut page_new: usize = 0;
    let mut batch = Vec::with_capacity(illusts.len());
    for (illust, bookmark_order) in illusts.into_iter().zip(orders) {
        if known_ids.insert(illust.id) {
            page_new = page_new.saturating_add(1);
        }
        batch.push(illust_to_upsert(
            illust,
            restrict.is_private(),
            bookmark_order,
        ));
    }
    (batch, page_new)
}

pub async fn sync_bookmark_metadata<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    restrict: BookmarkRestrict,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let mut known_ids: HashSet<i64> = ctx
        .store
        .existing_illust_ids(restrict.is_private())
        .await
        .map_err(|error| error.to_string())?;

    let (mut next_url, prev_max_id) = if incremental {
        (None, None)
    } else {
        load_stream_cursor(ctx.store, restrict).await?
    };

    if next_url.is_some() {
        let scope = restrict.as_api_str();
        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(format!("Resuming {scope} bookmarks…")));
    }

    let mut tracker = PageOrderTracker::with_previous_max_id(prev_max_id);
    let mut consecutive_duplicate_pages: usize = 0;

    loop {
        let next_cursor = next_url.clone();
        let page = match run_with_auth_and_rate_limit(
            ctx.api,
            session,
            ctx.config,
            totals,
            ctx.progress_tx,
            |token, user_id| {
                let cursor = next_cursor.clone();
                async move {
                    ctx.api
                        .fetch_bookmarks_page(&token, user_id, restrict, cursor.as_deref())
                        .await
                }
            },
        )
        .await
        {
            Ok(page) => page,
            Err(error) if error.requires_reauth() => {
                return Ok(PhaseOutcome::ReauthRequired(error.to_string()));
            }
            Err(error) if next_url.is_some() && error.is_bad_request() => {
                eprintln!(
                    "[pixiview][sync] ending {} stream early after persistent HTTP 400 on cursor={next_url:?}: {error}",
                    restrict.as_api_str()
                );
                break;
            }
            Err(error) => return Err(error.to_string()),
        };

        if page.illusts.is_empty() {
            break;
        }

        let orders = tracker.assign_page(page.illusts.len(), page.next_url.as_deref());
        let (batch, page_new) = build_page_batch(page.illusts, orders, restrict, &mut known_ids);
        let dirty = !incremental || page_new > 0;

        if dirty {
            ctx.store
                .upsert_bookmarks(&batch)
                .await
                .map_err(|error| error.to_string())?;
        }

        next_url = page.next_url.filter(|url| !url.trim().is_empty());
        if !incremental {
            save_stream_cursor(
                ctx.store,
                restrict,
                next_url.as_deref(),
                tracker.previous_max_id(),
            )
            .await?;
        }

        totals.fetched = totals.fetched.saturating_add(batch.len());
        totals.new_count = totals.new_count.saturating_add(page_new);
        let _ = ctx.progress_tx.unbounded_send(SyncProgress::BatchSaved {
            fetched: totals.fetched,
            new_count: totals.new_count,
            dirty,
        });

        consecutive_duplicate_pages = if page_new == 0 {
            consecutive_duplicate_pages.saturating_add(1)
        } else {
            0
        };

        if (incremental && consecutive_duplicate_pages >= ctx.config.duplicate_page_stop_threshold)
            || next_url.is_none()
        {
            break;
        }

        sleep_abortable(totals.page_delay).await;
    }

    if !incremental {
        clear_stream_cursor(ctx.store, restrict).await;
    }

    Ok(PhaseOutcome::Done)
}

fn web_tags_progress_label(scope: &str, offset: usize, total: usize) -> String {
    if total > 0 {
        format!(
            "Syncing {scope} bookmark tags ({}/{total})…",
            offset.min(total)
        )
    } else {
        format!("Syncing {scope} bookmark tags ({offset})…")
    }
}

pub async fn sync_user_bookmark_tags<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    php_session_id: &PhpSessionId,
    user_id: i64,
    restrict: BookmarkRestrict,
    incremental: bool,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let scope = restrict.as_api_str();
    let mut offset: usize = if incremental {
        0
    } else {
        ctx.store
            .get_sync_state(resume_web_tags_offset_key(restrict))
            .await
            .map_err(|error| error.to_string())?
            .and_then(|raw| raw.parse::<usize>().ok())
            .unwrap_or(0)
    };
    let mut consecutive_unchanged_pages: usize = 0;

    loop {
        let current_offset = offset;
        let page = match run_web_with_rate_limit(
            ctx.config,
            totals,
            ctx.progress_tx,
            || async move {
                ctx.api
                    .fetch_web_bookmark_tags_page(
                        php_session_id,
                        user_id,
                        restrict,
                        current_offset,
                        WEB_AJAX_PAGE_LIMIT,
                    )
                    .await
            },
        )
        .await
        {
            Ok(page) => page,
            Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                eprintln!(
                    "[pixiview][sync] PHPSESSID web session expired or rejected while fetching {scope} bookmark tags — requesting reconnect"
                );
                return Ok(PhaseOutcome::ReauthRequired(
                    "Your Pixiv web session expired. Sign in again to sync bookmark tags."
                        .to_owned(),
                ));
            }
            Err(error) => return Err(error.to_string()),
        };

        if page.works_count == 0 {
            break;
        }

        let batch: Vec<(i64, Vec<String>)> = page
            .entries
            .into_iter()
            .map(|entry| (entry.illust_id, entry.tags))
            .collect();
        let changed = ctx
            .store
            .upsert_user_bookmark_tags_batch(&batch)
            .await
            .map_err(|error| error.to_string())?;

        offset = offset.saturating_add(page.works_count);
        if !incremental {
            ctx.store
                .set_sync_state(resume_web_tags_offset_key(restrict), &offset.to_string())
                .await
                .map_err(|error| error.to_string())?;
        }

        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::Phase(web_tags_progress_label(
                scope, offset, page.total,
            )));

        if changed > 0 {
            let _ = ctx.progress_tx.unbounded_send(SyncProgress::BatchSaved {
                fetched: totals.fetched,
                new_count: totals.new_count,
                dirty: true,
            });
            consecutive_unchanged_pages = 0;
        } else {
            consecutive_unchanged_pages = consecutive_unchanged_pages.saturating_add(1);
        }

        let reached_end =
            page.works_count < WEB_AJAX_PAGE_LIMIT || (page.total > 0 && offset >= page.total);
        if reached_end
            || (incremental
                && consecutive_unchanged_pages >= ctx.config.duplicate_page_stop_threshold)
        {
            break;
        }

        sleep_abortable(totals.page_delay).await;
    }

    if !incremental {
        let _ = ctx
            .store
            .delete_sync_state(resume_web_tags_offset_key(restrict))
            .await;
    }

    Ok(PhaseOutcome::Done)
}

/// Fetches all followed artists (`public` and `private`) via `/v1/user/following`
/// and replaces the local `followed_artists` cache used by the left sidebar.
pub async fn sync_followed_artists<A: BookmarkApi>(
    ctx: &SyncContext<'_, A>,
    session: &mut AuthSession,
    totals: &mut SyncTotals,
) -> Result<PhaseOutcome, String> {
    let mut collected: Vec<UpsertFollowedArtist> = Vec::new();
    let mut seq: i64 = 1_000_000;

    for (idx, restrict) in [BookmarkRestrict::Public, BookmarkRestrict::Private]
        .into_iter()
        .enumerate()
    {
        if idx > 0 {
            sleep_abortable(ctx.config.stream_delay).await;
        }
        let scope = restrict.as_api_str();
        let _ = ctx.progress_tx.unbounded_send(SyncProgress::Phase(format!(
            "Syncing {scope} followed artists…"
        )));
        let mut next_url: Option<String> = None;

        loop {
            let cursor = next_url.clone();
            let page = match run_with_auth_and_rate_limit(
                ctx.api,
                session,
                ctx.config,
                totals,
                ctx.progress_tx,
                |token, user_id| {
                    let next = cursor.clone();
                    async move {
                        ctx.api
                            .fetch_following_page(&token, user_id, restrict, next.as_deref())
                            .await
                    }
                },
            )
            .await
            {
                Ok(page) => page,
                Err(error) if error.requires_reauth() => {
                    return Ok(PhaseOutcome::ReauthRequired(error.to_string()));
                }
                Err(error) if next_url.is_some() && error.is_bad_request() => break,
                Err(error) => {
                    // Don't fail the whole bookmark sync if followed artists hit a transient error.
                    eprintln!(
                        "[pixiview][sync] skipping remaining {scope} followed artists after error: {error}"
                    );
                    return Ok(PhaseOutcome::Done);
                }
            };

            if page.user_previews.is_empty() {
                break;
            }
            for preview in page.user_previews {
                collected.push(UpsertFollowedArtist {
                    user_id: preview.user.id,
                    name: preview.user.name,
                    account: preview.user.account,
                    profile_image_url: preview.user.profile_image_urls.medium,
                    private: restrict.is_private(),
                    follow_order: seq,
                });
                seq = seq.saturating_sub(1);
            }

            next_url = page.next_url.filter(|url| !url.trim().is_empty());
            if next_url.is_none() {
                break;
            }
            sleep_abortable(totals.page_delay).await;
        }
    }

    if !collected.is_empty() {
        ctx.store
            .replace_followed_artists(&collected)
            .await
            .map_err(|error| error.to_string())?;
        let _ = ctx
            .progress_tx
            .unbounded_send(SyncProgress::FollowedArtistsUpdated);
    }

    Ok(PhaseOutcome::Done)
}
