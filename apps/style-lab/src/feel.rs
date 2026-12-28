//! The feel part of the lab: measurements of the motion variants on the
//! Develop bench (a knob dragged at 120 Hz, a section collapsed) and
//! recordings of the same bench as mp4 (through ffmpeg).
//!
//! The numbers come from the software renderer on a mock clock. They
//! compare the variants with one another. They are not the GPU renderer's
//! frame times; `--run` shows those on the real thing.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use crate::headless::Headless;
use crate::{LabBench, LabData, LabState, MotionPresets, data};

pub const VARIANTS: [&str; 3] = ["A", "B", "C"];
const NAMES: [&str; 3] = ["Instant", "Quick ease", "Smooth"];

/// 120 Hz, a ProMotion screen's refresh.
const FRAME_120: Duration = Duration::from_nanos(8_333_333);
const FRAME_60: Duration = Duration::from_nanos(16_666_667);

pub struct Feel {
    pub variant: usize,
    /// Dispatching a pointer move and repainting what changed.
    pub frame_median_ms: f64,
    pub frame_p95_ms: f64,
    pub frame_max_ms: f64,
    /// The pointer's speed during the drag, px/s.
    pub drag_speed: f32,
    /// How far the knob trails the pointer during a drag, and for how long.
    pub lag_mean_px: f32,
    pub lag_mean_ms: f64,
    pub lag_max_px: f32,
    /// From the pointer stopping to the knob resting under it.
    pub settle_ms: f64,
    /// From clicking Colour's heading to the panel resting.
    pub collapse_ms: f64,
    pub expand_ms: f64,
    /// Drawing a frame of the collapse or expand.
    pub section_frame_p95_ms: f64,
}

impl Feel {
    pub fn line(&self) -> String {
        format!(
            "{}: drag frame {:.1} ms (p95 {:.1}) · knob trails {:.1} px ({:.0} ms) at {:.0} px/s, rests {:.0} ms after the pointer · collapse {:.0} ms, expand {:.0} ms, frame p95 {:.1} ms",
            VARIANTS[self.variant],
            self.frame_median_ms,
            self.frame_p95_ms,
            self.lag_mean_px,
            self.lag_mean_ms,
            self.drag_speed,
            self.settle_ms,
            self.collapse_ms,
            self.expand_ms,
            self.section_frame_p95_ms,
        )
    }
}

fn bench(variant: usize, scale: f32) -> Headless<LabBench> {
    let mut bench = Headless::new(LabBench::new, (1440, 891), scale, true);
    data::install(&bench.component.global::<LabData>());
    let preset = i32::try_from(variant).unwrap_or_default();
    bench
        .component
        .global::<MotionPresets>()
        .invoke_apply(preset);
    bench.component.set_variant(preset);
    bench.settle();
    bench
}

/// Frames (at `frame`) until nothing needs drawing, and how long each
/// took to draw.
fn frames_until_idle(bench: &mut Headless<LabBench>, frame: Duration, times: &mut Vec<f64>) -> u32 {
    let mut frames = 0;
    while frames < 600 {
        bench.advance(frame);
        let began = Instant::now();
        if !bench.render() {
            break;
        }
        times.push(began.elapsed().as_secs_f64() * 1000.0);
        frames += 1;
    }
    frames
}

