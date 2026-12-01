//! Files written by background threads, and quitting (#234).
//!
//! The app quits without waiting for a decode or render that cannot be
//! interrupted: the threads doing them are left running while the process
//! exits. A thread killed by the exit in the middle of a write would leave a
//! half file, so every write of the thumbnail store and of exports passes
//! through [`WRITES`]: a write that has started is finished before the
//! process exits ([`WriteGate::close`] waits for it), and one that has not
//! started once the gate is closed is skipped. The writes are atomic (a
//! temporary file renamed into place), so a skipped write leaves nothing.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The process's gate, closed by the app as it quits.
pub static WRITES: WriteGate = WriteGate::new();

/// Lets writes start until it is closed.
#[derive(Debug, Default)]
pub struct WriteGate {
    state: Mutex<GateState>,
    idle: Condvar,
}

#[derive(Debug, Default)]
struct GateState {
    closed: bool,
    writing: usize,
}

/// A write in progress: the gate's [`WriteGate::close`] waits until it is
/// dropped.
#[must_use = "the write is only protected while this is held"]
#[derive(Debug)]
pub struct Writing<'a> {
    gate: &'a WriteGate,
}

impl WriteGate {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                closed: false,
                writing: 0,
            }),
            idle: Condvar::new(),
        }
    }

    /// Starts a write; `None` once the gate is closed: skip the write.
    pub fn enter(&self) -> Option<Writing<'_>> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.writing += 1;
        Some(Writing { gate: self })
    }

    /// Closes the gate and waits up to `timeout` for the writes in progress
    /// to finish. Returns how many are still writing (0 when the process can
    /// exit with no half file).
    pub fn close(&self, timeout: Duration) -> usize {
        let deadline = Instant::now() + timeout;
        let mut state = self.state();
        state.closed = true;
        while state.writing > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self
                .idle
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        state.writing
    }

    pub fn is_closed(&self) -> bool {
        self.state().closed
    }

    fn state(&self) -> MutexGuard<'_, GateState> {
        // A panicking writer cannot leave the counts inconsistent.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        state.writing -= 1;
        if state.writing == 0 {
            self.gate.idle.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn closing_waits_for_writes_in_progress_and_skips_later_ones() {
        let gate = Arc::new(WriteGate::new());
        let started = Arc::new(AtomicBool::new(false));
        let writer = {
            let (gate, started) = (Arc::clone(&gate), Arc::clone(&started));
            std::thread::spawn(move || {
                let writing = gate.enter().expect("open");
                started.store(true, Ordering::Release);
                std::thread::sleep(Duration::from_millis(100));
                drop(writing);
            })
        };
        while !started.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        let closing = Instant::now();
        assert_eq!(gate.close(Duration::from_secs(30)), 0);
        assert!(
            closing.elapsed() >= Duration::from_millis(50),
            "waited for the write"
        );
        assert!(gate.enter().is_none(), "closed");
        writer.join().unwrap();
    }

    #[test]
    fn closing_gives_up_after_its_timeout() {
        let gate = WriteGate::new();
        let writing = gate.enter().expect("open");
        assert_eq!(gate.close(Duration::from_millis(10)), 1);
        drop(writing);
        assert_eq!(gate.close(Duration::ZERO), 0);
    }
}
