//! `pwl render` renders one RAW to a PNG; `pwl export` exports RAWs to JPEG.
//! Both run `render-core`, the desktop app's export path. `pwl presets
//! import` imports PWL, Lightroom and Camera Raw develop presets (#175,
//! #255). `pwl --help` is the overview, `pwl <command> --help` a command's
//! options; the app bundle ships `pwl` (#255).

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use develop_settings::CropRect;
use develop_settings::{DevelopSettings, ProcessVersion};
use photo_workflow_render_cli::export::{
    ExportBatch, ExportJob, ExportOptions, ExportOutcome, ExportSize, FilenameTemplate,
    KeywordExport, MetadataMode, OutputSharpening, OverwritePolicy, SharpenLevel, SharpenParams,
    run_batch,
};
use photo_workflow_render_cli::{
    EditParameters, RenderControl, RenderRequest, SourceScale, apply_assignment, apply_black_white,
    apply_camera_profile_dirs, apply_curve, apply_curve_splits, apply_grade, apply_grain,
    apply_lut, apply_lut_input, apply_preset_file, apply_profile, apply_vignette_style,
    apply_white_balance, parse_crop, parse_frame, parse_mask, parse_mask_component, parse_rotation,
    parse_spot, parse_straighten, profile_warning, render_scaled_with, write_png,
};

const RENDER_USAGE: &str = "\
Usage: pwl render <INPUT> -o <OUTPUT.png> [options]
       pwl export <INPUT>... -d <FOLDER> [options]

`render` renders one RAW through the app's develop path (raw-loader develop,
the process's sharpening and chroma noise reduction, then exposure, the tone
and colour controls, its tone curve and the sRGB display conversion) to an
8-bit sRGB PNG. `export` renders each input the same way and writes an sRGB
JPEG with an embedded sRGB ICC profile and basic EXIF, exactly as the app's
File > Export does. An INPUT is a RAW file in one of these formats:
{formats}

