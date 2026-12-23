//! A scan or import on a thread of its own (#368, and Import Presets…),
//! so the window stays responsive with thousands of files: the work
//! reports how far it is through a callback, at most every
//! [`PROGRESS_EVERY`], and stops before its next file once the [`Job`] is
//! stopped or dropped.
//!
//! The owner keeps the [`Job`] in its review and takes the worker's
//! messages on the UI thread with [`Job::take`] from its own `pump`,
//! which the worker asks for through the `wake` it was started with.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// How often a running job reports how far it is.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// What a worker sends back: how far it is, then what it did.
pub enum Message<T> {
    Progress(String),
    Done(T),
}

/// A job running on its thread. Dropping it (closing or replacing its
/// review) stops the thread before its next file.
pub struct Job<T> {
    messages: Receiver<Message<T>>,
    stop: Arc<AtomicBool>,
    /// Whether it writes (an import): stopping it then waits for it to
    /// say what it wrote.
    pub writes: bool,
    /// The last progress line.
    pub progress: String,
}

impl<T> std::fmt::Debug for Job<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Job")
            .field("writes", &self.writes)
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}

impl<T> Job<T> {
    /// Asks the worker to stop before its next file.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// The worker's next message; with `block`, waits for it (tests, which
    /// have no event loop to wake). `Disconnected` once the worker has
    /// ended without a message left, a panic too.
    pub fn take(&self, block: bool) -> Result<Message<T>, TryRecvError> {
        if block {
            self.messages.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            self.messages.try_recv()
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop();
    }
}

// Hooks for the UI checks, built only with the `check-hooks` feature,
// which only the checks turn on: the app never has them. They belong to
// the thread that starts the worker (a check's own), so checks running in
// parallel never act on each other's workers.

#[cfg(feature = "check-hooks")]
pub use hooks::{Hooks, hooks};

#[cfg(feature = "check-hooks")]
mod hooks {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    #[derive(Debug, Default)]
    pub struct Hooks {
        /// Makes the next worker panic before it starts its work.
        pub panic_next: AtomicBool,
        /// While set, a worker waits before each file from `hold_from` on
        /// (after it has reported how far it is, before it looks at the
        /// stop flag), so a check can act while it is mid-way.
        pub hold: AtomicBool,
        pub hold_from: AtomicUsize,
        /// How many workers have ended and asked for a wake-up.
        pub ended: AtomicUsize,
    }

    thread_local! {
        static HOOKS: Arc<Hooks> = Arc::new(Hooks::default());
    }

    /// The hooks of the workers this thread starts.
    pub fn hooks() -> Arc<Hooks> {
        HOOKS.with(Arc::clone)
    }
}

/// The worker's end of the channel. Dropped when the worker ends, however
/// it ends (a panic too), it lets go of the channel and then wakes the UI
/// thread, so the review always learns the worker is gone.
struct WorkerEnd<T, W: Fn()> {
    sender: Option<Sender<Message<T>>>,
    wake: W,
    #[cfg(feature = "check-hooks")]
    hooks: Arc<Hooks>,
}

impl<T, W: Fn()> WorkerEnd<T, W> {
    fn send(&self, message: Message<T>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }
}

impl<T, W: Fn()> Drop for WorkerEnd<T, W> {
    fn drop(&mut self) {
        self.sender.take();
        #[cfg(feature = "check-hooks")]
        self.hooks.ended.fetch_add(1, Ordering::AcqRel);
        (self.wake)();
    }
}

/// `count` with thousands separated: "3,065".
pub fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Starts `work` on a thread named `name` with a progress callback that
/// reports "`label` 1,200 of 3,074…" at most every [`PROGRESS_EVERY`] and
/// says whether to go on. `wake` asks the UI thread to take the messages.
pub fn start<T: Send + 'static>(
    name: &str,
    writes: bool,
    label: &'static str,
    wake: impl Fn() + Send + 'static,
    work: impl FnOnce(&mut dyn FnMut(usize, usize) -> bool) -> T + Send + 'static,
) -> Result<Job<T>, String> {
    let (sender, messages) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    #[cfg(feature = "check-hooks")]
    let hooks = hooks();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let end = WorkerEnd {
                sender: Some(sender),
                wake,
                #[cfg(feature = "check-hooks")]
                hooks: Arc::clone(&hooks),
            };
            #[cfg(feature = "check-hooks")]
            if hooks.panic_next.swap(false, Ordering::AcqRel) {
                panic!("worker: a panic asked for by a check");
            }
            let mut last: Option<Instant> = None;
            let mut progress = |done: usize, total: usize| {
                #[cfg(feature = "check-hooks")]
                let held = || {
                    hooks.hold.load(Ordering::Acquire)
                        && done >= hooks.hold_from.load(Ordering::Acquire)
                };
                #[cfg(not(feature = "check-hooks"))]
                let held = || false;
                if held() || last.is_none_or(|last| last.elapsed() >= PROGRESS_EVERY) {
                    last = Some(Instant::now());
                    end.send(Message::Progress(format!(
                        "{label} {} of {}…",
                        thousands(done),
                        thousands(total)
                    )));
                    (end.wake)();
                }
                while held() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                !stopped.load(Ordering::Acquire)
            };
            let done = work(&mut progress);
            end.send(Message::Done(done));
        })
        .map_err(|error| format!("cannot start the {label}: {error}"))?;
    Ok(Job {
        messages,
        stop,
        writes,
        progress: format!("{label}…"),
    })
}

#[cfg(test)]
mod tests {
    use super::thousands;

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_200), "1,200");
        assert_eq!(thousands(3_074), "3,074");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
