//! Rate-limit backoff, adaptive pacing, and transparent OAuth session refresh wrappers.
use std::future::Future;
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use super::{BookmarkApi, SyncConfig, SyncProgress, SyncTotals};
use crate::pixiv::{AccessToken, ApiError, AuthSession, sleep_abortable};

const ADAPTIVE_RATE_LIMIT_DELAY: Duration = Duration::from_secs(1);

fn retry_reason(error: &ApiError) -> String {
    match error {
        ApiError::RateLimited { .. } => "Rate limited by Pixiv".to_owned(),
        ApiError::HttpStatus {
            code,
            detail: Some(detail),
        } => format!("HTTP {code}: {detail}"),
        ApiError::HttpStatus { code, detail: None } => format!("HTTP {code}"),
        other => other.to_string(),
    }
}

async fn refresh_session_and_notify<A: BookmarkApi>(
    api: &A,
    session: &mut AuthSession,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    phase: &str,
    trigger: &str,
) -> Result<(), ApiError> {
    eprintln!("[pixiview][sync] refreshing session ({trigger})");
    let _ = progress_tx.unbounded_send(SyncProgress::Phase(phase.to_owned()));
    let saved_cookie = session.php_session_id.clone();
    let mut new_session = api.refresh_auth(&session.refresh_token).await?;
    if new_session.php_session_id.is_none() {
        new_session.php_session_id = saved_cookie;
    }
    *session = new_session.clone();
    let _ = progress_tx.unbounded_send(SyncProgress::SessionRefreshed(new_session));
    Ok(())
}

async fn schedule_retry_wait(
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    error: &ApiError,
    attempt: usize,
    max_attempts: usize,
    wait: Duration,
) {
    let retry_at = Instant::now()
        .checked_add(wait)
        .unwrap_or_else(Instant::now);
    eprintln!(
        "[pixiview][sync] retry {attempt}/{max_attempts} in {}s — error={error:?} ({error})",
        wait.as_secs()
    );
    let _ = progress_tx.unbounded_send(SyncProgress::Retrying {
        reason: retry_reason(error),
        attempt,
        max_attempts,
        retry_at,
    });
    sleep_abortable(wait).await;
}

fn slow_down_after_rate_limit(totals: &mut SyncTotals) {
    if !totals.page_delay.is_zero() {
        totals.page_delay = totals.page_delay.max(ADAPTIVE_RATE_LIMIT_DELAY);
    }
}

pub async fn run_with_auth_and_rate_limit<A, T, F, Fut>(
    api: &A,
    session: &mut AuthSession,
    config: SyncConfig,
    totals: &mut SyncTotals,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    mut request: F,
) -> Result<T, ApiError>
where
    A: BookmarkApi,
    F: FnMut(AccessToken, i64) -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut refreshed_for_call = false;
    let mut rate_limit_attempt: usize = 0;

    loop {
        if session.needs_refresh() && !refreshed_for_call {
            refresh_session_and_notify(
                api,
                session,
                progress_tx,
                "Refreshing Pixiv session…",
                "access token expiring soon",
            )
            .await?;
            refreshed_for_call = true;
        }

        match request(session.access_token.clone(), session.user.id).await {
            Ok(value) => return Ok(value),
            Err(ApiError::Unauthorized) if !refreshed_for_call => {
                refresh_session_and_notify(
                    api,
                    session,
                    progress_tx,
                    "Session expired, refreshing…",
                    "received Unauthorized",
                )
                .await?;
                refreshed_for_call = true;
            }
            Err(error) if error.is_bad_request() && !refreshed_for_call => {
                let trigger = format!("received {error:?} ({error})");
                refresh_session_and_notify(
                    api,
                    session,
                    progress_tx,
                    "HTTP 400, refreshing session…",
                    &trigger,
                )
                .await?;
                refreshed_for_call = true;
            }
            Err(error @ ApiError::RateLimited { retry_after })
                if rate_limit_attempt < config.max_rate_limit_retries =>
            {
                slow_down_after_rate_limit(totals);
                rate_limit_attempt = rate_limit_attempt.saturating_add(1);
                let multiplier = u32::try_from(rate_limit_attempt).unwrap_or(1);
                let wait = retry_after
                    .unwrap_or_else(|| config.base_rate_limit_backoff.saturating_mul(multiplier))
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    rate_limit_attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error)
                if error.is_bad_request() && rate_limit_attempt < config.max_rate_limit_retries =>
            {
                rate_limit_attempt = rate_limit_attempt.saturating_add(1);
                let multiplier = u32::try_from(rate_limit_attempt).unwrap_or(1);
                let wait = config
                    .base_rate_limit_backoff
                    .saturating_mul(multiplier)
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    rate_limit_attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error) => {
                eprintln!(
                    "[pixiview][sync] request failed after {rate_limit_attempt} retries (refreshed={refreshed_for_call}): {error:?} ({error})"
                );
                return Err(error);
            }
        }
    }
}

pub async fn run_web_with_rate_limit<T, F, Fut>(
    config: SyncConfig,
    totals: &mut SyncTotals,
    progress_tx: &mpsc::UnboundedSender<SyncProgress>,
    mut request: F,
) -> Result<T, ApiError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut attempt: usize = 0;
    loop {
        match request().await {
            Ok(value) => return Ok(value),
            Err(error @ ApiError::RateLimited { retry_after })
                if attempt < config.max_rate_limit_retries =>
            {
                slow_down_after_rate_limit(totals);
                attempt = attempt.saturating_add(1);
                let multiplier = u32::try_from(attempt).unwrap_or(1);
                let wait = retry_after
                    .unwrap_or_else(|| config.base_rate_limit_backoff.saturating_mul(multiplier))
                    .min(Duration::from_secs(60));
                schedule_retry_wait(
                    progress_tx,
                    &error,
                    attempt,
                    config.max_rate_limit_retries,
                    wait,
                )
                .await;
            }
            Err(error) => {
                eprintln!(
                    "[pixiview][sync] web-ajax request failed after {attempt} retries: {error:?} ({error})"
                );
                return Err(error);
            }
        }
    }
}
