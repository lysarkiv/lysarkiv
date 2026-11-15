//! `pwl render`: render one RAW through the durable develop path to a PNG.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use develop_settings::ProcessVersion;
use photo_workflow_render_cli::{RenderRequest, apply_assignment, parse_crop, render, write_png};

const USAGE: &str = "\
Usage: pwl render <INPUT.pef|INPUT.raf> -o <OUTPUT.png> [options]

Renders one RAW through the app's develop path (raw-loader as-shot develop,
then exposure and the linear-to-sRGB display conversion) to an 8-bit sRGB PNG.

Options:
  -o, --output PATH    PNG file to write
      --set KEY=VALUE  Develop control override, e.g. exposure=0.5 or
                       light.exposure=-1 (repeatable; out-of-range is an error)
      --size N         Fit the image (or crop) inside N pixels on its long
                       edge, averaging in scene-linear light; never upscales
      --crop X,Y,W,H   Render only this rectangle of the full-resolution
                       displayed (EXIF-oriented) frame, at 1:1 unless --size
                       is smaller
      --process N      Develop as process version N (default: the latest)
      --no-orient      Ignore the EXIF orientation (crop is then in stored
                       developed-frame coordinates)
      --timings        Print camera, geometry and stage timings to stderr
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

    let mut request = RenderRequest::default();
    let mut input = None;
    let mut output = None;
    let mut timings = false;
    let mut rest = arguments[1..].iter();
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| {
            rest.next()
                .cloned()
                .ok_or_else(|| Failure::Usage(format!("{name} needs a value")))
        };
        match argument.as_str() {
            "-o" | "--output" => output = Some(PathBuf::from(value(argument)?)),
            "--set" => apply_assignment(&mut request.settings, &value(argument)?)
                .map_err(|error| Failure::Usage(error.to_string()))?,
            "--size" => {
                let text = value(argument)?;
                let size = text
                    .parse::<u32>()
                    .ok()
                    .filter(|&size| size > 0)
                    .ok_or_else(|| {
                        Failure::Usage(format!("--size needs a positive integer, got '{text}'"))
                    })?;
                request.long_edge = Some(size);
            }
            "--crop" => {
                request.crop = Some(
                    parse_crop(&value(argument)?)
                        .map_err(|error| Failure::Usage(error.to_string()))?,
                );
            }
            "--process" => {
                let text = value(argument)?;
                request.settings.process_version = text
                    .parse::<u32>()
                    .ok()
                    .and_then(ProcessVersion::from_number)
                    .ok_or_else(|| {
                        Failure::Usage(format!("--process needs a known version, got '{text}'"))
                    })?;
            }
            "--no-orient" => request.apply_orientation = false,
            "--timings" => timings = true,
            flag if flag.starts_with('-') => {
                return Err(Failure::Usage(format!("unknown option '{flag}'")));
            }
            path if input.is_none() => input = Some(PathBuf::from(path)),
            extra => return Err(Failure::Usage(format!("unexpected argument '{extra}'"))),
        }
    }
    let input = input.ok_or_else(|| Failure::Usage("missing INPUT".into()))?;
    let output = output.ok_or_else(|| Failure::Usage("missing -o OUTPUT.png".into()))?;

    let rendered = render(&input, &request).map_err(|error| Failure::Render(error.to_string()))?;
    let started = Instant::now();
    write_png(&output, &rendered).map_err(|error| Failure::Render(error.to_string()))?;
    let encode = started.elapsed();

    if timings {
        let stage = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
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
            request.settings.adjustments.light.exposure_ev,
            request.settings.process_version,
        );
        eprintln!(
            "decode_ms={:.1} develop_ms={:.1} display_ms={:.1} encode_ms={:.1}",
            stage(t.decode),
            stage(t.develop),
            stage(t.display),
            stage(encode),
        );
    }
    Ok(())
}
