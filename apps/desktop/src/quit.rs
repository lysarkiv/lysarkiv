//! Quitting promptly (#234).
//!
//! Every background task is first told to stop and hands over its threads
//! ([`Threads`]); the app then waits one short, shared grace for them and
//! leaves the rest running as the process exits. That is safe because what
//! a thread may be doing at that point is one of:
//!
//! - reading or decoding (RAW decode, develop, cached thumbnails): nothing
//!   to lose;
//! - writing a cache file or an export: every such write goes through
//!   [`render_core::writes::WRITES`] and a temporary file renamed into
//!   place, and the gate is closed (waiting for writes already under way)
//!   before the process exits, so a file is either whole or absent;
//! - a catalog transaction: SQLite rolls back an unfinished one when the
//!   database is next opened.

use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// When the event loop stopped, for [`released`].
static STARTED: OnceLock<Instant> = OnceLock::new();

/// Threads told to stop, not yet waited for.
pub type Threads = Vec<JoinHandle<()>>;

/// How long quitting waits for stopped threads before leaving them.
pub const GRACE: Duration = Duration::from_millis(120);

/// How long quitting waits for files being written to be placed.
pub const WRITE_GRACE: Duration = Duration::from_secs(2);

/// Waits for every thread (the shutdown used by tests and `--commands`).
pub fn join(threads: Threads) {
    for thread in threads {
        let _ = thread.join();
    }
}

/// Waits until `deadline` for `threads` to finish, then leaves the rest
/// running. Returns the names of those left.
pub fn wait_until(threads: Threads, deadline: Instant) -> Vec<String> {
    let mut running = threads;
    loop {
        let (finished, still): (Threads, Threads) =
            running.into_iter().partition(JoinHandle::is_finished);
        for thread in finished {
            let _ = thread.join();
        }
        running = still;
        let now = Instant::now();
        if running.is_empty() || now >= deadline {
            break;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(2)));
    }
    running
        .into_iter()
        .map(|thread| thread.thread().name().unwrap_or("unnamed").to_owned())
        .collect()
}

/// Times the steps of quitting for the log.
pub struct Timer {
    started: Instant,
    last: Instant,
    steps: Vec<String>,
}

impl Timer {
    pub fn start() -> Self {
        let now = *STARTED.get_or_init(Instant::now);
        Self {
            started: now,
            last: now,
            steps: Vec::new(),
        }
    }

    /// Records the time since the previous step under `name`.
    pub fn step(&mut self, name: &str) {
        let now = Instant::now();
        self.steps
            .push(format!("{name} {}", millis(now - self.last)));
        self.last = now;
    }

    /// The log line, for example `quit: shut down in 41 ms (stop 3 ms, …)`.
    pub fn summary(&self) -> String {
        format!(
            "quit: shut down in {} ms ({})",
            millis(self.started.elapsed()),
            self.steps.join(", ")
        )
    }
}

/// Logs how long quitting took up to the end of `main`, the window and
/// every controller dropped (nothing when the app did not quit a window).
pub fn released() {
    if let Some(started) = STARTED.get() {
        eprintln!("quit: released in {} ms", millis(started.elapsed()));
    }
}

fn millis(duration: Duration) -> u128 {
    duration.as_millis()
}

/// How long [`exit_event_loop`] waits for an open menu to close.
#[cfg(target_os = "macos")]
const MENU_WAIT: Duration = Duration::from_secs(2);

/// Ends the event loop, after closing any native menu still on screen
/// (#516). On macOS 27, stopping the app while a menu is open makes
/// AppKit free the menu's glass window twice as it tears the menu down,
/// and the app crashes. An archive switch or a scripted quit can end the
/// loop while a menu is open, so close it and wait until AppKit has freed
/// its windows.
pub fn exit_event_loop() -> Result<(), slint::EventLoopError> {
    #[cfg(target_os = "macos")]
    {
        let open = menu::open_windows();
        if !open.is_empty() {
            eprintln!("quit: closing the open menu first");
            menu::close();
            quit_when_freed(open, Instant::now());
            return Ok(());
        }
    }
    slint::quit_event_loop()
}