Common options:
      --catalog PATH   Read each input's current version from this catalog.
                       The inputs must already be in the catalog. Cannot
                       be combined with develop overrides such as --set.
      --preset FILE    Apply a preset first, as the app's Apply Preset does
                       at 100 %: a PWL preset, or a Lightroom or Camera
                       Raw develop preset (.lrtemplate or .xmp content,
                       whatever the file's extension), converted as
                       `presets import` converts it. Only
                       the values it holds change; later options override
                       them (repeatable, applied in order)
      --set KEY=VALUE  Develop control override, e.g. exposure=0.5,
                       light.exposure=-1, contrast=20, highlights=-60 or
                       color.vibrance=30 (repeatable; out-of-range is an error);
                       temperature=K or tint=N sets a custom white balance;
                       geometry.perspective_vertical, perspective_horizontal
                       and distortion (-100..100) correct perspective and
                       lens distortion, the crop shrinking to stay inside;
                       detail.sharpen_amount (0..150), sharpen_radius
                       (0.5..3 px), sharpen_detail and sharpen_masking
                       (0..100) set the sharpening, and detail.texture
                       and clarity (-100..100) the presence (process 6
                       and later), texture_threshold and clarity_size
                       (0..100) their noise threshold and scale
                       (process 9 and later); noise_luminance,
                       noise_luminance_detail, noise_luminance_contrast,
                       noise_color, noise_color_detail and
                       noise_color_smoothness (0..100) reduce noise
                       (process 17 and later);
                       lens.vignetting (-400..400, +100 lifts the
                       corners 2 EV, +400 8 EV), vignetting_midpoint,
                       hardness, roundness (0..100) and vignetting_x/_y
                       (-100..100) correct lens vignetting over the
                       uncropped frame (process 10 and later);
                       effects.vignette (-200..200, -100 darkens the
                       edges 2 EV, -200 4 EV), vignette_midpoint,
                       roundness (-100..100), feather and highlights
                       (0..100) add a creative post-crop vignette;
                       black_white.red, orange, yellow, green, aqua, blue,
                       purple and magenta (-100..100) set the black & white
                       mix and turn black & white on;
                       color_mixer.red_hue, red_saturation,
                       red_luminance (and orange, yellow, green, aqua,
                       blue, purple, magenta; -100..100) set the colour
                       mixer, calibration.red_hue, red_saturation (and
                       green, blue) and shadows_tint (-100..100) the
                       calibration; lut.strength
                       (0..100, after --lut) blends the LUT in;
                       tone_curve.highlights, lights, darks and shadows
                       (-100..100) shape the parametric Tone Curve;
                       color_grading.blending (0..100, default 50) and
                       balance (-100..100) shape Colour Grading
      --white-balance M
                       as_shot (default), auto, daylight, cloudy, shade,
                       tungsten, fluorescent or flash
      --black-white F  Black & white with filter F: neutral, red, orange,
                       yellow, green or blue (off: colour, the default)
      --vignette-style S
                       The post-crop vignette's style: exposure (the
                       default: an exposure offset before the tone
                       controls, rolling highlights off below white;
                       highlights spares them from darkening) or paint
                       (darkens or lightens the finished picture)
      --grain A[,S[,R]]
                       Film grain: Amount, and optionally Size (kept, 25 by
                       default) and Roughness (kept, 50 by default), 0..100 as in
                       Lightroom; 0 turns it off
      --curve C=X:Y,X:Y,...
                       Tone Curve point curve for channel C (rgb, red,
                       green or blue), points in 0..255 as in Lightroom;
                       C=off straightens it. Repeatable
      --curve-splits S,M,H
                       The parametric Tone Curve's splits in percent
                       (default 25,50,75)
      --grade R=H,S[,L]
                       Colour Grading range R (shadows, midtones,
                       highlights or global): hue H (0..360), saturation
                       S (0..100) and luminance L (-100..100, default 0).
                       Repeatable
      --lut PATH       Apply a .cube 3D LUT (read, not imported), at full
                       strength, its input guessed from the file name
                       (F-Log2 or F-Log in it, else display); off: none
      --lut-input I    What the LUT expects: display (sRGB / Rec. 709
                       values, after the tone curve), f_log or f_log2
                       (Fujifilm log from the scene, instead of the curve)
      --profile P      Camera profile (#254): a .dcp file's path (read where
                       it is, never copied; named by its file name if it
                       has no ProfileName), or a name such as Adobe
                       Standard, found for the photo's camera in the
                       camera profile folders; embedded: the profile a
                       DNG embeds (process 14 and later, the default for
                       a LinearRaw DNG that embeds one); off or none: none
                       (PWL's own colour, otherwise the default). Warns
                       for a photo whose camera has none of it
      --camera-profiles DIRS
                       Search these colon-separated folders for camera
                       profiles instead of Camera Raw's and Lightroom
                       Classic's (also PWL_CAMERA_PROFILE_DIRS)
      --process N      Develop as process version N (default: the latest)
      --size N         Fit inside N pixels on the long edge, averaging in
                       scene-linear light; never upscales. `export` also
                       accepts `original` (the default)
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
      --no-lens-profile
                       Do not correct the lens with the profile a RAF or
                       NEF embeds: distortion (#92, #274; process 7 and
                       later) and a RAF's colour fringes (#167, process 12
                       and later)
      --spot MODE,X,Y,R,SX,SY[,FEATHER[,OPACITY]]
                       Heal or clone a spot (#131; repeatable, blended in
                       order): MODE heal or clone; the centre X,Y and the
                       source SX,SY as fractions of the stored (sensor)
                       frame, R a fraction of its long side; FEATHER
                       (default 0.5) and OPACITY (default 1) in 0..1
      --mask KIND,...[,KEY=VALUE...][,invert]
                       A masked local adjustment (#198; repeatable, at
                       most 16, summed): linear,X0,Y0,X1,Y1 (the full
                       effect at the first point, none at the second),
                       radial,CX,CY,RX,RY (radii per axis) or
                       brush,X0,Y0,X1,Y1,... (one stroke; 0..1); points as
                       fractions of the frame after the EXIF orientation
                       (-1..2, before --rotate and --flip), radii of its
                       long side (0.002..2). KEY is exposure (-4..4 EV),
                       contrast, highlights, shadows, temperature, tint,
                       saturation, texture or clarity (-100..100;
                       +temperature warms, +tint turns magenta; texture
                       and clarity from process 6), amount (0..100,
                       default 100), for radial angle (-180..180),
                       feather (default 50) and roundness (default 100,
                       0..100), and for brush radius (0.001..0.5 of the
                       long side, default 0.02), feather (default 50) and
                       flow (default 100); luminance,LOW,HIGH (L*,
                       0..100) or colour,HUE,SATURATION,RANGE (0..360,
                       0..100, 0..100), which read the exposed pixel,
                       with feather (0..100). E.g. --mask
                       linear,0.5,0,0.5,0.4,exposure=-1,highlights=-30
      --mask-component MODE,KIND,...[,KEY=VALUE...]
                       A further component of the --mask before it
                       (#198; at most 4, one brush): MODE add, subtract
                       or intersect, KIND and its shape options as for
                       --mask. E.g. --mask-component
                       intersect,luminance,50,100,feather=30
  -h, --help           Show this help

render options:
  -o, --output PATH    PNG file to write
      --crop X,Y,W,H   Render only this rectangle (pixels) of the
                       full-resolution framed image, at 1:1 unless --size is
                       smaller
      --no-orient      Render the stored developed frame as decoded: no EXIF
                       orientation, framing settings or in-camera crop
      --binned         Read the coarsest binned level that still has a block
                       per output pixel instead of every developed pixel, as
                       the Library's developed thumbnails do; needs --size

export options:
  -d, --dest FOLDER    Folder to write into (created if missing)
      --quality Q      JPEG quality 1-100 (default 90)
      --name TEMPLATE  File name without extension, with '/' for subfolders
                       of FOLDER (made as needed); tokens: {original} (the
                       input's name, the default), {date} (YYYYMMDD),
                       {YYYY} {YY} {MM} {DD} {hh} {mm} {ss} (the EXIF capture
                       time as the camera wrote it, else the file's
                       modification time), {folder} (the input's folder),
                       {camera} (its model), e.g. '{YYYY}/{date}-{original}'
      --overwrite P    When the file exists: skip, number (default) or
                       overwrite
      --metadata MODE  all (default), all-except-location,
                       copyright-and-contact-only, or none
      --no-metadata    Legacy spelling for --metadata none
      --strip-gps      Legacy spelling for --metadata all-except-location
      --keywords K     hierarchy (default): the file's keywords and their
                       lr:hierarchicalSubject paths; leaves: the keywords
                       without the paths
      --output-sharpen L
                       Sharpen for Screen after the resize: off (default),
                       low (40%, 0.6 px, 2), standard (70%, 0.7 px, 2) or
                       high (110%, 0.8 px, 2)
      --output-sharpen-amount A, --output-sharpen-radius R,
      --output-sharpen-threshold T
                       Custom sharpening: Amount 0-150 (%), Radius 0.3-2.0
                       (output pixels) and Threshold 0-20 (levels); each
                       starts from --output-sharpen's level (standard when
                       not given)
";

const PRESETS_USAGE: &str = "\
Usage: pwl presets import <PATH> [--dry-run] [--group NAME] [--to FOLDER]
                                 [--verbose]

Imports develop presets into PWL's presets, as the app's Import Presets...
does: PWL presets, Lightroom Classic templates and Lightroom or Camera Raw
XMP presets. Each file's format is read from its content, not its
extension (a template saved as .json is read as a template). The files are
read, never run or changed.

  PATH                 A preset file, or a folder of them: its .json,
                       .lrtemplate and .xmp files, read recursively. Each
                       preset becomes a PWL preset holding just the fields
                       it holds, in a group named after its folder (an
                       .xmp preset's own group first; a PWL preset chosen
                       on its own goes into My Looks). A name already
                       taken by a different preset becomes “Name 2”; the
                       same preset is not imported twice
      --dry-run        Only report what would be imported: per preset its
                       format and the fields mapped, approximated, skipped
                       and neutral, and the tools PWL does not have yet
      --group NAME     Import every preset into group NAME
      --to FOLDER      The per-user data folder whose Presets folder to
                       write into (default: the app's, on macOS
                       ~/Library/Application Support/Photo Workflow Lab)
      --verbose        List every field and what became of it
  -h, --help           Show this help

Examples:
  pwl presets import ~/Downloads/Film --dry-run
  pwl presets import ~/Downloads/Film --group \"Film Looks\"
";

const USAGE: &str = "\
pwl: Photo Workflow Lab's command line tool.

Usage: pwl render <INPUT> -o <OUTPUT.png> [options]
       pwl export <INPUT>... -d <FOLDER> [options]
       pwl presets import <PATH> [--dry-run] [--group NAME] [--to FOLDER]
                                 [--verbose]

Commands:
  render               Render one RAW to a PNG through the app's develop
                       path
  export               Export RAWs to JPEG exactly as File > Export does
  presets import       Import PWL, Lightroom and Camera Raw develop presets,
                       as Import Presets... does

Run `pwl <command> --help` (e.g. `pwl presets --help`) for a command's
options. The app ships pwl inside its bundle, at
  Photo Workflow Lab.app/Contents/MacOS/pwl
and the app's Help > Command Line Tool... links it into ~/.local/bin.
";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("pwl: {message}\n\n{}", usage_for(&arguments));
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

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Render,
    Export,
}

struct Arguments {
    settings: DevelopSettings,
    catalog: Option<PathBuf>,
    inputs: Vec<PathBuf>,
    output: Option<PathBuf>,
    size: Option<ExportSize>,
    crop: Option<raw_loader::PixelRect>,
    orient: bool,
    scale: SourceScale,
    workers: Option<NonZeroUsize>,
    timings: bool,
    quality: u8,
    template: FilenameTemplate,
    policy: OverwritePolicy,
    metadata: MetadataMode,
    keywords: KeywordExport,
    /// `--output-sharpen`'s level, `None` for off.
    sharpen: Option<SharpenLevel>,
    sharpen_given: bool,
    /// `--output-sharpen-amount`, `-radius` and `-threshold`.
    sharpen_custom: [Option<f64>; 3],
}

impl Arguments {
    /// The export's output sharpening: the custom values over the level's.
    fn sharpening(&self) -> Result<OutputSharpening, String> {
        if self.sharpen_custom.iter().all(Option::is_none) {
            return Ok(self
                .sharpen
                .map_or(OutputSharpening::OFF, OutputSharpening::screen));
        }
        if self.sharpen_given && self.sharpen.is_none() {
            return Err(
                "--output-sharpen off cannot take --output-sharpen-amount, -radius or -threshold"
                    .to_owned(),
            );
        }
        let base = self.sharpen.unwrap_or_default().params();
        let [amount, radius, threshold] = self.sharpen_custom;
        let params = SharpenParams::from_values(
            amount.unwrap_or(f64::from(base.amount())),
            radius.unwrap_or(base.radius()),
            threshold.unwrap_or(f64::from(base.threshold())),
        )
        .ok_or_else(|| {
            "custom output sharpening needs an amount of 0-150, a radius of 0.3-2.0 and a \
             threshold of 0-20"
                .to_owned()
        })?;
        Ok(OutputSharpening::screen(SharpenLevel::Custom(params)))
    }
}

fn parse(command: Command, arguments: &[String]) -> Result<Arguments, Failure> {
    let usage = |message: String| Failure::Usage(message);
    let mut parsed = Arguments {
        settings: DevelopSettings::default(),
        catalog: None,
        inputs: Vec::new(),
        output: None,
        size: None,
        crop: None,
        orient: true,
        scale: SourceScale::Developed,
        workers: None,
        timings: false,
        quality: ExportOptions::default().quality,
        template: FilenameTemplate::default(),
        policy: OverwritePolicy::default(),
        metadata: MetadataMode::All,
        keywords: KeywordExport::default(),
        sharpen: None,
        sharpen_given: false,
        sharpen_custom: [None; 3],
    };
    let mut rest = arguments.iter();
    let mut develop_override = None;
    let (mut metadata, mut include_metadata, mut strip_gps) = (None, true, false);
    while let Some(argument) = rest.next() {
        if matches!(
            argument.as_str(),
            "--set"
                | "--preset"
                | "--process"
                | "--white-balance"
                | "--black-white"
                | "--vignette-style"
                | "--grain"
                | "--curve"
                | "--curve-splits"
                | "--grade"
                | "--lut"
                | "--lut-input"
                | "--profile"
                | "--frame"
                | "--full-frame"
                | "--straighten"
                | "--rotate"
                | "--flip"
                | "--no-lens-profile"
                | "--mask"
                | "--mask-component"
                | "--spot"
        ) {
            develop_override = Some(argument.as_str());
        }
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
        match (command, argument.as_str()) {
            (_, "--catalog") => parsed.catalog = Some(PathBuf::from(value(argument)?)),
            (Command::Render, "-o" | "--output") => {
                parsed.output = Some(PathBuf::from(value(argument)?));
            }
            (Command::Export, "-d" | "--dest") => {
                parsed.output = Some(PathBuf::from(value(argument)?));
            }
            (_, "--set") => apply_assignment(&mut parsed.settings, &value(argument)?)
                .map_err(|error| usage(error.to_string()))?,
            (_, "--preset") => apply_preset_file(&mut parsed.settings, &value(argument)?)
                .map_err(|error| usage(error.to_string()))?,
            (_, "--size") => {
                let text = value(argument)?;
                parsed.size = Some(if command == Command::Export && text == "original" {
                    ExportSize::Original
                } else {
                    ExportSize::LongEdge(positive(argument, &text)?)
                });
            }
            (_, "--process") => {
                let text = value(argument)?;
                parsed.settings.process_version = text
                    .parse::<u32>()
                    .ok()
                    .and_then(ProcessVersion::from_number)
                    .ok_or_else(|| {
                        usage(format!("--process needs a known version, got '{text}'"))
                    })?;
            }
            (_, "--workers") => {
                let text = value(argument)?;
                parsed.workers = NonZeroUsize::new(positive(argument, &text)? as usize);
            }
            (_, "--timings") => parsed.timings = true,
            (Command::Render, "--crop") => {
                parsed.crop =
                    Some(parse_crop(&value(argument)?).map_err(|error| usage(error.to_string()))?);
            }
            (_, "--white-balance") => {
                apply_white_balance(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--black-white") => {
                apply_black_white(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--vignette-style") => {
                apply_vignette_style(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--grain") => {
                apply_grain(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--curve") => {
                apply_curve(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--curve-splits") => {
                apply_curve_splits(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--grade") => {
                apply_grade(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--lut") => {
                apply_lut(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--lut-input") => {
                apply_lut_input(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--profile") => {
                apply_profile(&mut parsed.settings, &value(argument)?)
                    .map_err(|error| Failure::Usage(error.to_string()))?;
            }
            (_, "--camera-profiles") => apply_camera_profile_dirs(&value(argument)?),
            (_, "--frame") => {
                let frame = parse_frame(&value(argument)?).map_err(|e| usage(e.to_string()))?;
                parsed.settings.adjustments.geometry.crop = Some(frame);
            }
            (_, "--full-frame") => parsed.settings.adjustments.geometry.crop = Some(CropRect::FULL),
            (_, "--straighten") => {
                parsed.settings.adjustments.geometry.straighten_degrees =
                    parse_straighten(&value(argument)?).map_err(|e| usage(e.to_string()))?;
            }
            (_, "--rotate") => {
                parsed.settings.adjustments.geometry.quarter_turns =
                    parse_rotation(&value(argument)?).map_err(|e| usage(e.to_string()))?;
            }
            (_, "--flip") => parsed.settings.adjustments.geometry.flip_horizontal = true,
            (_, "--no-lens-profile") => {
                parsed.settings.adjustments.geometry.profile_corrections = false;
            }
            (_, "--mask") => {
                let mut mask = parse_mask(&value(argument)?).map_err(|e| usage(e.to_string()))?;
                let masks = &mut parsed.settings.adjustments.masks;
                if masks.len() >= image_domain::MAX_MASKS {
                    return Err(usage(format!("at most {} masks", image_domain::MAX_MASKS)));
                }
                let kind = mask.shape.kind();
                let number = masks.iter().filter(|m| m.shape.kind() == kind).count() + 1;
                mask.name = format!("{} {number}", mask.shape.label());
                masks.push(mask);
            }
            (_, "--mask-component") => {
                let component =
                    parse_mask_component(&value(argument)?).map_err(|e| usage(e.to_string()))?;
                let mask = parsed
                    .settings
                    .adjustments
                    .masks
                    .last_mut()
                    .ok_or_else(|| usage("--mask-component follows a --mask".to_owned()))?;
                if !mask.add_component(component.mode, component.shape) {
                    return Err(usage(format!(
                        "a mask has at most {} further components and one brush",
                        image_domain::MAX_PARTS
                    )));
                }
            }
            (_, "--spot") => {
                let spot = parse_spot(&value(argument)?).map_err(|e| usage(e.to_string()))?;
                if parsed.settings.adjustments.spots.len() >= image_domain::MAX_SPOTS {
                    return Err(usage(format!("at most {} spots", image_domain::MAX_SPOTS)));
                }
                parsed.settings.adjustments.spots.push(spot);
            }
            (Command::Render, "--no-orient") => parsed.orient = false,
            (Command::Render, "--binned") => parsed.scale = SourceScale::Binned,
            (Command::Export, "--quality") => {
                let text = value(argument)?;
                parsed.quality = text
                    .parse::<u8>()
                    .ok()
                    .filter(|quality| (1..=100).contains(quality))
                    .ok_or_else(|| usage(format!("--quality needs 1 to 100, got '{text}'")))?;
            }
            (Command::Export, "--name") => {
                parsed.template = FilenameTemplate::new(&value(argument)?)
                    .map_err(|error| usage(format!("--name: {error}")))?;
            }
            (Command::Export, "--overwrite") => {
                let text = value(argument)?;
                parsed.policy = OverwritePolicy::parse(&text).ok_or_else(|| {
                    usage(format!(
                        "--overwrite needs skip, number or overwrite, got '{text}'"
                    ))
                })?;
            }
            (Command::Export, "--metadata") => {
                let text = value(argument)?;
                metadata = Some(
                    MetadataMode::parse(&text)
                        .ok_or_else(|| usage(format!("unknown --metadata mode '{text}'")))?,
                );
            }
            (Command::Export, "--no-metadata") => include_metadata = false,
            (Command::Export, "--strip-gps") => strip_gps = true,
            (Command::Export, "--keywords") => {
                let text = value(argument)?;
                parsed.keywords = KeywordExport::parse(&text).ok_or_else(|| {
                    usage(format!(
                        "--keywords needs hierarchy or leaves, got '{text}'"
                    ))
                })?;
            }
            (Command::Export, "--output-sharpen") => {
                let text = value(argument)?;
                parsed.sharpen_given = true;
                parsed.sharpen = match text.as_str() {
                    "off" => None,
                    name => Some(SharpenLevel::preset(name).ok_or_else(|| {
                        usage(format!(
                            "--output-sharpen needs off, low, standard or high, got '{text}'"
                        ))
                    })?),
                };
            }
            (
                Command::Export,
                flag @ ("--output-sharpen-amount"
                | "--output-sharpen-radius"
                | "--output-sharpen-threshold"),
            ) => {
                let text = value(argument)?;
                let (slot, range) = match flag {
                    "--output-sharpen-amount" => (0, "0 to 150"),
                    "--output-sharpen-radius" => (1, "0.3 to 2.0"),
                    _ => (2, "0 to 20"),
                };
                let number = text
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .ok_or_else(|| usage(format!("{flag} needs {range}, got '{text}'")))?;
                parsed.sharpen_custom[slot] = Some(number);
            }
            (_, flag) if flag.starts_with('-') => {
                return Err(usage(format!("unknown option '{flag}'")));
            }
            (Command::Render, path) if !parsed.inputs.is_empty() => {
                return Err(usage(format!("unexpected argument '{path}'")));
            }
            (_, path) => parsed.inputs.push(PathBuf::from(path)),
        }
    }
    parsed.metadata =
        metadata.unwrap_or_else(|| MetadataMode::from_legacy(include_metadata, strip_gps));
    if parsed.inputs.is_empty() {
        return Err(usage("missing INPUT".into()));
    }
    if parsed.catalog.is_some()
        && let Some(flag) = develop_override
    {
        return Err(usage(format!("--catalog cannot be combined with {flag}")));
    }
    parsed.sharpening().map_err(usage)?;
    if parsed.output.is_none() {
        return Err(usage(match command {
            Command::Render => "missing -o OUTPUT.png".into(),
            Command::Export => "missing -d FOLDER".into(),
        }));
    }
    Ok(parsed)
}

/// The help for the command `arguments` name: the overview without one.
/// The accepted RAW formats come from `raw-loader`'s list (#275).
fn usage_for(arguments: &[String]) -> String {
    match arguments.first().map(String::as_str) {
        Some("render" | "export") => RENDER_USAGE.replace(
            "{formats}",
            &wrap(&raw_loader::formats::extension_list(), 78),
        ),
        Some("presets") => PRESETS_USAGE.to_owned(),
        _ => USAGE.to_owned(),
    }
}

/// `text` broken at spaces into lines of at most `width` characters.
fn wrap(text: &str, width: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if line.len() + 1 + word.len() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines.join("\n")
}

fn run(arguments: &[String]) -> Result<(), Failure> {
    if arguments.is_empty() || arguments.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{}", usage_for(arguments));
        return Ok(());
    }
    let command = match arguments[0].as_str() {
        "render" => Command::Render,
        "export" => Command::Export,
        "presets" => return presets(&arguments[1..]),
        other => {
            return Err(Failure::Usage(format!(
                "unknown command '{other}'; expected 'render', 'export' or 'presets'"
            )));
        }
    };
    let mut parsed = parse(command, &arguments[1..])?;
    let catalog = parsed
        .catalog
        .as_deref()
        .map(catalog_sqlite::EditCatalog::open_read_only)
        .transpose()
        .map_err(|error| Failure::Render(format!("cannot read the catalog: {error}")))?;
    match command {
        Command::Render => {
            if let Some(catalog) = &catalog {
                parsed.settings = catalog_look(catalog, &parsed.inputs[0])?.1;
            }
            let edits = parsed
                .settings
                .to_edit_parameters()
                .map_err(|error| Failure::Usage(error.to_string()))?;
            render_png(&parsed, edits)
        }
        Command::Export => export_jpegs(&parsed, catalog.as_ref()),
    }
}

fn catalog_look(
    catalog: &catalog_sqlite::EditCatalog,
    source: &std::path::Path,
) -> Result<(String, DevelopSettings), Failure> {
    let failed = |error| Failure::Render(format!("{}: {error}", source.display()));
    let photo = catalog
        .find_source(source)
        .map_err(|error| failed(error.to_string()))?
        .ok_or_else(|| failed("not in the catalog".to_owned()))?;
    let version = catalog
        .current_version(&photo)
        .map_err(|error| failed(error.to_string()))?;
    let document = catalog
        .load_version(&version.id)
        .map_err(|error| failed(error.to_string()))?;
    Ok((version.name, document.committed().clone()))
}

/// `pwl presets import <PATH> [--dry-run] [--group NAME] [--to FOLDER]
/// [--verbose]`.
fn presets(arguments: &[String]) -> Result<(), Failure> {
    let usage = |message: &str| Failure::Usage(message.to_owned());
    let mut rest = arguments.iter();
    match rest.next().map(String::as_str) {
        Some("import") => {}
        Some(other) => return Err(usage(&format!("unknown presets command '{other}'"))),
        None => return Err(usage("presets needs a command: import")),
    }
    let (mut path, mut group, mut root) = (None, None, None);
    let (mut dry_run, mut verbose) = (false, false);
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| {
            rest.next()
                .cloned()
                .ok_or_else(|| usage(&format!("{name} needs a value")))
        };
        match argument.as_str() {
            "--dry-run" => dry_run = true,
            "--verbose" => verbose = true,
            "--group" => {
                let name = value(argument)?;
                if name.trim().is_empty() {
                    return Err(usage("--group needs a name"));
                }
                group = Some(name);
            }
            "--to" => root = Some(PathBuf::from(value(argument)?)),
            flag if flag.starts_with('-') => {
                return Err(usage(&format!("unknown option '{flag}'")));
            }
            _ if path.is_some() => {
                return Err(usage(&format!("unexpected argument '{argument}'")));
            }
            _ => path = Some(PathBuf::from(argument)),
        }
    }
    let path = path.ok_or_else(|| usage("missing PATH"))?;
    let root = root
        .or_else(develop_settings::presets::user_data_dir)
        .ok_or_else(|| Failure::Render("no per-user data folder; pass --to".to_owned()))?;
    let store = develop_settings::presets::PresetStore::in_dir(&root);
    let plan = preset_import::plan(&path, &store, group.as_deref()).map_err(Failure::Render)?;
    print!("{}", preset_import::report(&plan, verbose));
    if dry_run {
        println!("dry run: nothing written");
        return Ok(());
    }
    let (written, failed) = preset_import::apply(&plan, &store);
    println!(
        "wrote {} preset{} to {}",
        written.len(),
        if written.len() == 1 { "" } else { "s" },
        store.presets_dir().display()
    );
    match failed {
        Some(error) => Err(Failure::Render(error)),
        None => Ok(()),
    }
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn render_png(parsed: &Arguments, edits: EditParameters) -> Result<(), Failure> {
    let request = RenderRequest {
        edits,
        long_edge: parsed.size.and_then(ExportSize::long_edge),
        crop: parsed.crop,
        apply_orientation: parsed.orient,
    };
    let control = RenderControl {
        workers: parsed.workers,
        ..RenderControl::default()
    };
    let (input, output) = (&parsed.inputs[0], parsed.output.clone().unwrap_or_default());
    let rendered = render_scaled_with(input, &request, parsed.scale, &control)
        .map_err(|error| Failure::Render(error.to_string()))?;
    let started = Instant::now();
    write_png(&output, &rendered).map_err(|error| Failure::Render(error.to_string()))?;
    let encode = started.elapsed();
    let camera = camera_profiles::camera_model(&rendered.make, &rendered.model);
    if let Some(warning) = profile_warning(&edits, &camera) {
        eprintln!("pwl: warning: {warning}");
    }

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
            "decode_ms={:.1} develop_ms={:.1} display_cpu_ms={:.1} encode_ms={:.1} source_factor={}",
            milliseconds(t.decode),
            milliseconds(t.develop),
            milliseconds(t.display),
            milliseconds(encode),
            rendered.source_factor,
        );
    }
    Ok(())
}

fn export_jpegs(
    parsed: &Arguments,
    catalog: Option<&catalog_sqlite::EditCatalog>,
) -> Result<(), Failure> {
    let batch = ExportBatch {
        jobs: parsed
            .inputs
            .iter()
            .map(|source| {
                let (version, settings) = match catalog {
                    Some(catalog) => {
                        let (name, settings) = catalog_look(catalog, source)?;
                        (Some(name), settings)
                    }
                    None => (None, parsed.settings.clone()),
                };
                let edits = settings
                    .to_edit_parameters()
                    .map_err(|error| Failure::Usage(error.to_string()))?;
                Ok(ExportJob {
                    source: source.clone(),
                    edits,
                    descriptive: None,
                    culling: None,
                    keywords: None,
                    naming: None,
                    version,
                })
            })
            .collect::<Result<_, Failure>>()?,
        options: ExportOptions {
            size: parsed.size.unwrap_or_default(),
            quality: parsed.quality,
            metadata: parsed.metadata,
            keywords: parsed.keywords,
            sharpening: parsed.sharpening().map_err(Failure::Usage)?,
        },
        folder: parsed.output.clone().unwrap_or_default(),
        template: parsed.template.clone(),
        profile: String::new(),
        policy: parsed.policy,
        workers: parsed.workers,
        worker_start: None,
    };
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let summary = run_batch(&batch, &cancel, |progress| {
        let Some(outcome) = &progress.outcome else {
            return;
        };
        match outcome {
            ExportOutcome::Written(path) => {
                println!("written {}", path.display());
                if let Some(warning) = progress.exported.as_ref().and_then(|exported| {
                    profile_warning(&batch.jobs[progress.index].edits, &exported.camera)
                }) {
                    eprintln!("pwl: warning: {}: {warning}", progress.source.display());
                }
            }
            ExportOutcome::Skipped(path) => println!("skipped {} (exists)", path.display()),
            ExportOutcome::Failed(message) => {
                eprintln!("pwl: {}: {message}", progress.source.display());
            }
        }
        if let (true, Some(exported)) = (parsed.timings, &progress.exported) {
            let t = exported.render;
            eprintln!(
                "{} output={}x{} bytes={} decode_ms={:.1} develop_ms={:.1} sharpen_ms={:.1} \
                 encode_ms={:.1}",
                progress.source.display(),
                exported.width,
                exported.height,
                exported.bytes,
                milliseconds(t.decode),
                milliseconds(t.develop),
                milliseconds(exported.sharpen),
                milliseconds(exported.encode),
            );
        }
    });
    if parsed.timings {
        eprintln!(
            "photos={} written={} skipped={} failed={} total_ms={:.1}",
            batch.jobs.len(),
            summary.written(),
            summary.skipped(),
            summary.failed(),
            milliseconds(started.elapsed()),
        );
    }
    if summary.failed() > 0 {
        return Err(Failure::Render(format!(
            "{} of {} exports failed",
            summary.failed(),
            batch.jobs.len()
        )));
    }
    Ok(())
}
