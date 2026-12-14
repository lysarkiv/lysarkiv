//! Shared, throttled reporting for Lightroom reads and atomic imports.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::ReadError;

pub(crate) fn read_cancelled(error: ReadError) -> catalog_sqlite::CatalogError {
    catalog_sqlite::CatalogError::Io(std::io::Error::new(std::io::ErrorKind::Interrupted, error))
}

#[derive(Clone, Debug)]
pub struct ReadProgress {
    pub step: &'static str,
    pub detail: String,
    pub done: u64,
    pub total: Option<u64>,
    pub elapsed: Duration,
}

struct State {
    progress: ReadProgress,
    step_started: Instant,
    last_report: Instant,
}

/// One worker's read. Cancellation is checked on every row/file; callbacks
/// run at most ten times a second, plus step boundaries and completion.
pub struct ReadObserver<'a> {
    cancel: &'a AtomicBool,
    report: &'a dyn Fn(ReadProgress),
    started: Instant,
    state: RefCell<Option<State>>,
}

impl<'a> ReadObserver<'a> {
    pub fn new(cancel: &'a AtomicBool, report: &'a dyn Fn(ReadProgress)) -> Self {
        Self {
            cancel,
            report,
            started: Instant::now(),
            state: RefCell::new(None),
        }
    }

    pub fn check(&self) -> Result<(), ReadError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(ReadError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn check_catalog(&self) -> Result<(), catalog_sqlite::CatalogError> {
        self.check().map_err(|error| {
            catalog_sqlite::CatalogError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                error,
            ))
        })
    }

    pub fn start(&self, step: &'static str, total: Option<u64>) -> Result<(), ReadError> {
        self.check()?;
        self.finish();
        let now = Instant::now();
        let progress = ReadProgress {
            step,
            detail: String::new(),
            done: 0,
            total,
            elapsed: self.started.elapsed(),
        };
        (self.report)(progress.clone());
        *self.state.borrow_mut() = Some(State {
            progress,
            step_started: now,
            last_report: now,
        });
        self.check()
    }

    pub fn advance(&self, detail: Option<&str>) -> Result<(), ReadError> {
        self.check()?;
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.progress.done += 1;
            if let Some(detail) = detail {
                state.progress.detail.clear();
                state.progress.detail.push_str(detail);
            }
            if state.last_report.elapsed() >= Duration::from_millis(100) {
                state.progress.elapsed = self.started.elapsed();
                (self.report)(state.progress.clone());
                state.last_report = Instant::now();
            }
        }
        self.check()
    }

    pub fn finish(&self) {
        if let Some(mut state) = self.state.borrow_mut().take() {
            state.progress.elapsed = self.started.elapsed();
            eprintln!(
                "lightroom: {}: {} in {:.3}s{}",
                state.progress.step,
                state.progress.done,
                state.step_started.elapsed().as_secs_f64(),
                if self.cancel.load(Ordering::Relaxed) {
                    " (cancelled)"
                } else {
                    ""
                },
            );
            (self.report)(state.progress);
        }
    }
}

impl Drop for ReadObserver<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}
