//! Logs the UI thread's slow turns: when applying a background result (a
//! scan's photos, a decoded frame, an export's progress) holds it for
//! [`SLOW_TURN`] or more, the log says which, and for how long. A pause
//! in the UI can then be traced to its cause from the log.

use std::time::{Duration, Instant};

/// A turn this long is logged: about six frames at 60 Hz.
const SLOW_TURN: Duration = Duration::from_millis(100);

/// Runs `work` on the UI thread, logging it as `what` if it was slow.
pub(crate) fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    let took = started.elapsed();
    if took >= SLOW_TURN {
        eprintln!("ui: {what} held the UI thread for {} ms", took.as_millis());
    }
    result
}