fn ms(frames: u32, frame: Duration) -> f64 {
    f64::from(frames) * frame.as_secs_f64() * 1000.0
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

pub fn measure(variant: usize) -> Feel {
    let mut bench = bench(variant, 2.0);
    let lab = &bench.component;
    let width = lab.get_probe_width();
    let y = lab.get_probe_y() + lab.get_probe_height() / 2.0;
    let start = lab.get_knob_x();
    let knob_start = start;
    bench.pointer_move(start, y);
    bench.pointer_down(start, y);
    bench.render();

    // Two sweeps over 40% of the track and back, in one second.
    let frames = 120;
    let amplitude = width * 0.4;
    let speed = amplitude * 4.0;
    let mut times = Vec::with_capacity(frames);
    let mut lags = Vec::with_capacity(frames);
    let mut x = start;
    for frame in 1..=frames {
        let phase = (frame as f32 * 2.0 / frames as f32).fract();
        let offset = if phase < 0.5 {
            phase * 2.0 * amplitude
        } else {
            (1.0 - phase) * 2.0 * amplitude
        };
        // Clamped so the pointer stays over the track.
        x = (start - offset).max(lab_left(&bench) + 1.0);
        bench.advance(FRAME_120);
        let began = Instant::now();
        bench.pointer_move(x, y);
        bench.render();
        times.push(began.elapsed().as_secs_f64() * 1000.0);
        let knob = bench.component.get_knob_x() - knob_start;
        lags.push(((x - start) - knob).abs());
    }
    let mut settle = 0;
    while settle < 600 {
        let knob = bench.component.get_knob_x() - knob_start;
        if ((x - start) - knob).abs() < 0.5 {
            break;
        }
        bench.advance(FRAME_120);
        bench.render();
        settle += 1;
    }
    bench.pointer_up(x, y);
    bench.settle();

    let heading_x = bench.component.get_panel_x() + 60.0;
    let heading_y = bench.component.get_heading_y();
    let mut section_times = Vec::new();
    bench.click(heading_x, heading_y);
    let collapse = frames_until_idle(&mut bench, FRAME_120, &mut section_times);
    // Away from the heading, so its hover fade is not timed as the expand.
    bench.pointer_move(heading_x - 200.0, heading_y);
    bench.settle();
    bench.click(heading_x, heading_y);
    let expand = frames_until_idle(&mut bench, FRAME_120, &mut section_times);
    assert!(bench.component.get_colour_open(), "Colour reopened");

    times.sort_by(f64::total_cmp);
    section_times.sort_by(f64::total_cmp);
    let lag_mean_px = lags.iter().sum::<f32>() / lags.len().max(1) as f32;
    Feel {
        variant,
        drag_speed: speed,
        lag_mean_ms: f64::from(lag_mean_px / speed.max(1.0)) * 1000.0,
        section_frame_p95_ms: percentile(&section_times, 0.95),
        frame_median_ms: percentile(&times, 0.5),
        frame_p95_ms: percentile(&times, 0.95),
        frame_max_ms: times.last().copied().unwrap_or_default(),
        lag_mean_px,
        lag_max_px: lags.iter().copied().fold(0.0, f32::max),
        settle_ms: ms(settle, FRAME_120),
        collapse_ms: ms(collapse, FRAME_120),
        expand_ms: ms(expand, FRAME_120),
    }
}

fn lab_left(bench: &Headless<LabBench>) -> f32 {
    bench.component.get_probe_x()
}

pub fn write_report(out: &Path, feel: &[Feel]) -> std::io::Result<()> {
    std::fs::create_dir_all(out)?;
    let mut json = String::from("[\n");
    for (index, f) in feel.iter().enumerate() {
        json.push_str(&format!(
            "  {{\"variant\": \"{}\", \"name\": \"{}\", \"frame_median_ms\": {:.2}, \"frame_p95_ms\": {:.2}, \"frame_max_ms\": {:.2}, \"drag_speed_px_s\": {:.0}, \"lag_mean_px\": {:.2}, \"lag_mean_ms\": {:.1}, \"lag_max_px\": {:.2}, \"settle_ms\": {:.1}, \"collapse_ms\": {:.1}, \"expand_ms\": {:.1}, \"section_frame_p95_ms\": {:.2}}}{}\n",
            VARIANTS[f.variant],
            NAMES[f.variant],
            f.frame_median_ms,
            f.frame_p95_ms,
            f.frame_max_ms,
            f.drag_speed,
            f.lag_mean_px,
            f.lag_mean_ms,
            f.lag_max_px,
            f.settle_ms,
            f.collapse_ms,
            f.expand_ms,
            f.section_frame_p95_ms,
            if index + 1 == feel.len() { "" } else { "," },
        ));
    }
    json.push_str("]\n");
    std::fs::write(out.join("feel.json"), json)?;

    let mut md = String::from(
        "| Variant | Drag frame median | p95 | max | Knob trails (mean) | max | Rests after the pointer | Collapse | Expand | Section frame p95 |\n|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for f in feel {
        md.push_str(&format!(
            "| {} {} | {:.1} ms | {:.1} ms | {:.1} ms | {:.1} px ({:.0} ms) | {:.1} px | {:.0} ms | {:.0} ms | {:.0} ms | {:.1} ms |\n",
            VARIANTS[f.variant],
            NAMES[f.variant],
            f.frame_median_ms,
            f.frame_p95_ms,
            f.frame_max_ms,
            f.lag_mean_px,
            f.lag_mean_ms,
            f.lag_max_px,
            f.settle_ms,
            f.collapse_ms,
            f.expand_ms,
            f.section_frame_p95_ms,
        ));
    }
    md.push_str(
        "\nThe Develop bench (`LabBench`), headless: Slint's software renderer at 2× (1440×891), a \
         mock clock at 120 Hz (8.3 ms a frame), Exposure dragged in two sweeps over 40% of its \
         track and back in a second, then Colour collapsed and expanded. Frame times are CPU \
         times to dispatch the move and repaint what changed, on a loaded laptop: they compare \
         the variants with one another, not the GPU renderer. Collapse and expand count the \
         frames until nothing more is drawn, including the frame that shows the click.\n",
    );
    std::fs::write(out.join("feel.md"), md)
}

/// ffmpeg, from `LYSARKIV_FFMPEG`, Homebrew or the `PATH`.
fn ffmpeg() -> Option<PathBuf> {
    if let Some(path) = lysarkiv_env::var_os("LYSARKIV_FFMPEG") {
        return Some(PathBuf::from(path));
    }
    let homebrew = PathBuf::from("/opt/homebrew/bin/ffmpeg");
    if homebrew.exists() {
        return Some(homebrew);
    }
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| PathBuf::from("ffmpeg"))
}

