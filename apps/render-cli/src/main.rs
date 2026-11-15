//! `pwl render`: render one RAW through `render-core`, the app's shared
//! develop path, to a PNG.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use develop_settings::CropRect;
use develop_settings::{DevelopSettings, ProcessVersion};
use photo_workflow_render_cli::{
    EditParameters, RenderControl, RenderRequest, apply_assignment, apply_white_balance,
    parse_crop, parse_frame, parse_rotation, parse_straighten, render_with, write_png,
};

const USAGE: &str = "\
Usage: pwl render <INPUT.pef|INPUT.raf> -o <OUTPUT.png> [options]

Renders one RAW through the app's develop path (raw-loader develop, then
exposure, the process's tone curve and the sRGB display conversion) to an
8-bit sRGB PNG.

Options:
  -o, --output PATH    PNG file to write
      --set KEY=VALUE  Develop control override, e.g. exposure=0.5 or
                       light.exposure=-1 (repeatable; out-of-range is an error);
                       temperature=K or tint=N sets a custom white balance
      --white-balance M
                       as_shot (default), auto, daylight, cloudy, shade,
                       tungsten, fluorescent or flash
      --process N      Develop as process version N (default: the latest)
      --size N         Fit inside N pixels on the long edge, averaging in
                       scene-linear light; never upscales
      --workers N      Strip workers (default: every core)
      --timings        Print sizes and stage timings to stderr
      --frame X,Y,W,H  Crop setting: fractions of the oriented frame (after
                       EXIF orientation, --rotate and --flip). Without it a
                       RAF shot at an in-camera aspect is cropped to it
      --full-frame     Crop setting: the whole frame, ignoring any in-camera
                       aspect crop
      --straighten DEG Straighten clockwise by DEG (within ±45); the crop
                       shrinks about its centre to stay inside the photo
      --rotate DEG     Rotate clockwise by 0, 90, 180 or 270 after the EXIF
                       orientation
      --flip           Mirror left to right after --rotate
      --crop X,Y,W,H   Render only this rectangle (pixels) of the
                       full-resolution framed image, at 1:1 unless --size is
                       smaller
      --no-orient      Render the stored developed frame as decoded: no EXIF
                       orientation, framing settings or in-camera crop
  -h, --help           Show this help
";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("pwl: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Render(message)) => {
            eprintln!("pwl: {message}");
            ExitCode::FAILURE
        }
    }
}

enum Failure {
    Usage(String),
    Render(String),
}

struct Arguments {
    settings: DevelopSettings,
    input: PathBuf,
    output: PathBuf,
    size: Option<u32>,
    crop: Option<raw_loader::PixelRect>,
    orient: bool,
    workers: Option<NonZeroUsize>,
    timings: bool,
}

fn parse(arguments: &[String]) -> Result<Arguments, Failure> {
    let usage = |message: String| Failure::Usage(message);
    let mut settings = DevelopSettings::default();
    let (mut input, mut output) = (None, None);
    let (mut size, mut crop, mut workers) = (None, None, None);
    let (mut orient, mut timings) = (true, false);
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| {
            rest.next()
                .cloned()
                .ok_or_else(|| usage(format!("{name} needs a value")))
        };
        let positive = |name: &str, text: &str| {
            text.parse::<u32>()
                .ok()
                .filter(|&number| number > 0)
                .ok_or_else(|| usage(format!("{name} needs a positive integer, got '{text}'")))
        };
        match argument.as_str() {
            "-o" | "--output" => output = Some(PathBuf::from(value(argument)?)),
            "--set" => apply_assignment(&mut settings, &value(argument)?)
                .map_err(|error| usage(error.to_string()))?,
            "--size" => size = Some(positive(argument, &value(argument)?)?),
            "--process" => {
                let text = value(argument)?;
                settings.process_version = text
                    .parse::<u32>()
                    .ok()
                    .and_then(ProcessVersion::from_number)
                    .ok_or_else(|| {
                        usage(format!("--process needs a known version, got '{text}'"))
                    })?;
            }
            "--workers" => {
                let text = value(argument)?;
                workers = NonZeroUsize::new(positive(argument, &text)? as usize);
            }
            "--timings" => timings = true,
            "--crop" => {
                crop =
                    Some(parse_crop(&value(argument)?).map_err(|error| usage(error.to_string()))?);
            }
            "--white-balance" => {
                apply_white_balance(&mut settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            "--no-orient" => orient = false,
            "--frame" => {
                let frame = parse_frame(&value(argument)?).map_err(|e| usage(e.to_string()))?;
                settings.adjustments.geometry.crop = Some(frame);
            }
            "--full-frame" => settings.adjustments.geometry.crop = Some(CropRect::FULL),
            "--straighten" => {
                settings.adjustments.geometry.straighten_degrees =
                    parse_straighten(&value(argument)?).map_err(|e| usage(e.to_string()))?;
            }
            "--rotate" => {
                settings.adjustments.geometry.quarter_turns =
                    parse_rotation(&value(argument)?).map_err(|e| usage(e.to_string()))?;
            }
            "--flip" => settings.adjustments.geometry.flip_horizontal = true,
            flag if flag.starts_with('-') => {
                return Err(usage(format!("unknown option '{flag}'")));
            }
            path if input.is_some() => {
                return Err(usage(format!("unexpected argument '{path}'")));
            }
            path => input = Some(PathBuf::from(path)),
        }
    }
    Ok(Arguments {
        settings,
        input: input.ok_or_else(|| usage("missing INPUT".into()))?,
        output: output.ok_or_else(|| usage("missing -o OUTPUT.png".into()))?,
        size,
        crop,
        orient,
        workers,
        timings,
    })
}

fn run(arguments: &[String]) -> Result<(), Failure> {
    if arguments.is_empty() || arguments.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return Ok(());
    }
    if arguments[0] != "render" {
        return Err(Failure::Usage(format!(
            "unknown command '{}'; expected 'render'",
            arguments[0]
        )));
    }
    let parsed = parse(&arguments[1..])?;
    let edits = parsed
        .settings
        .to_edit_parameters()
        .map_err(|error| Failure::Usage(error.to_string()))?;
    render_png(&parsed, edits)
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn render_png(parsed: &Arguments, edits: EditParameters) -> Result<(), Failure> {
    let request = RenderRequest {
        edits,
        long_edge: parsed.size,
        crop: parsed.crop,
        apply_orientation: parsed.orient,
    };
    let control = RenderControl {
        workers: parsed.workers,
        cancel: None,
    };
    let rendered = render_with(&parsed.input, &request, &control)
        .map_err(|error| Failure::Render(error.to_string()))?;
    let started = Instant::now();
    write_png(&parsed.output, &rendered).map_err(|error| Failure::Render(error.to_string()))?;
    let encode = started.elapsed();

    if parsed.timings {
        let t = rendered.timings;
        eprintln!(
            "camera={} {} orientation={} frame={}x{} output={}x{} exposure_ev={} {}",
            rendered.make,
            rendered.model,
            rendered.orientation.exif_value(),
            rendered.frame.width(),
            rendered.frame.height(),
            rendered.dimensions.width(),
            rendered.dimensions.height(),
            parsed.settings.adjustments.light.exposure_ev,
            parsed.settings.process_version,
        );
        eprintln!(
            "decode_ms={:.1} develop_ms={:.1} display_cpu_ms={:.1} encode_ms={:.1}",
            milliseconds(t.decode),
            milliseconds(t.develop),
            milliseconds(t.display),
            milliseconds(encode),
        );
    }
    Ok(())
}
