//! The diagnostics overlay of the Develop view: level, quality, stage reruns,
//! tiles pending, cache bytes, prefetch and process memory. Built only with
//! the `diagnostics-overlay` feature.

use std::time::{Duration, Instant};

use develop_pyramid::{LevelStorage, LruStats, Quality};
use preview_service::develop::{DevelopPool, DevelopStats, DevelopView, OpenedImage, PoolStats};

use crate::AppWindow;

/// The overlay refreshes at most this often.
const REFRESH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct DiagnosticsController {
    last_refresh: Option<Instant>,
}

impl DiagnosticsController {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn refresh(&mut self, app: &AppWindow, pool: &DevelopPool) {
        let Some(view) = pool.current() else {
            return;
        };
        let now = Instant::now();
        if !app.get_diagnostics_visible()
            || self
                .last_refresh
                .is_some_and(|last| now.duration_since(last) < REFRESH_INTERVAL)
        {
            return;
        }
        self.last_refresh = Some(now);
        let stats = view.stats();
        app.set_diagnostics_view(format_view(&stats, view).into());
        app.set_diagnostics_source(format_source(view.opened()).into());
        app.set_diagnostics_stages(format_stages(&stats).into());
        app.set_diagnostics_timings(format_timings(&stats).into());
        let memory = format_memory(&stats, memory::sample());
        app.set_diagnostics_memory(format!("{memory}\n{}", format_pool(&pool.stats())).into());
    }
}

/// The prefetched neighbours and every view's retained memory.
fn format_pool(stats: &PoolStats) -> String {
    format!(
        "prefetch: {} parked, {} decoding ({} abandoned)\nmosaics {} | GPU (all views) {}\nopens {} visible, {} prefetch | {} hits, {} wasted",
        stats.parked,
        stats.decoding,
        stats.retiring,
        format_bytes(stats.mosaic_bytes),
        format_bytes(stats.gpu_bytes),
        stats.visible_opens,
        stats.prefetch_opens,
        stats.prefetch_hits,
        stats.prefetch_wasted,
    )
}

fn format_view(stats: &DevelopStats, view: &DevelopView) -> String {
    let Some(report) = stats.report else {
        return "No frame composed yet".to_string();
    };
    let quality = match report.quality {
        Quality::Draft => "draft",
        Quality::Settled => "settled",
    };
    let viewport = view
        .view()
        .map(|state| state.viewport())
        .map_or_else(|| "--".to_string(), |(w, h)| format!("{w:.0}x{h:.0}"));
    format!(
        "level {} | {quality} | zoom {:.1}%\nviewport {viewport} px | view generation {}\ndraws {} | compose (CPU) {}",
        report.target.label(),
        report.zoom * 100.0,
        stats.view_generation,
        report.draws,
        format_duration(report.elapsed),
    )
}

fn format_source(opened: Option<&OpenedImage>) -> String {
    let Some(opened) = opened else {
        return "Decoding".to_string();
    };
    let developed = opened.pyramid.developed_size();
    let mut text = format!(
        "{} {} | {}x{} | EXIF orientation {}\nmosaic {}",
        opened.metadata.make,
        opened.metadata.model,
        developed.0,
        developed.1,
        opened.orientation.exif_value(),
        format_bytes(opened.mosaic_bytes as u64),
    );
    for level in opened.pyramid.levels() {
        let storage = match level.storage {
            LevelStorage::Plane => "plane".to_string(),
            LevelStorage::Tiled => format!("{} tiles", level.grid.len()),
        };
        text.push_str(&format!(
            "\n{} {}x{} {storage}",
            level.key.label(),
            level.width,
            level.height
        ));
    }
    text
}

fn format_stages(stats: &DevelopStats) -> String {
    let (visible, resident) = stats.report.map_or((0, 0), |report| {
        (report.visible_tiles, report.visible_resident)
    });
    format!(
        "reruns: source {} | linear {} | spatial {} | final {}\nvisible {resident}/{visible} resident | pending {} (queued {}, in flight {})\nCPU cache hits {} | uploads {} | stale on completion {}\nrejected presentations {}",
        stats.runs.source,
        stats.runs.linear,
        stats.runs.spatial,
        stats.runs.final_pass,
        stats.pending,
        stats.service.queued,
        stats.service.in_flight,
        stats.service.cpu_cache_hits,
        stats.service.uploads,
        stats.service.unwanted_on_completion,
        stats.rejected_presentations,
    )
}

