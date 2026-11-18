//! Process memory for the diagnostics overlay and `ui.inspect` (#132's
//! peak-memory check). macOS always reports it; elsewhere only with the
//! `diagnostics-overlay` feature, which brings in libc.

/// Process memory, where the platform reports it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub resident: Option<u64>,
    pub peak_resident: Option<u64>,
}

#[cfg(target_os = "macos")]
pub fn sample() -> Sample {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: `proc_pid_rusage` writes one `rusage_info_v2` for the
    // RUSAGE_INFO_V2 flavour into the buffer it is given.
    let status = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Sample::default();
    }
    // SAFETY: the call succeeded, so the buffer is initialised.
    let info = unsafe { info.assume_init() };
    Sample {
        resident: Some(info.ri_resident_size),
        peak_resident: max_rss().map(|bytes| bytes.max(info.ri_resident_size)),
    }
}

#[cfg(all(unix, not(target_os = "macos"), feature = "diagnostics-overlay"))]
pub fn sample() -> Sample {
    let resident = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map(|pages| {
            // SAFETY: sysconf has no preconditions.
            let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            pages * u64::try_from(page).unwrap_or(4096)
        });
    // Linux reports ru_maxrss in KiB.
    Sample {
        resident,
        peak_resident: max_rss().map(|kibibytes| kibibytes * 1024),
    }
}

#[cfg(not(any(target_os = "macos", all(unix, feature = "diagnostics-overlay"))))]
pub fn sample() -> Sample {
    Sample::default()
}

/// `ru_maxrss` as reported (bytes on macOS, KiB on Linux).
#[cfg(any(target_os = "macos", all(unix, feature = "diagnostics-overlay")))]
fn max_rss() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage fills the provided struct for RUSAGE_SELF.
    let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if status != 0 {
        return None;
    }
    // SAFETY: the call succeeded, so the struct is initialised.
    let usage = unsafe { usage.assume_init() };
    u64::try_from(usage.ru_maxrss).ok()
}

/// The sample as JSON (bytes), for `ui.inspect`.
pub fn report() -> serde_json::Value {
    let sample = sample();
    serde_json::json!({
        "resident": sample.resident,
        "peak_resident": sample.peak_resident,
    })
}
