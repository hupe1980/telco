//! Bounded CPU work (typesetting): at most cores − 1 jobs at once, so a burst of PDF
//! requests queues instead of starving the passes and the database pool.

use std::fmt::Display;
use std::sync::LazyLock;
use std::time::Duration;

use axum::http::StatusCode;
use tokio::sync::Semaphore;

use crate::problem::Problem;

/// How long a caller waits for a slot.
pub const QUEUE: Duration = Duration::from_secs(5);
/// How long a caller waits for the work itself.
pub const BUDGET: Duration = Duration::from_secs(10);

static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    Semaphore::new(cores.saturating_sub(1).max(1))
});

/// Runs `work` on a blocking thread holding a slot; waits at most [`QUEUE`] for the slot
/// and [`BUDGET`] for the work. `render.busy` (503) or `render.failed` (500) otherwise.
pub async fn bounded<T: Send + 'static, E: Display + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, Problem> {
    let busy = || {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "render.busy",
            "the renderer is busy; try again shortly",
        )
    };
    let permit = tokio::time::timeout(QUEUE, SLOTS.acquire())
        .await
        .map_err(|_| busy())?
        .map_err(|_| busy())?;
    let handle = tokio::task::spawn_blocking(move || {
        let r = work();
        drop(permit);
        r
    });
    match tokio::time::timeout(BUDGET, handle).await {
        Ok(Ok(r)) => r.map_err(|e| {
            Problem::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "render.failed",
                e.to_string(),
            )
        }),
        Ok(Err(_)) => Err(Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "render.failed",
            "the renderer stopped unexpectedly",
        )),
        Err(_) => Err(busy()),
    }
}