/// The recording's frames go to ffmpeg as raw RGBA, cropped to the panel.
struct Recorder {
    child: std::process::Child,
    crop: (u32, u32, u32, u32),
}

impl Recorder {
    fn frame(&mut self, bench: &mut Headless<LabBench>) -> std::io::Result<()> {
        bench.advance(FRAME_60);
        bench.render();
        let rgba = bench.rgba();
        let (left, top, width, height) = self.crop;
        let stride = bench.size().0;
        let stdin = self.child.stdin.as_mut().expect("ffmpeg's input");
        for y in top..top + height {
            let start = ((y * stride + left) * 4) as usize;
            stdin.write_all(&rgba[start..start + (width * 4) as usize])?;
        }
        Ok(())
    }
}

/// Moves the drawn pointer (and the real one) over `frames` frames.
fn glide(
    recorder: &mut Recorder,
    bench: &mut Headless<LabBench>,
    from: (f32, f32),
    to: (f32, f32),
    frames: u32,
) -> std::io::Result<()> {
    for frame in 1..=frames {
        let t = frame as f32 / frames as f32;
        // Ease in and out, as a hand moves.
        let t = t * t * (3.0 - 2.0 * t);
        let x = from.0 + (to.0 - from.0) * t;
        let y = from.1 + (to.1 - from.1) * t;
        point(bench, x, y);
        recorder.frame(bench)?;
    }
    Ok(())
}

fn point(bench: &Headless<LabBench>, x: f32, y: f32) {
    let state = bench.component.global::<LabState>();
    state.set_pointer_x(x);
    state.set_pointer_y(y);
    bench.pointer_move(x, y);
}

fn step(bench: &Headless<LabBench>, text: &str) {
    bench.component.set_step(text.into());
}

fn hold(
    recorder: &mut Recorder,
    bench: &mut Headless<LabBench>,
    frames: u32,
) -> std::io::Result<()> {
    for _ in 0..frames {
        recorder.frame(bench)?;
    }
    Ok(())
}