fn format_timings(stats: &DevelopStats) -> String {
    let optional =
        |value: Option<Duration>| value.map_or_else(|| "--".to_string(), format_duration);
    format!(
        "decode {}\ndraft plane {}\nfit plane {}\nfirst frame {}\nlast tile develop {}",
        optional(stats.service.decode),
        optional(stats.service.draft_ready),
        optional(stats.service.fit_ready),
        optional(stats.first_frame_after),
        optional(stats.service.last_tile_produce),
    )
}

fn format_memory(stats: &DevelopStats, process: memory::Sample) -> String {
    let cache = |name: &str, lru: &LruStats| {
        format!(
            "{name} {} / {} (high {}) | {} entries, {} evicted",
            format_bytes(lru.bytes),
            format_bytes(lru.budget),
            format_bytes(lru.high_water),
            lru.entries,
            lru.evictions
        )
    };
    let optional = |value: Option<u64>| value.map_or_else(|| "--".to_string(), format_bytes);
    let frames = &stats.frame_pool;
    format!(
        "{}\n{}\nframe pool {} / {} (high {}) | {} textures, {} in use | {} reused, {} allocated, {} unpooled\nreadbacks {} ({}) | CPU fallback frames {}\nRSS {} | peak {}",
        cache("GPU", &stats.gpu),
        cache("CPU tiles", &stats.service.cpu_cache),
        format_bytes(frames.bytes),
        format_bytes(frames.budget),
        format_bytes(frames.high_water),
        frames.textures,
        frames.in_use,
        frames.reuses,
        frames.allocations,
        frames.unpooled,
        stats.readbacks.0,
        format_bytes(stats.readbacks.1),
        stats.cpu_fallback_frames,
        optional(process.resident),
        optional(process.peak_resident),
    )
}

fn format_duration(duration: Duration) -> String {
    if duration.as_secs() > 0 {
        format!("{:.2} s", duration.as_secs_f64())
    } else if duration.as_millis() > 0 {
        format!("{:.2} ms", duration.as_secs_f64() * 1_000.0)
    } else {
        format!("{:.0} us", duration.as_secs_f64() * 1_000_000.0)
    }
}

fn format_bytes(bytes: u64) -> String {
    const MEBIBYTE: f64 = 1024.0 * 1024.0;
    format!("{:.1} MiB", bytes as f64 / MEBIBYTE)
}

mod memory {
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

    #[cfg(all(unix, not(target_os = "macos")))]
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

    #[cfg(not(unix))]
    pub fn sample() -> Sample {
        Sample::default()
    }

    /// `ru_maxrss` as reported (bytes on macOS, KiB on Linux).
    #[cfg(unix)]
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_formatting_uses_stable_units() {
        assert_eq!(format_duration(Duration::from_micros(250)), "250 us");
        assert_eq!(format_duration(Duration::from_micros(12_500)), "12.50 ms");
        assert_eq!(format_duration(Duration::from_millis(1_250)), "1.25 s");
    }

    #[test]
    fn byte_formatting_reports_binary_megabytes() {
        assert_eq!(format_bytes(16 * 1024 * 1024), "16.0 MiB");
    }

    #[test]
    fn memory_and_stage_sections_show_reruns_pending_and_bytes() {
        let mut stats = DevelopStats::default();
        stats.runs.source = 12;
        stats.runs.final_pass = 40;
        stats.pending = 3;
        stats.gpu.bytes = 64 * 1024 * 1024;
        stats.gpu.budget = 256 * 1024 * 1024;
        stats.frame_pool.bytes = 32 * 1024 * 1024;
        stats.frame_pool.budget = 192 * 1024 * 1024;
        let stages = format_stages(&stats);
        assert!(stages.contains("source 12") && stages.contains("final 40"));
        assert!(stages.contains("pending 3"));
        let memory = format_memory(&stats, memory::sample());
        assert!(memory.starts_with("GPU 64.0 MiB / 256.0 MiB"), "{memory}");
        assert!(
            memory.contains("frame pool 32.0 MiB / 192.0 MiB") && memory.contains("readbacks 0"),
            "{memory}"
        );
        #[cfg(unix)]
        assert!(!memory.contains("RSS --"), "{memory}");
    }
}
