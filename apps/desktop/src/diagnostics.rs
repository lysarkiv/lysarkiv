use std::time::{Duration, Instant};

use preview_service::{DiagnosticsGeneration, DiagnosticsSnapshot, PreviewService};

use crate::AppWindow;

#[derive(Default)]
pub struct DiagnosticsController {
    last_service_generation: Option<DiagnosticsGeneration>,
    ui_generation: u64,
    rendered_ui_generation: u64,
    ui_rejected: u64,
    accepted: u64,
    latest_request_to_accepted: Option<Duration>,
}

impl DiagnosticsController {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn record_ui_rejection(&mut self) {
        self.ui_rejected = self.ui_rejected.saturating_add(1);
        self.ui_generation = self.ui_generation.wrapping_add(1);
    }

    pub fn record_accepted(&mut self, submitted_at: Instant) {
        self.accepted = self.accepted.saturating_add(1);
        self.latest_request_to_accepted = Some(submitted_at.elapsed());
        self.ui_generation = self.ui_generation.wrapping_add(1);
    }

    pub fn refresh_if_changed(
        &mut self,
        app: &AppWindow,
        service: Option<&PreviewService>,
    ) -> Result<(), preview_service::PreviewError> {
        let Some(service) = service else {
            return Ok(());
        };
        let snapshot = service.diagnostics()?;
        if self.last_service_generation == Some(snapshot.generation)
            && self.rendered_ui_generation == self.ui_generation
        {
            return Ok(());
        }
        self.last_service_generation = Some(snapshot.generation);
        self.rendered_ui_generation = self.ui_generation;
        self.apply(app, snapshot);
        Ok(())
    }

    fn apply(&self, app: &AppWindow, snapshot: DiagnosticsSnapshot) {
        app.set_diagnostics_worker(
            format!(
                "thread: {}\nstage: {}",
                snapshot.thread_name, snapshot.worker_stage
            )
            .into(),
        );
        app.set_diagnostics_source(format_source(snapshot).into());
        app.set_diagnostics_request(format_request(snapshot).into());
        app.set_diagnostics_timings(
            format_timings(snapshot, self.latest_request_to_accepted).into(),
        );
        app.set_diagnostics_counters(
            format!(
                "submitted {}\ncoalesced {}\nworker-rejected {}\nUI-rejected {}\naccepted {}",
                snapshot.submitted,
                snapshot.coalesced,
                snapshot.worker_rejected,
                self.ui_rejected,
                self.accepted
            )
            .into(),
        );
    }
}

fn format_source(snapshot: DiagnosticsSnapshot) -> String {
    let Some(source) = snapshot.source else {
        return "Source not ready".to_string();
    };
    let dimensions = snapshot
        .source_dimensions
        .map(|value| format!("{}x{}", value.width(), value.height()))
        .unwrap_or_else(|| "unknown".to_string());
    format!(
        "{dimensions}\n{}\nestimated {}\ndevice max edge {} px",
        source.source_format,
        format_bytes(source.estimated_source_bytes),
        source.maximum_texture_dimension_2d
    )
}

fn format_request(snapshot: DiagnosticsSnapshot) -> String {
    let Some(identity) = snapshot.latest_identity else {
        return "No request submitted".to_string();
    };
    let viewport = snapshot
        .latest_output_dimensions
        .map(|value| format!("{}x{}", value.width(), value.height()))
        .unwrap_or_else(|| "unknown".to_string());
    let exposure = snapshot
        .latest_exposure_ev
        .map(|value| format!("{value:+.1} EV"))
        .unwrap_or_else(|| "unknown EV".to_string());
    format!(
        "image {} | revision {} | sequence {}\n{exposure} | viewport {viewport}",
        identity.image_id.get(),
        identity.revision.get(),
        identity.sequence.get()
    )
}

fn format_timings(snapshot: DiagnosticsSnapshot, request_to_accepted: Option<Duration>) -> String {
    let (decode, development, packing, upload) = snapshot.source.map_or_else(
        || ("--".into(), "--".into(), "--".into(), "--".into()),
        |source| {
            (
                format_duration(source.raw_decode),
                format_duration(source.development),
                format_duration(source.rgba32f_packing),
                format_duration(source.host_upload_through_device_completion),
            )
        },
    );
    let render = snapshot
        .latest_render_host_wall_clock
        .map_or_else(|| "--".to_string(), format_duration);
    let accepted = request_to_accepted.map_or_else(|| "--".to_string(), format_duration);
    format!(
        "RAW decode: {decode}\ndevelopment: {development}\nRGBA32F pack: {packing}\nCPU->GPU upload through device completion: {upload}\nviewport through device completion: {render}\nrequest->accepted: {accepted}"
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
    fn reset_discards_metrics_from_a_retired_worker() {
        let mut controller = DiagnosticsController::default();
        controller.record_ui_rejection();
        controller.accepted = 3;
        controller.latest_request_to_accepted = Some(Duration::from_millis(4));
        controller.reset();
        assert_eq!(controller.ui_rejected, 0);
        assert_eq!(controller.accepted, 0);
        assert_eq!(controller.latest_request_to_accepted, None);
    }
}
