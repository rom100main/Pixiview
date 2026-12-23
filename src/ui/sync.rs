//! Background sync orchestration, retry countdown formatting, and DB index reload for [`AppServices`].
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{Context, Task};

use super::events::AppEvent;
use super::services::AppServices;
use crate::auth::{StoredSession, save_session};
use crate::pixiv::run_on_tokio;
use crate::sync::{SyncConfig, SyncProgress, run_bookmark_sync};

#[derive(Clone, Debug)]
pub struct RetryNotice {
    pub reason: String,
    pub attempt: usize,
    pub max_attempts: usize,
    pub retry_at: Instant,
}

#[derive(Default)]
pub struct SyncState {
    pub syncing: bool,
    pub fetched_count: usize,
    pub new_count: usize,
    pub phase: Option<String>,
    pub retry: Option<RetryNotice>,
    pub last_status: Option<String>,
    pub status: Option<String>,
    pub task: Option<Task<()>>,
    pub countdown_task: Option<Task<()>>,
}

impl SyncState {
    pub fn live_status(&self, now: Instant) -> Option<String> {
        if let Some(retry) = &self.retry {
            let remaining = retry.retry_at.checked_duration_since(now).map_or(0, |dur| {
                dur.as_secs()
                    .saturating_add(u64::from(dur.subsec_nanos() > 0))
            });
            let when = if remaining == 0 {
                "now".to_owned()
            } else {
                format!("in {remaining}s")
            };
            return Some(format!(
                "Retrying ({}/{}) {when}: {}",
                retry.attempt, retry.max_attempts, retry.reason
            ));
        }
        if self.syncing {
            return Some(
                self.phase
                    .clone()
                    .unwrap_or_else(|| "Syncing bookmarks…".to_owned()),
            );
        }
        self.last_status.clone()
    }

    pub fn toolbar_summary(&self, total_shown: usize, now: Instant) -> String {
        if self.syncing {
            let headline = self
                .live_status(now)
                .unwrap_or_else(|| "Syncing…".to_owned());
            if self.fetched_count > 0 {
                return format!(
                    "{headline} · {} fetched ({} new) · {total_shown} shown",
                    self.fetched_count, self.new_count
                );
            }
            return format!("{headline} · {total_shown} shown");
        }
        if let Some(last) = &self.last_status {
            return format!("{total_shown} bookmarks · {last}");
        }
        format!("{total_shown} bookmarks")
    }
}

impl AppServices {
    /// Starts a background Pixiv bookmark sync unless one is already running.
    pub fn start_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync.syncing {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        self.sync.syncing = true;
        self.sync.fetched_count = 0;
        self.sync.new_count = 0;
        self.sync.phase = Some("Starting sync…".to_owned());
        self.sync.retry = None;
        self.sync.countdown_task = None;
        self.sync.status = None;
        cx.emit(AppEvent::SyncUpdated);
        cx.notify();

        let (progress_tx, mut progress_rx) = mpsc::unbounded();
        let client = self.client.clone();
        let store = self.store.clone();
        let worker = cx.spawn(async move |_, _| {
            let _ = run_on_tokio(async move {
                run_bookmark_sync(&client, &store, session, SyncConfig::default(), progress_tx)
                    .await;
            })
            .await;
        });

        self.sync.task = Some(cx.spawn(async move |this, cx| {
            let _worker_guard = worker;
            while let Some(event) = progress_rx.next().await {
                let should_continue = this
                    .update(cx, |this, cx| this.handle_sync_event(event, cx))
                    .unwrap_or(false);
                if !should_continue {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.sync.syncing = false;
                this.sync.retry = None;
                this.sync.countdown_task = None;
                this.sync.task = None;
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
            });
        }));
    }

