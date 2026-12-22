//! Shared Tokio runtime bridge with abort-on-drop cancellation from GPUI tasks.
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use std::time::Duration;

use super::types::{ApiError, TransportErrorKind};

pub struct AbortOnDrop<T>(pub tokio::task::JoinHandle<T>);

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn shared_tokio_runtime() -> Result<&'static tokio::runtime::Runtime, ApiError> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, ()>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("pixiview-api")
                .enable_all()
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|()| ApiError::Network(TransportErrorKind::Other))
}

/// Spawns a future onto the shared Tokio runtime and aborts it automatically on drop.
///
/// # Errors
/// Returns an error string if the runtime cannot be initialized or the task was aborted.
pub async fn run_on_tokio<T, F>(future: F) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let runtime = shared_tokio_runtime().map_err(|error| error.to_string())?;
    AbortOnDrop(runtime.handle().spawn(future))
        .await
        .map_err(|error| error.to_string())
}

/// Runs a one-shot startup future on the shared Tokio runtime.
///
/// # Errors
/// Returns an error message if runtime startup or the future fails.
pub fn run_blocking_init<T, E, F>(future: F) -> Result<T, String>
where
    F: Future<Output = Result<T, E>>,
    E: std::fmt::Display,
{
    let runtime = shared_tokio_runtime().map_err(|error| error.to_string())?;
    runtime.block_on(future).map_err(|error| error.to_string())
}

/// Sleeps on the shared Tokio runtime, aborting immediately if dropped.
pub async fn sleep_abortable(duration: Duration) {
    if !duration.is_zero()
        && let Ok(runtime) = shared_tokio_runtime()
    {
        let _ = AbortOnDrop(runtime.handle().spawn(tokio::time::sleep(duration))).await;
    }
}
