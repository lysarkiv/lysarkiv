use std::collections::VecDeque;
use std::sync::OnceLock;

use super::{FilmLook, FilmOutput};

const MIB: u64 = 1024 * 1024;
const MAX_BYTES: u64 = 512 * MIB;
const UNKNOWN_RAM_BYTES: u64 = 128 * MIB;

#[derive(Default)]
pub(in crate::tiled) struct FilmCache {
    // Least recently used first. Each scope's newest output is outside the
    // cap, so a view can always reuse its last film output (a slider after
    // the film, a still view) whatever the budget. The rest share the cap;
    // a whole-frame base survives ordinary window eviction, but bases still
    // compete under it.
    entries: VecDeque<FilmOutput>,
    bytes: u64,
    cap: Option<u64>,
}

impl FilmCache {
    pub(super) fn invalidate(&mut self, scope: u64, keep: Option<&FilmLook>) {
        self.remove_where(|output| output.scope == scope && keep != Some(&output.look));
    }

    /// Keeps only the scope's last output, retained or not, for a view
    /// stepped away from (#526) and shown again later under the same edits.
    /// It is no longer the view's last output, so it counts under the cap
    /// and goes like any other output when the cache is full.
    pub(super) fn park(&mut self, scope: u64) {
        self.remove_where(|output| output.scope == scope && !output.last);
        for output in self
            .entries
            .iter_mut()
            .filter(|output| output.scope == scope)
        {
            output.last = false;
        }
        self.evict(self.cap());
    }

    /// Makes a parked scope's kept output (see [`Self::park`]) its last
    /// output again, outside the cap, when the view shows again: it is the
    /// output the view shows. Nothing changes if the scope has a last one.
    pub(super) fn unpark(&mut self, scope: u64) {
        if self
            .entries
            .iter()
            .any(|output| output.scope == scope && output.last)
        {
            return;
        }
        if let Some(output) = self
            .entries
            .iter_mut()
            .rev()
            .find(|output| output.scope == scope)
        {
            output.last = true;
        }
    }

    /// Keeps only the scope's last output, as a view outside Develop does.
    pub(super) fn keep_last_only(&mut self, scope: u64) {
        self.remove_where(|output| output.scope == scope && (!output.last || output.retained));
    }

    pub(super) fn entries(&self) -> &VecDeque<FilmOutput> {
        &self.entries
    }

    pub(super) fn touch(&mut self, index: usize) -> &FilmOutput {
        let output = self.entries.remove(index).expect("film cache hit");
        self.entries.push_back(output);
        self.entries.back().expect("film cache hit")
    }

    /// Overrides the cap (tests of a small machine's budget).
    pub(super) fn set_cap(&mut self, cap: u64) {
        self.cap = Some(cap);
        self.evict(cap);
    }

    fn cap(&self) -> u64 {
        self.cap.unwrap_or_else(|| {
            *BUDGET.get_or_init(|| {
                physical_ram().map_or(UNKNOWN_RAM_BYTES, |ram| (ram / 32).min(MAX_BYTES))
            })
        })
    }

    pub(super) fn fits(&self, bytes: u64) -> bool {
        bytes <= self.cap()
    }

    pub(super) fn insert(&mut self, mut output: FilmOutput) {
        self.remove_where(|old| {
            old.scope == output.scope
                && (output.last || !old.last)
                && (old.input == output.input || (!old.retained && !output.retained))
        });
        if output.base
            && let Some(old) = self
                .entries
                .iter_mut()
                .find(|old| old.scope == output.scope && old.base)
        {
            // The finer pitch wins; at the same pitch, the output from the
            // finer source plane (a settled Fit over a background base
            // warmed from the coarse Fit plane).
            let (old_pitch, new_pitch) = (old.geometry.pitch_um, output.geometry.pitch_um);
            if old_pitch < new_pitch
                || (old_pitch == new_pitch && old.source_scale >= output.source_scale)
            {
                output.base = false;
            } else {
                old.base = false;
            }
        }
        if output.last {
            for old in self
                .entries
                .iter_mut()
                .filter(|old| old.scope == output.scope)
            {
                old.last = false;
            }
        }
        self.bytes += output.bytes();
        self.entries.push_back(output);
        self.evict(self.cap());
    }

    /// Drops outputs other than each scope's last until the rest fit `cap`:
    /// drafts and partial outputs first, then windows, then bases.
    fn evict(&mut self, cap: u64) {
        let capped = |entries: &VecDeque<FilmOutput>| {
            entries
                .iter()
                .filter(|old| !old.last)
                .map(FilmOutput::bytes)
                .sum::<u64>()
        };
        while capped(&self.entries) > cap {
            let Some(index) = self
                .entries
                .iter()
                .position(|old| !old.last && !old.retained)
                .or_else(|| self.entries.iter().position(|old| !old.last && !old.base))
                .or_else(|| self.entries.iter().position(|old| !old.last))
            else {
                break;
            };
            self.bytes -= self.entries.remove(index).expect("cache eviction").bytes();
        }
    }

    fn remove_where(&mut self, mut remove: impl FnMut(&FilmOutput) -> bool) {
        self.entries.retain(|output| {
            if remove(output) {
                self.bytes -= output.bytes();
                false
            } else {
                true
            }
        });
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }
}

static BUDGET: OnceLock<u64> = OnceLock::new();

#[cfg(target_os = "macos")]
fn physical_ram() -> Option<u64> {
    let mut bytes = 0_u64;
    let mut len = std::mem::size_of_val(&bytes);
    // SAFETY: the output points to a writable buffer of `len` bytes.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            std::ptr::from_mut(&mut bytes).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && len == std::mem::size_of_val(&bytes) && bytes > 0).then_some(bytes)
}

#[cfg(target_os = "linux")]
fn physical_ram() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kib: u64 = info
        .strip_prefix("MemTotal:")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    kib.checked_mul(1024).filter(|&bytes| bytes > 0)
}

#[cfg(target_os = "windows")]
fn physical_ram() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut info = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: the structure is writable and its size field is set.
    let status = unsafe { GlobalMemoryStatusEx(&mut info) };
    (status != 0 && info.ullTotalPhys > 0).then_some(info.ullTotalPhys)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn physical_ram() -> Option<u64> {
    None
}