#[cfg(target_os = "macos")]
fn quit_when_freed(windows: Vec<objc2::rc::Weak<objc2_app_kit::NSWindow>>, started: Instant) {
    slint::Timer::single_shot(Duration::from_millis(20), move || {
        let freed = windows.iter().all(|window| window.load().is_none());
        if !freed && started.elapsed() < MENU_WAIT {
            quit_when_freed(windows, started);
            return;
        }
        eprintln!(
            "quit: menu {} after {} ms",
            if freed { "freed" } else { "still kept" },
            millis(started.elapsed())
        );
        if let Err(error) = slint::quit_event_loop() {
            eprintln!("quit: {error}");
        }
    });
}

#[cfg(target_os = "macos")]
mod menu {
    use objc2::MainThreadMarker;
    use objc2::rc::Weak;
    use objc2_app_kit::{NSApplication, NSPopUpMenuWindowLevel, NSWindow};

    /// The windows of the menus on screen (from the menu bar or a context
    /// menu): AppKit shows menus in windows at the pop-up menu level.
    pub(super) fn open_windows() -> Vec<Weak<NSWindow>> {
        let Some(main_thread) = MainThreadMarker::new() else {
            return Vec::new();
        };
        NSApplication::sharedApplication(main_thread)
            .windows()
            .iter()
            .filter(|window| window.isVisible() && window.level() >= NSPopUpMenuWindowLevel)
            .map(|window| Weak::from_retained(&window))
            .collect()
    }

    pub(super) fn close() {
        if let Some(main_thread) = MainThreadMarker::new()
            && let Some(menu) = NSApplication::sharedApplication(main_thread).mainMenu()
        {
            menu.cancelTrackingWithoutAnimation();
        }
    }
}

/// A slow decode for tests: reading a file that is stuck.
#[cfg(all(test, unix))]
pub mod stuck {
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// A file whose reading never starts: a FIFO nobody writes to. Opening
    /// it blocks in the kernel, as a decode on a stalled volume does, where
    /// no cancel flag reaches it. Dropping it lets the reader go (it reads
    /// an empty file) and removes it.
    pub struct StuckFile {
        pub path: PathBuf,
    }

    impl StuckFile {
        pub fn at(path: PathBuf) -> Self {
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
            let _ = std::fs::remove_file(&path);
            let made = std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .expect("mkfifo");
            assert!(made.success(), "mkfifo {}", path.display());
            Self { path }
        }
    }

    impl Drop for StuckFile {
        fn drop(&mut self) {
            // Fails (no reader) unless a reader is waiting, which it frees.
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&self.path);
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// Waits up to 10 s for `ready`, then a little more so the worker is
    /// inside the read.
    pub fn settle(ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "the work never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    /// How long dropping `owner` takes, measured on another thread so a
    /// drop that waits for the stuck read fails the test instead of hanging
    /// it. `None` after 10 s.
    pub fn time_drop<T: Send + 'static>(owner: T) -> Option<Duration> {
        let (done, took) = mpsc::channel();
        std::thread::spawn(move || {
            let started = Instant::now();
            drop(owner);
            let _ = done.send(started.elapsed());
        });
        took.recv_timeout(Duration::from_secs(10)).ok()
    }

    /// The bound a drop must return within: it only signals the threads.
    /// Generous, for a heavily loaded machine.
    pub const DROP_BOUND: Duration = Duration::from_secs(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn waits_for_finished_threads_and_names_the_rest() {
        let (release, blocked) = mpsc::channel::<()>();
        let stuck = std::thread::Builder::new()
            .name("pwl-quit-test-stuck".into())
            .spawn(move || {
                let _ = blocked.recv();
            })
            .unwrap();
        let quick = std::thread::Builder::new()
            .name("pwl-quit-test-quick".into())
            .spawn(|| {})
            .unwrap();
        let started = Instant::now();
        let left = wait_until(vec![stuck, quick], started + Duration::from_millis(150));
        let waited = started.elapsed();
        assert_eq!(left, ["pwl-quit-test-stuck"]);
        assert!(waited >= Duration::from_millis(150), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        drop(release);
    }

    #[test]
    fn returns_as_soon_as_every_thread_has_finished() {
        let quick = std::thread::spawn(|| {});
        let started = Instant::now();
        let left = wait_until(vec![quick], started + Duration::from_secs(10));
        assert!(left.is_empty());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_summary_names_each_step() {
        let mut timer = Timer::start();
        timer.step("stop");
        timer.step("wait");
        let summary = timer.summary();
        assert!(summary.starts_with("quit: shut down in "), "{summary}");
        assert!(
            summary.contains("(stop ") && summary.contains(", wait "),
            "{summary}"
        );
    }
}
