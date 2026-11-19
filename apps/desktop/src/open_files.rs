//! The process's open-file limit and descriptor count (#180).
//!
//! macOS starts processes from Terminal, SSH and Finder with a soft limit
//! of 256 descriptors (`launchctl limit maxfiles`), which a large Library
//! (catalog connections, the thumbnail cache, RAW files being decoded and
//! exported) or the parallel UI checks can run into: SQLite then reports
//! "unable to open database file" and file I/O "Too many open files".
//! [`raise_limit`] lifts the soft limit towards the hard limit, capped at
//! [`TARGET`], as most Mac apps do at launch; it never lowers it.

/// The soft limit asked for: macOS's `OPEN_MAX`, the most `setrlimit`
/// accepts there.
pub const TARGET: u64 = 10_240;

/// The descriptors the process may hold while browsing and developing a
/// large folder: half macOS's default limit, so even one descriptor leaked
/// per photo of a 120-photo session exceeds it. The UI checks and the
/// control demo hold the app to this.
pub const BUDGET: usize = 128;

/// The soft limit before and after [`raise_limit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raised {
    pub before: u64,
    pub after: u64,
}

/// Raises the soft `RLIMIT_NOFILE` towards the hard limit, at most to
/// [`TARGET`]; `None` where the platform does not say or refuses.
#[cfg(unix)]
pub fn raise_limit() -> Option<Raised> {
    let Limits { soft: before, hard } = limits()?;
    let wanted = soft_limit(before, hard);
    if wanted != before {
        let limit = libc::rlimit {
            rlim_cur: wanted,
            rlim_max: hard,
        };
        // SAFETY: setrlimit reads the struct; raising the soft limit up to
        // the hard limit needs no privilege.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
            return None;
        }
    }
    Some(Raised {
        before,
        after: wanted,
    })
}

#[cfg(not(unix))]
pub fn raise_limit() -> Option<Raised> {
    None
}

/// The soft limit to ask for, given the current soft and hard limits.
fn soft_limit(soft: u64, hard: u64) -> u64 {
    soft.max(TARGET.min(hard))
}

/// The soft and hard open-file limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub soft: u64,
    pub hard: u64,
}

/// The current limits, where the platform says.
#[cfg(unix)]
pub fn limits() -> Option<Limits> {
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::zeroed();
    // SAFETY: getrlimit fills the provided struct for RLIMIT_NOFILE.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the call succeeded, so the struct is initialised. rlim_t is
    // a u64 on macOS and 64-bit Linux.
    let limit = unsafe { limit.assume_init() };
    Some(Limits {
        soft: limit.rlim_cur,
        hard: limit.rlim_max,
    })
}

#[cfg(not(unix))]
pub fn limits() -> Option<Limits> {
    None
}

/// How many descriptors the process holds open, where the platform lists
/// them (`/dev/fd`, less the one reading it).
pub fn count() -> Option<usize> {
    let entries = std::fs::read_dir("/dev/fd").ok()?;
    Some(entries.count().saturating_sub(1))
}

/// The count, the soft and hard limits and the budget as JSON, for
/// `ui.inspect`.
pub fn report() -> serde_json::Value {
    let limits = limits();
    serde_json::json!({
        "count": count(),
        "limit": limits.map(|limits| limits.soft),
        "hard_limit": limits.map(|limits| limits.hard),
        "budget": BUDGET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_soft_limit_rises_to_the_target_within_the_hard_limit_and_never_falls() {
        assert_eq!(soft_limit(256, u64::MAX), TARGET);
        assert_eq!(soft_limit(256, 4096), 4096);
        assert_eq!(soft_limit(256, 100), 256, "never lowered");
        assert_eq!(soft_limit(1_048_575, u64::MAX), 1_048_575);
    }

    #[cfg(unix)]
    #[test]
    fn raising_never_lowers_the_limit_and_descriptors_are_counted() {
        let raised = raise_limit().expect("the limit");
        assert!(raised.after >= raised.before);
        assert!(limits().is_some_and(|limits| limits.soft >= raised.after));
        // Other checks open files in parallel: only that a count comes.
        assert!(count().is_some_and(|count| count > 0));
    }
}