    fn start_retry_countdown(&mut self, retry_at: Instant, cx: &Context<Self>) {
        self.sync.countdown_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        cx.emit(AppEvent::SyncUpdated);
                        cx.notify();
                        this.sync.retry.is_some()
                            && retry_at.checked_duration_since(Instant::now()).is_some()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn handle_sync_event(&mut self, event: SyncProgress, cx: &mut Context<Self>) -> bool {
        match event {
            SyncProgress::Phase(phase) => {
                self.sync.phase = Some(phase);
                self.sync.retry = None;
                self.sync.countdown_task = None;
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
                true
            }
            SyncProgress::Retrying {
                reason,
                attempt,
                max_attempts,
                retry_at,
            } => {
                self.sync.retry = Some(RetryNotice {
                    reason,
                    attempt,
                    max_attempts,
                    retry_at,
                });
                self.start_retry_countdown(retry_at, cx);
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
                true
            }
            SyncProgress::BatchSaved {
                fetched,
                new_count,
                dirty,
            } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                if dirty {
                    self.schedule_index_reload(cx);
                }
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
                true
            }
            SyncProgress::FollowedArtistsUpdated => {
                self.schedule_index_reload(cx);
                true
            }
            SyncProgress::SessionRefreshed(session) => {
                let stored = StoredSession {
                    refresh_token: session.refresh_token.clone(),
                    php_session_id: session.php_session_id.clone(),
                    user: session.user.clone(),
                };
                let _ = save_session(&stored);
                self.auth.session = Some(session);
                cx.emit(AppEvent::SessionUpdated);
                true
            }
            SyncProgress::ReauthRequired(reason) => {
                self.request_reconnect(reason, cx);
                false
            }
            SyncProgress::Completed { fetched, new_count } => {
                self.sync.fetched_count = fetched;
                self.sync.new_count = new_count;
                self.sync.syncing = false;
                self.sync.phase = None;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                self.sync.status = None;
                self.sync.last_status = Some(if new_count > 0 {
                    format!("Last sync: +{new_count} new ({fetched} checked)")
                } else {
                    format!("Last sync: up to date ({fetched} checked)")
                });
                if new_count > 0 || self.index.is_none() {
                    self.schedule_index_reload(cx);
                }
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
                false
            }
            SyncProgress::Failed(message) => {
                self.sync.syncing = false;
                self.sync.phase = None;
                self.sync.retry = None;
                self.sync.countdown_task = None;
                self.sync.last_status = Some(format!("Last sync failed: {message}"));
                self.sync.status = Some(message);
                cx.emit(AppEvent::SyncUpdated);
                cx.notify();
                false
            }
        }
    }

    /// Loads a fresh in-memory [`crate::db::BookmarkIndex`] snapshot and ranked followed artists
    /// from Turso off the UI thread.
    pub fn schedule_index_reload(&mut self, cx: &Context<Self>) {
        let generation = self.index_generation.bump();
        let store = self.store.clone();

        self.index_task = Some(cx.spawn(async move |this, cx| {
            let result = run_on_tokio(async move {
                let index = store
                    .load_index()
                    .await
                    .map(Arc::new)
                    .map_err(|error| error.to_string())?;
                let followed = store
                    .list_followed_artists_ranked()
                    .await
                    .map(Arc::from)
                    .map_err(|error| error.to_string())?;
                let user_tags = store
                    .list_user_bookmark_tags_ranked()
                    .await
                    .map(Arc::from)
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>((index, followed, user_tags))
            })
            .await
            .and_then(|inner| inner);

            let _ = this.update(cx, |this, cx| {
                if this.index_generation != generation {
                    return;
                }
                match result {
                    Ok((index, followed, user_tags)) => {
                        this.index = Some(index);
                        this.followed_artists = followed;
                        this.user_tags = user_tags;
                        this.index_status = None;
                    }
                    Err(error) => {
                        this.index_status = Some(error);
                    }
                }
                cx.emit(AppEvent::IndexReloaded);
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{RetryNotice, SyncState};

    #[test]
    fn formats_live_retry_countdown_phase_and_last_status() {
        let now = Instant::now();
        let retry_at = now.checked_add(Duration::from_secs(14)).unwrap_or(now);

        let mut state = SyncState {
            syncing: true,
            fetched_count: 90,
            new_count: 5,
            phase: Some("Syncing public bookmarks…".to_owned()),
            ..SyncState::default()
        };
        assert_eq!(
            state.toolbar_summary(42, now),
            "Syncing public bookmarks… · 90 fetched (5 new) · 42 shown"
        );

        state.retry = Some(RetryNotice {
            reason: "Rate limited by Pixiv".to_owned(),
            attempt: 2,
            max_attempts: 4,
            retry_at,
        });
        assert_eq!(
            state.live_status(now).as_deref(),
            Some("Retrying (2/4) in 14s: Rate limited by Pixiv")
        );

        state.syncing = false;
        state.retry = None;
        state.phase = None;
        state.last_status = Some("Last sync: +5 new (90 checked)".to_owned());
        assert_eq!(
            state.toolbar_summary(42, now),
            "42 bookmarks · Last sync: +5 new (90 checked)"
        );
    }
}