/// Records the bench for `variant`: a drag, a Shift drag, a scroll over
/// the slider and over its value, and Colour collapsed and expanded.
pub fn record(out: &Path, variant: usize) -> std::io::Result<Option<PathBuf>> {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("style-lab: no ffmpeg (set LYSARKIV_FFMPEG), so no recording");
        return Ok(None);
    };
    std::fs::create_dir_all(out)?;
    let scale = 2.0;
    let mut bench = bench(variant, scale);
    bench
        .component
        .global::<LabState>()
        .set_pointer_visible(true);
    let lab = &bench.component;
    let panel_x = lab.get_panel_x();
    let probe = (
        lab.get_probe_x(),
        lab.get_probe_y() + lab.get_probe_height() / 2.0,
        lab.get_probe_width(),
    );
    let knob = lab.get_knob_x();
    let heading = (panel_x + 60.0, lab.get_heading_y());

    // The panel and the caption to its left, which names the variant and
    // the step.
    let (width, height) = bench.size();
    let left = ((lab.get_caption_x() * scale) as u32) & !1;
    let crop = (left, 0, (width - left) & !1, height & !1);
    let path = out.join(format!(
        "feel-{}-{}.mp4",
        VARIANTS[variant].to_lowercase(),
        NAMES[variant].to_lowercase().replace(' ', "-")
    ));
    let child = Command::new(ffmpeg)
        .args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
        ])
        .args([
            "-s",
            &format!("{}x{}", crop.2, crop.3),
            "-r",
            "60",
            "-i",
            "-",
        ])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20"])
        .args(["-movflags", "+faststart"])
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()?;
    let mut recorder = Recorder { child, crop };
    let r = &mut recorder;
    let b = &mut bench;

    let rest = (panel_x - 120.0, probe.1 + 140.0);
    point(b, rest.0, rest.1);
    step(b, "Drag Exposure");
    hold(r, b, 30)?;
    // Drag Exposure.
    glide(r, b, rest, (knob, probe.1), 30)?;
    b.pointer_down(knob, probe.1);
    glide(r, b, (knob, probe.1), (knob + probe.2 * 0.3, probe.1), 36)?;
    glide(
        r,
        b,
        (knob + probe.2 * 0.3, probe.1),
        (knob - probe.2 * 0.3, probe.1),
        60,
    )?;
    glide(r, b, (knob - probe.2 * 0.3, probe.1), (knob, probe.1), 36)?;
    hold(r, b, 18)?;
    b.pointer_up(knob, probe.1);
    hold(r, b, 18)?;
    // The same with Shift held: a tenth of the speed where the variant
    // has fine adjust.
    step(b, "Shift-drag: fine adjust");
    b.key(slint::platform::Key::Shift, true);
    b.pointer_down(knob, probe.1);
    glide(r, b, (knob, probe.1), (knob + probe.2 * 0.3, probe.1), 60)?;
    hold(r, b, 18)?;
    b.pointer_up(knob + probe.2 * 0.3, probe.1);
    b.key(slint::platform::Key::Shift, false);
    hold(r, b, 18)?;
    // Scroll over the track, then over the value.
    let track = (probe.0 + probe.2 * 0.5, probe.1);
    step(b, "Two-finger scroll over the slider");
    glide(r, b, (knob + probe.2 * 0.3, probe.1), track, 24)?;
    for _ in 0..12 {
        b.wheel(track.0, track.1, 6.0);
        hold(r, b, 3)?;
    }
    hold(r, b, 30)?;
    let value = (probe.0 + probe.2 + 22.0, probe.1);
    step(b, "Two-finger scroll over the value");
    glide(r, b, track, value, 24)?;
    for _ in 0..12 {
        b.wheel(value.0, value.1, -6.0);
        hold(r, b, 3)?;
    }
    hold(r, b, 30)?;
    // Collapse and expand Colour.
    step(b, "Collapse and expand Colour");
    glide(r, b, value, heading, 30)?;
    b.click(heading.0, heading.1);
    hold(r, b, 48)?;
    b.click(heading.0, heading.1);
    hold(r, b, 48)?;
    glide(r, b, heading, rest, 30)?;
    hold(r, b, 30)?;

    drop(recorder.child.stdin.take());
    let status = recorder.child.wait()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("ffmpeg failed: {status}")));
    }
    Ok(Some(path))
}
