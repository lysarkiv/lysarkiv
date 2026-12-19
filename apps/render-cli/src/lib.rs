//! `pwl render` and `pwl export`: headless front ends of [`render_core`].
//!
//! The render itself (strip develop, scene-linear fit, EXIF orientation and
//! the shared final pass) lives in `crates/render-core`, so the CLI, the
//! desktop and the tests all produce the same pixels for the same
//! settings and size. This crate adds argument parsing and PNG output.

use std::fmt;
use std::path::Path;

use develop_settings::{
    BlackWhiteAdjustments, BlackWhiteFilter, CONTROLS, ControlId, CropRect, CurveChannel,
    DevelopSettings, Geometry, LutAdjustments, LutInput, ProfileAdjustments, Section,
    SettingsError, WhiteBalanceMode, control, luts,
};
use image_domain::MAX_CURVE_POINTS;
use raw_loader::PixelRect;

pub use render_core::export;
pub use render_core::{
    EditParameters, RenderControl, RenderError, RenderRequest, Rendered, SourceScale, Timings,
    fit_dimensions, render, render_scaled_with, render_with,
};

/// Writes an 8-bit sRGB PNG.
pub fn write_png(path: &Path, rendered: &Rendered) -> Result<(), CliError> {
    let file = std::fs::File::create(path).map_err(|source| CliError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        rendered.dimensions.width(),
        rendered.dimensions.height(),
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rendered.rgb)?;
    writer.finish()?;
    Ok(())
}

/// Applies the preset file at `path` to `settings` as the app's Apply
/// Preset does at 100 %: a PWL preset, or a Lightroom or Camera Raw
/// develop preset converted as Import Presets… converts it (#175). The
/// format is read from the file's content, not its extension (#255). Only
/// the values the preset holds change.
pub fn apply_preset_file(settings: &mut DevelopSettings, path: &str) -> Result<(), CliError> {
    let failed = |reason: String| CliError::Preset {
        path: path.to_owned(),
        reason,
    };
    let file = Path::new(path);
    let fallback = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Preset");
    let (_, conversion) = preset_import::read_preset(file, fallback).map_err(failed)?;
    settings.adjustments = conversion.preset.apply_to(&settings.adjustments);
    Ok(())
}

/// Applies one `KEY=VALUE` develop-control override. `KEY` is a registry id
/// such as `light.exposure`, or its last segment (`exposure`). Values outside
/// the control's range are rejected rather than clamped.
pub fn apply_assignment(settings: &mut DevelopSettings, assignment: &str) -> Result<(), CliError> {
    let Some((key, value)) = assignment.split_once('=') else {
        return Err(CliError::InvalidAssignment(assignment.to_string()));
    };
    let key = key.trim();
    let control = CONTROLS
        .iter()
        .find(|control| {
            let id = control.id.as_str();
            id == key || id.rsplit('.').next() == Some(key)
        })
        .ok_or_else(|| CliError::UnknownControl(key.to_string()))?;
    let value: f32 = value
        .trim()
        .parse()
        .map_err(|_| CliError::InvalidAssignment(assignment.to_string()))?;
    if !value.is_finite() || value < control.minimum || value > control.maximum {
        return Err(CliError::OutOfRange {
            control: control.id.as_str(),
            value,
            minimum: control.minimum,
            maximum: control.maximum,
        });
    }
    if control.section == Section::Lut && settings.adjustments.lut.id.is_none() {
        return Err(CliError::NeedsLut(control.id.as_str()));
    }
    control.set(&mut settings.adjustments, value)?;
    Ok(())
}

/// Applies the `.cube` 3D LUT at `path` (#81), read but not imported:
/// named after the file, its input guessed from the name (`--lut-input`
/// changes it), at full strength (`--set lut.strength=…` weakens it).
/// `off` removes the LUT.
pub fn apply_lut(settings: &mut DevelopSettings, path: &str) -> Result<(), CliError> {
    if path == "off" {
        settings.adjustments.lut = LutAdjustments::default();
        return Ok(());
    }
    let path = Path::new(path);
    let (id, _) = luts::load_file(path).map_err(|error| CliError::Lut {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let input = LutInput::guess(&name);
    settings.adjustments.lut = LutAdjustments::with_lut(id, name, input);
    Ok(())
}

/// Chooses the camera profile (#254): `off` or `none` for none, PWL's own
/// colour even for a DNG that embeds a profile, `embedded` for the profile
/// a DNG embeds (#293), a `.dcp` file's path (read, never copied; it
/// renders photos of the camera it is for, recorded by name and SHA-256),
/// or a profile's name ("Adobe Standard"), which each photo finds for its
/// own camera in the camera profile folders.
pub fn apply_profile(settings: &mut DevelopSettings, choice: &str) -> Result<(), CliError> {
    let choice = choice.trim();
    match choice {
        "off" | "none" => {
            settings.adjustments.profile = ProfileAdjustments::none();
            return Ok(());
        }
        "embedded" => {
            settings.adjustments.profile = ProfileAdjustments::embedded();
            return Ok(());
        }
        _ => {}
    }
    let path = Path::new(choice);
    let is_file = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dcp"));
    if is_file {
        let (hash, profile) = camera_profiles::load(path).map_err(|error| CliError::Profile {
            what: path.display().to_string(),
            reason: error.to_string(),
        })?;
        // A file without a ProfileName is named by its file name, as the
        // camera profile folders name it.
        let name = match profile.0.name() {
            "" => path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            name => name.to_owned(),
        };
        settings.adjustments.profile = ProfileAdjustments::from_file(&name, &hash);
    } else if choice.is_empty() {
        return Err(CliError::Profile {
            what: String::new(),
            reason: "no profile named".to_owned(),
        });
    } else {
        settings.adjustments.profile = ProfileAdjustments::named(choice);
    }
    Ok(())
}

/// The warning for a photo of `camera` whose chosen camera profile (#254)
/// it has none of, so it rendered without one; `None` otherwise.
pub fn profile_warning(edits: &image_domain::EditParameters, camera: &str) -> Option<String> {
    let choice = edits.profile?;
    camera_profiles::resolve(choice, camera).is_none().then(|| {
        format!(
            "no camera profile “{}” for the {camera}; rendered without it",
            choice.name()
        )
    })
}

/// Searches the colon-separated folders `dirs` for camera profiles
/// instead of the defaults (#254).
pub fn apply_camera_profile_dirs(dirs: &str) {
    camera_profiles::set_dirs(std::env::split_paths(dirs).collect());
}

/// Sets what the LUT expects (#81): `display`, `f_log` or `f_log2`.
pub fn apply_lut_input(settings: &mut DevelopSettings, name: &str) -> Result<(), CliError> {
    let input = LutInput::from_id(name.trim())
        .ok_or_else(|| CliError::UnknownLutInput(name.to_string()))?;
    if settings.adjustments.lut.id.is_none() {
        return Err(CliError::NeedsLut("--lut-input"));
    }
    settings.adjustments.lut.input = input;
    Ok(())
}

/// Parses `X,Y,W,H`.
pub fn parse_crop(text: &str) -> Result<PixelRect, CliError> {
    let values: Vec<u32> = text
        .split(',')
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .map_err(|_| CliError::InvalidCropSyntax(text.to_string()))?;
    match values[..] {
        [x, y, width, height] if width > 0 && height > 0 => Ok(PixelRect::new(x, y, width, height)),
        _ => Err(CliError::InvalidCropSyntax(text.to_string())),
    }
}

/// Parses `--frame X,Y,W,H`: a crop normalised to the oriented frame (the
/// stored settings crop, #61), inside `0..=1`.
pub fn parse_frame(text: &str) -> Result<CropRect, CliError> {
    let invalid = || {
        CliError::InvalidGeometry(format!(
            "expected --frame X,Y,W,H as fractions of the oriented frame with W,H > 0 and X+W, Y+H <= 1, got '{text}'"
        ))
    };
    let values: Vec<f32> = text
        .split(',')
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .map_err(|_| invalid())?;
    let [x, y, width, height] = values[..] else {
        return Err(invalid());
    };
    let crop = CropRect::new(x, y, width, height);
    let inside = x >= 0.0 && y >= 0.0 && x + width <= 1.0 + 1e-6 && y + height <= 1.0 + 1e-6;
    if inside && crop.is_valid() {
        Ok(crop)
    } else {
        Err(invalid())
    }
}

/// Parses `--spot MODE,X,Y,R,SX,SY[,FEATHER[,OPACITY]]` (#131): `heal` or
/// `clone`, the centre and source as fractions of the stored (sensor)
/// frame, the radius as a fraction of its long side.
pub fn parse_spot(text: &str) -> Result<image_domain::Spot, CliError> {
    let invalid = || {
        CliError::InvalidSpot(format!(
            "expected --spot heal|clone,X,Y,R,SX,SY[,FEATHER[,OPACITY]] with X, Y, SX, SY, \
             FEATHER and OPACITY in 0..1 and R in {}..{}, got '{text}'",
            image_domain::MIN_SPOT_RADIUS,
            image_domain::MAX_SPOT_RADIUS
        ))
    };
    let mut parts = text.split(',').map(str::trim);
    let mode = parts
        .next()
        .and_then(image_domain::SpotMode::from_id)
        .ok_or_else(invalid)?;
    let values: Vec<f32> = parts
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| invalid())?;
    let (&[x, y, radius, source_x, source_y], rest) =
        values.split_first_chunk::<5>().ok_or_else(invalid)?;
    let spot = image_domain::Spot {
        mode,
        x,
        y,
        source_x,
        source_y,
        radius,
        feather: rest
            .first()
            .copied()
            .unwrap_or(image_domain::DEFAULT_SPOT_FEATHER),
        opacity: rest.get(1).copied().unwrap_or(1.0),
    };
    if rest.len() <= 2 && spot.is_valid() {
        Ok(spot)
    } else {
        Err(invalid())
    }
}

/// Parses `--mask KIND,…[,KEY=VALUE…][,invert]` (#198): `linear,X0,Y0,X1,Y1`
/// (the full effect at the first point, none at the second),
/// `radial,CX,CY,RX,RY` (the radii per axis), `brush,X0,Y0,X1,Y1,…`
/// (one brush stroke through the points), `luminance,LOW,HIGH` (L*,
/// `0..=100`) or `colour,HUE,SATURATION,RANGE` (degrees, then `0..=100`);
/// points as fractions of the as-shot frame (after the EXIF orientation,
/// before `--rotate` and `--flip`), radii of its long side. Keys are the
/// mask's edits (`exposure`, `contrast`, `highlights`, `shadows`,
/// `temperature`, `tint`, `saturation`, `texture`, `clarity`), its
/// `amount`, and the shape's options ([`parse_mask_component`]).
pub fn parse_mask(text: &str) -> Result<develop_settings::Mask, CliError> {
    use develop_settings::Mask;
    let invalid = |detail: &str| {
        CliError::InvalidMask(format!(
            "expected --mask linear,X0,Y0,X1,Y1, radial,CX,CY,RX,RY, brush,X0,Y0,X1,Y1,…, \
             luminance,LOW,HIGH or colour,HUE,SATURATION,RANGE, then KEY=VALUE options \
             (exposure, contrast, highlights, shadows, temperature, tint, saturation, \
             texture, clarity, amount; angle, feather, roundness for radial; radius, \
             feather, flow for brush; feather for luminance and colour) or invert; \
             {detail} in '{text}'"
        ))
    };
    let (shape, options) = parse_shape(text, &invalid)?;
    let mut mask = Mask::new(shape.label(), shape);
    for (key, value) in options {
        if key == "invert" {
            mask.invert = true;
            continue;
        }
        let control = develop_settings::mask_control(&format!("mask.{key}"))
            .ok_or_else(|| invalid(&format!("'{key}' is not an option of this kind")))?;
        let value = in_range(value, control.minimum, control.maximum)?;
        control.store(&mut mask, value);
    }
    Ok(mask)
}

/// Parses `--mask-component MODE,KIND,…[,KEY=VALUE…]` (#198, step 6): a
/// further component of the mask before it, `add`, `subtract` or
/// `intersect`, of any `--mask` kind. Its options are the shape's: for a
/// radial `angle`, `feather` and `roundness`, for a brush `radius`,
/// `feather` and `flow`, for a luminance or colour range `feather`.
pub fn parse_mask_component(text: &str) -> Result<develop_settings::MaskComponent, CliError> {
    let invalid = |detail: &str| {
        CliError::InvalidMask(format!(
            "expected --mask-component add|subtract|intersect,KIND,… with a --mask KIND \
             and its shape's KEY=VALUE options; {detail} in '{text}'"
        ))
    };
    let (mode, rest) = text.split_once(',').unwrap_or((text, ""));
    let mode = develop_settings::MaskMode::of_name(mode.trim())
        .ok_or_else(|| invalid("the mode is add, subtract or intersect"))?;
    let (shape, options) = parse_shape(rest, &invalid)?;
    if let Some((key, _)) = options.first() {
        return Err(invalid(&format!("'{key}' is not an option of this kind")));
    }
    Ok(develop_settings::MaskComponent { mode, shape })
}

fn in_range(value: f32, minimum: f32, maximum: f32) -> Result<f32, CliError> {
    if (minimum..=maximum).contains(&value) {
        Ok(value)
    } else {
        Err(CliError::OutOfRange {
            control: "mask option",
            value,
            minimum,
            maximum,
        })
    }
}

/// A parsed mask shape and the options it left over.
type ParsedShape<'a> = (develop_settings::MaskShape, Vec<(&'a str, f32)>);

/// A mask shape `KIND,…[,KEY=VALUE…][,invert]` with its own options
/// applied, and the options left over (`invert` as `("invert", 0)`).
fn parse_shape<'a>(
    text: &'a str,
    invalid: &dyn Fn(&str) -> CliError,
) -> Result<ParsedShape<'a>, CliError> {
    use develop_settings::{MaskPoint, MaskShape};
    let mut parts = text.split(',').map(str::trim);
    let kind = parts.next().unwrap_or_default();
    let parts: Vec<&str> = parts.collect();
    let positional = parts
        .iter()
        .take_while(|part| !part.contains('=') && **part != "invert");
    let numbers: Vec<f32> = positional
        .map(|part| part.parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| invalid("a number is not one"))?;
    let mut shape = match (kind, numbers.as_slice()) {
        ("linear", &[x0, y0, x1, y1]) => MaskShape::Linear {
            start: MaskPoint::new(x0, y0),
            end: MaskPoint::new(x1, y1),
        },
        ("radial", &[cx, cy, rx, ry]) => MaskShape::Radial {
            centre: MaskPoint::new(cx, cy),
            radius: MaskPoint::new(rx, ry),
            angle: 0.0,
            feather: MaskShape::DEFAULT_FEATHER,
            roundness: MaskShape::DEFAULT_ROUNDNESS,
        },
        ("brush", points) if !points.is_empty() && points.len() % 2 == 0 => MaskShape::BRUSH,
        ("luminance", &[low, high]) => MaskShape::Luminance {
            low: in_range(low, 0.0, 100.0)?,
            high: in_range(high, 0.0, 100.0)?,
            feather: MaskShape::LUMINANCE.number("feather").unwrap_or_default(),
        },
        ("colour", &[hue, saturation, range]) => MaskShape::Colour {
            hue: in_range(hue, 0.0, 360.0)?.rem_euclid(360.0),
            saturation: in_range(saturation, 0.0, 100.0)?,
            range: in_range(range, 0.0, 100.0)?,
            feather: MaskShape::COLOUR.number("feather").unwrap_or_default(),
        },
        ("linear" | "radial", _) => return Err(invalid("four numbers are needed")),
        ("brush", _) => return Err(invalid("a brush stroke needs x,y pairs")),
        ("luminance", _) => return Err(invalid("a luminance range needs LOW,HIGH")),
        ("colour", _) => return Err(invalid("a colour range needs HUE,SATURATION,RANGE")),
        _ => {
            return Err(invalid(
                "the kind is linear, radial, brush, luminance or colour",
            ));
        }
    };
    let mut stroke = image_domain::BrushStroke {
        points: numbers
            .chunks_exact(2)
            .map(|pair| image_domain::BrushStroke::grid(pair[0], pair[1]))
            .collect(),
        radius: image_domain::BrushStroke::DEFAULT_RADIUS,
        feather: image_domain::BrushStroke::DEFAULT_FEATHER,
        flow: image_domain::BrushStroke::DEFAULT_FLOW,
        erase: false,
    };
    if matches!(shape, MaskShape::Brush { .. })
        && numbers.iter().any(|value| !(0.0..=1.0).contains(value))
    {
        return Err(invalid("a brush's points lie within 0..1"));
    }
    // The options a shape takes by name; a range's positional numbers
    // (and a colour range's saturation, also an edit) are not among them.
    let named: &[&str] = match shape {
        MaskShape::Radial { .. } => &["angle", "feather", "roundness"],
        MaskShape::Luminance { .. } | MaskShape::Colour { .. } => &["feather"],
        _ => &[],
    };
    let mut rest = Vec::new();
    for part in &parts[numbers.len()..] {
        if *part == "invert" {
            rest.push(("invert", 0.0));
            continue;
        }
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| invalid("options are KEY=VALUE"))?;
        let value: f32 = value
            .trim()
            .parse()
            .ok()
            .filter(|value: &f32| value.is_finite())
            .ok_or_else(|| invalid("a value is not a number"))?;
        let key = key.trim();
        if named.contains(&key) {
            let (_, minimum, maximum) = MaskShape::NUMBERS
                .into_iter()
                .find(|(name, ..)| *name == key)
                .unwrap_or((key, 0.0, 100.0));
            let value = in_range(value, minimum, maximum)?;
            shape = shape
                .with_number(key, value)
                .ok_or_else(|| invalid(&format!("'{key}' is not an option of this kind")))?;
            continue;
        }
        match (&shape, key) {
            (MaskShape::Brush { .. }, "radius") => {
                stroke.radius = in_range(
                    value,
                    image_domain::MIN_BRUSH_RADIUS,
                    image_domain::MAX_BRUSH_RADIUS,
                )?;
            }
            (MaskShape::Brush { .. }, "feather") => stroke.feather = in_range(value, 0.0, 100.0)?,
            (MaskShape::Brush { .. }, "flow") => stroke.flow = in_range(value, 0.0, 100.0)?,
            _ => rest.push((key, value)),
        }
    }
    if let MaskShape::Brush { strokes } = &mut shape {
        *strokes = image_domain::BrushStrokes::new([stroke]);
    }
    if shape.sanitized() != shape {
        return Err(invalid(&format!(
            "points lie within {}..{} and radii within {}..{}",
            -develop_settings::MASK_POINT_REACH,
            1.0 + develop_settings::MASK_POINT_REACH,
            develop_settings::MIN_MASK_RADIUS,
            develop_settings::MAX_MASK_RADIUS,
        )));
    }
    Ok((shape, rest))
}

/// Parses `--straighten DEGREES` (clockwise, within ±45).
pub fn parse_straighten(text: &str) -> Result<f32, CliError> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|degrees| degrees.abs() <= Geometry::MAX_STRAIGHTEN)
        .ok_or_else(|| {
            CliError::InvalidGeometry(format!(
                "expected --straighten DEGREES within ±{}, got '{text}'",
                Geometry::MAX_STRAIGHTEN
            ))
        })
}

/// Parses `--rotate 0|90|180|270` (clockwise) into quarter turns.
pub fn parse_rotation(text: &str) -> Result<u8, CliError> {
    match text.trim() {
        "0" => Ok(0),
        "90" => Ok(1),
        "180" => Ok(2),
        "270" => Ok(3),
        _ => Err(CliError::InvalidGeometry(format!(
            "expected --rotate 0, 90, 180 or 270, got '{text}'"
        ))),
    }
}

/// Sets the white balance mode by name (`as_shot`, `auto`, `daylight`,
/// `cloudy`, `shade`, `tungsten`, `fluorescent`, `flash` or `custom`). A
/// later `--set temperature=…` or `tint=…` makes it Custom.
pub fn apply_white_balance(settings: &mut DevelopSettings, name: &str) -> Result<(), CliError> {
    let wanted = name.trim().to_lowercase();
    let mode = WhiteBalanceMode::ALL
        .into_iter()
        .find(|&mode| white_balance_name(mode) == wanted)
        .ok_or_else(|| CliError::UnknownWhiteBalance(name.to_string()))?;
    settings.adjustments.white_balance = settings.adjustments.white_balance.with_mode(mode);
    Ok(())
}

/// Converts to black & white with a filter preset's mix (`neutral`, `red`,
/// `orange`, `yellow`, `green` or `blue`), or `off` for colour (#130). A
/// later `--set red=…` (or `black_white.red=…`, and the other hues) adjusts
/// the mix.
pub fn apply_black_white(settings: &mut DevelopSettings, name: &str) -> Result<(), CliError> {
    let wanted = name.trim().to_lowercase();
    settings.adjustments.black_white = if wanted == "off" {
        BlackWhiteAdjustments::default()
    } else {
        BlackWhiteAdjustments::with_filter(
            BlackWhiteFilter::from_id(&wanted)
                .ok_or_else(|| CliError::UnknownBlackWhite(name.to_string()))?,
        )
    };
    Ok(())
}

/// Sets the post-crop vignette's style (#197): `exposure` (the default, an
/// exposure offset in the scene) or `paint` (#189's display-referred
/// vignette). `--set effects.vignette=…` sets its amount.
pub fn apply_vignette_style(settings: &mut DevelopSettings, name: &str) -> Result<(), CliError> {
    settings.adjustments.effects.vignette_style =
        image_domain::VignetteStyle::from_name(&name.trim().to_lowercase())
            .ok_or_else(|| CliError::UnknownVignetteStyle(name.to_string()))?;
    Ok(())
}

/// Sets film grain (#265) from `AMOUNT[,SIZE[,ROUGHNESS]]`, each `0..=100`
/// as in Lightroom; Size and Roughness keep their values (25 and 50 by
/// default) when left out. `0` turns the grain off.
pub fn apply_grain(settings: &mut DevelopSettings, text: &str) -> Result<(), CliError> {
    let invalid = || {
        CliError::InvalidGrain(format!(
            "expected --grain AMOUNT[,SIZE[,ROUGHNESS]], each 0..100, got '{text}'"
        ))
    };
    let values: Vec<f32> = text
        .split(',')
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .map_err(|_| invalid())?;
    if values.is_empty() || values.len() > 3 {
        return Err(invalid());
    }
    for (id, value) in [
        ControlId::GRAIN_AMOUNT,
        ControlId::GRAIN_SIZE,
        ControlId::GRAIN_ROUGHNESS,
    ]
    .into_iter()
    .zip(values)
    {
        let spec = control(id.as_str()).ok_or_else(invalid)?;
        if !(spec.minimum..=spec.maximum).contains(&value) {
            return Err(invalid());
        }
        spec.set(&mut settings.adjustments, value)?;
    }
    Ok(())
}

/// Sets a Tone Curve point curve (#248) from `CHANNEL=X:Y,X:Y,…`:
/// `CHANNEL` is `rgb` (the master curve), `red`, `green` or `blue`, and
/// each point an input and output in `0..=255`, as Lightroom shows them.
/// `CHANNEL=off` straightens it again.
pub fn apply_curve(settings: &mut DevelopSettings, text: &str) -> Result<(), CliError> {
    let invalid = || {
        CliError::InvalidCurve(format!(
            "expected --curve CHANNEL=X:Y,X:Y,… (2 to {MAX_CURVE_POINTS} points) with CHANNEL rgb, red, green or blue and X, Y in 0..255, got '{text}'"
        ))
    };
    let (channel, points) = text.split_once('=').ok_or_else(invalid)?;
    let channel = CurveChannel::from_id(channel.trim())
        .filter(|channel| *channel != CurveChannel::Parametric)
        .ok_or_else(invalid)?;
    let points = develop_settings::parse_curve_points(points).ok_or_else(invalid)?;
    settings
        .adjustments
        .tone_curve
        .set_points(channel, &points)?;
    Ok(())
}

/// Sets the parametric Tone Curve's splits (#248) from `S,M,H` in percent
/// (Lightroom's 25,50,75 by default), each at least 5 apart.
pub fn apply_curve_splits(settings: &mut DevelopSettings, text: &str) -> Result<(), CliError> {
    let invalid = || {
        CliError::InvalidCurve(format!(
            "expected --curve-splits S,M,H in percent, increasing, 5..95 and at least 5 apart, got '{text}'"
        ))
    };
    let values: Vec<f32> = text
        .split(',')
        .map(|part| part.trim().parse())
        .collect::<Result<_, _>>()
        .map_err(|_| invalid())?;
    let [shadow, midtone, highlight] = values[..] else {
        return Err(invalid());
    };
    let gap = image_domain::ParametricCurve::SPLIT_GAP;
    if !(image_domain::ParametricCurve::SPLIT_MIN <= shadow
        && shadow + gap <= midtone
        && midtone + gap <= highlight
        && highlight <= image_domain::ParametricCurve::SPLIT_MAX)
    {
        return Err(invalid());
    }
    settings
        .adjustments
        .tone_curve
        .set_splits([shadow, midtone, highlight]);
    Ok(())
}

/// Sets one Colour Grading range (#267) from `RANGE=HUE,SAT[,LUM]`:
/// `shadows`, `midtones`, `highlights` or `global`, the hue in degrees
/// (0..360), the saturation (0..100) and the luminance (-100..100, 0 when
/// left out). Blending and Balance are `--set color_grading.blending` and
/// `balance`.
pub fn apply_grade(settings: &mut DevelopSettings, text: &str) -> Result<(), CliError> {
    let invalid = || {
        CliError::InvalidGrade(format!(
            "expected --grade RANGE=HUE,SAT[,LUM] with RANGE shadows, midtones, highlights or \
             global, got '{text}'"
        ))
    };
    let (range, values) = text.split_once('=').ok_or_else(invalid)?;
    let prefix = match range.trim() {
        "shadows" => "shadow",
        "midtones" => "midtone",
        "highlights" => "highlight",
        "global" => "global",
        _ => return Err(invalid()),
    };
    let values: Vec<&str> = values.split(',').map(str::trim).collect();
    if !(2..=3).contains(&values.len()) {
        return Err(invalid());
    }
    for (channel, value) in ["hue", "saturation", "luminance"].iter().zip(values) {
        apply_assignment(
            settings,
            &format!("color_grading.{prefix}_{channel}={value}"),
        )?;
    }
    Ok(())
}

fn white_balance_name(mode: WhiteBalanceMode) -> String {
    mode.label().to_lowercase().replace(' ', "_")
}

/// A command-line argument or output failure.
#[derive(Debug)]
pub enum CliError {
    Settings(SettingsError),
    UnknownControl(String),
    UnknownWhiteBalance(String),
    UnknownBlackWhite(String),
    UnknownVignetteStyle(String),
    UnknownLutInput(String),
    /// A LUT setting before `--lut`.
    NeedsLut(&'static str),
    Lut {
        path: String,
        reason: String,
    },
    /// A camera profile (#254) that cannot be used.
    Profile {
        what: String,
        reason: String,
    },
    InvalidAssignment(String),
    OutOfRange {
        control: &'static str,
        value: f32,
        minimum: f32,
        maximum: f32,
    },
    InvalidCropSyntax(String),
    InvalidGeometry(String),
    InvalidSpot(String),
    InvalidMask(String),
    InvalidCurve(String),
    InvalidGrade(String),
    InvalidGrain(String),
    /// A `--preset` file that cannot be read.
    Preset {
        path: String,
        reason: String,
    },
    Io {
        path: String,
        source: std::io::Error,
    },
    Png(png::EncodingError),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settings(source) => write!(formatter, "invalid develop settings: {source}"),
            Self::UnknownControl(key) => {
                let known: Vec<_> = CONTROLS.iter().map(|control| control.id.as_str()).collect();
                write!(
                    formatter,
                    "unknown develop control '{key}'; known controls: {}",
                    known.join(", ")
                )
            }
            Self::UnknownWhiteBalance(name) => {
                let known: Vec<_> = WhiteBalanceMode::ALL
                    .into_iter()
                    .map(white_balance_name)
                    .collect();
                write!(
                    formatter,
                    "unknown white balance '{name}'; known: {}",
                    known.join(", ")
                )
            }
            Self::UnknownVignetteStyle(name) => {
                let known: Vec<_> = image_domain::VignetteStyle::ALL
                    .into_iter()
                    .map(image_domain::VignetteStyle::name)
                    .collect();
                write!(
                    formatter,
                    "unknown vignette style '{name}'; known: {}",
                    known.join(", ")
                )
            }
            Self::UnknownBlackWhite(name) => {
                let known: Vec<_> = BlackWhiteFilter::ALL
                    .into_iter()
                    .map(BlackWhiteFilter::id)
                    .chain(["off"])
                    .collect();
                write!(
                    formatter,
                    "unknown black & white filter '{name}'; known: {}",
                    known.join(", ")
                )
            }
            Self::UnknownLutInput(name) => {
                let known: Vec<_> = LutInput::ALL.into_iter().map(LutInput::id).collect();
                write!(
                    formatter,
                    "unknown LUT input '{name}'; known: {}",
                    known.join(", ")
                )
            }
            Self::NeedsLut(what) => write!(formatter, "{what} needs a --lut before it"),
            Self::Lut { path, reason } => write!(formatter, "cannot use the LUT {path}: {reason}"),
            Self::Profile { what, reason } => {
                write!(formatter, "cannot use the camera profile {what}: {reason}")
            }
            Self::InvalidAssignment(text) => {
                write!(formatter, "expected KEY=NUMBER, got '{text}'")
            }
            Self::OutOfRange {
                control,
                value,
                minimum,
                maximum,
            } => write!(
                formatter,
                "{control}={value} is outside {minimum}..={maximum}"
            ),
            Self::InvalidCropSyntax(text) => {
                write!(
                    formatter,
                    "expected --crop X,Y,W,H with W,H > 0, got '{text}'"
                )
            }
            Self::InvalidGeometry(message)
            | Self::InvalidSpot(message)
            | Self::InvalidMask(message)
            | Self::InvalidCurve(message)
            | Self::InvalidGrade(message) => formatter.write_str(message),
            Self::InvalidGrain(message) => formatter.write_str(message),
            Self::Preset { path, reason } => write!(formatter, "preset {path}: {reason}"),
            Self::Io { path, source } => write!(formatter, "writing {path} failed: {source}"),
            Self::Png(source) => write!(formatter, "PNG encoding failed: {source}"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<SettingsError> for CliError {
    fn from(source: SettingsError) -> Self {
        Self::Settings(source)
    }
}

impl From<png::EncodingError> for CliError {
    fn from(source: png::EncodingError) -> Self {
        Self::Png(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `crates/preset-import`'s synthetic fixtures (#175).
    fn fixture(name: &str) -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/preset-import/tests/fixtures")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    /// A photo's own edits, as in #248: Basic values and a custom white
    /// balance, which a look preset leaves alone.
    fn edited_photo() -> DevelopSettings {
        let mut settings = DevelopSettings::default();
        for assignment in [
            "light.exposure=0.75",
            "light.whites=15",
            "detail.texture=4",
            "white_balance.temperature=5050",
            "white_balance.tint=19",
        ] {
            apply_assignment(&mut settings, assignment).expect(assignment);
        }
        settings
    }

    #[test]
    fn an_imported_preset_equals_its_values_typed_by_hand() {
        let mut typed = edited_photo();
        for assignment in [
            "light.contrast=10",
            "light.highlights=-30",
            "light.shadows=20",
            "light.blacks=15",
            "color.vibrance=-5",
            "color.saturation=8",
            "detail.clarity=5",
            "detail.sharpen_amount=35",
            "detail.sharpen_radius=1.1",
            "detail.sharpen_detail=20",
            "detail.sharpen_masking=10",
            "tone_curve.shadows=-10",
            "tone_curve.darks=5",
            "tone_curve.lights=-5",
            "tone_curve.highlights=10",
            "color_mixer.red_hue=6",
            "color_mixer.orange_hue=-4",
            "color_mixer.yellow_hue=-12",
            "color_mixer.green_hue=18",
            "color_mixer.blue_hue=-8",
            "color_mixer.red_saturation=-6",
            "color_mixer.orange_saturation=4",
            "color_mixer.yellow_saturation=-15",
            "color_mixer.green_saturation=-22",
            "color_mixer.aqua_saturation=-10",
            "color_mixer.blue_saturation=12",
            "color_mixer.red_luminance=-12",
            "color_mixer.orange_luminance=6",
            "color_mixer.yellow_luminance=3",
            "color_mixer.green_luminance=-8",
            "color_mixer.blue_luminance=-14",
            "calibration.red_hue=7",
            "calibration.red_saturation=9",
            "calibration.green_hue=-6",
            "calibration.green_saturation=4",
            "calibration.blue_hue=-3",
            "calibration.blue_saturation=11",
            "calibration.shadows_tint=-4",
        ] {
            apply_assignment(&mut typed, assignment).expect(assignment);
        }
        for curve in [
            "rgb=0:20,64:60,128:132,192:200,255:245",
            "red=0:0,128:134,255:255",
            "green=0:5,255:255",
            "blue=0:0,100:92,255:250",
        ] {
            apply_curve(&mut typed, curve).expect(curve);
        }
        apply_curve_splits(&mut typed, "20,45,80").expect("splits");
        apply_profile(&mut typed, "Adobe Standard").expect("profile");

        for file in [
            "Synthetic Pack/Synthetic Film.lrtemplate",
            "xmp/Synthetic Film.xmp",
        ] {
            let mut imported = edited_photo();
            apply_preset_file(&mut imported, &fixture(file)).expect(file);
            assert_eq!(imported, typed, "{file}");
        }
    }

    #[test]
    fn a_partial_preset_changes_only_what_it_holds() {
        let mut imported = edited_photo();
        apply_curve(&mut imported, "blue=0:0,128:120,255:255").expect("blue");
        let before = imported.clone();
        apply_preset_file(
            &mut imported,
            &fixture("Synthetic Pack/Synthetic Fade.lrtemplate"),
        )
        .expect("fade");
        let mut typed = before;
        apply_curve(&mut typed, "rgb=0:24,255:236").expect("rgb");
        assert_eq!(imported, typed);
        assert!(matches!(
            apply_preset_file(&mut imported, &fixture("missing.lrtemplate")),
            Err(CliError::Preset { .. })
        ));
    }

    #[test]
    fn curves_and_splits_are_parsed_in_lightrooms_units() {
        let mut settings = DevelopSettings::default();
        apply_curve(&mut settings, "rgb=0:0,34:40,125:125,255:255").expect("rgb");
        apply_curve(&mut settings, "blue=0:0, 41:24 ,255:255").expect("blue");
        apply_curve_splits(&mut settings, "20,42,72").expect("splits");
        apply_assignment(&mut settings, "tone_curve.shadows=-20").expect("shadows");
        let curve = &settings.adjustments.tone_curve;
        assert_eq!(curve.point[1], [34.0, 40.0]);
        assert_eq!(curve.blue, vec![[0.0, 0.0], [41.0, 24.0], [255.0, 255.0]]);
        assert_eq!(curve.splits(), [20.0, 42.0, 72.0]);
        assert_eq!(curve.shadows, -20.0);
        assert_eq!(settings.adjustments.light.shadows, 0.0);
        apply_curve(&mut settings, "blue=off").expect("off");
        assert!(settings.adjustments.tone_curve.blue.is_empty());
        for bad in [
            "rgb",
            "parametric=0:0,255:255",
            "rgb=0:0",
            "rgb=0:0,300:255",
            "rgb=0,0,255,255",
            "purple=0:0,255:255",
        ] {
            assert!(
                matches!(
                    apply_curve(&mut settings, bad),
                    Err(CliError::InvalidCurve(_))
                ),
                "{bad}"
            );
        }
        for bad in ["18,40", "40,18,70", "2,40,70", "18,20,70", "a,b,c"] {
            assert!(apply_curve_splits(&mut settings, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn grade_sets_a_colour_grading_range() {
        let mut settings = DevelopSettings::default();
        apply_grade(&mut settings, "shadows=210,25").expect("shadows");
        apply_grade(&mut settings, "global=40, 10, -5").expect("global");
        apply_assignment(&mut settings, "color_grading.blending=80").expect("blending");
        apply_assignment(&mut settings, "balance=-20").expect("balance");
        let grading = &settings.adjustments.color_grading;
        assert_eq!(
            (
                grading.shadow_hue,
                grading.shadow_saturation,
                grading.shadow_luminance
            ),
            (210.0, 25.0, 0.0)
        );
        assert_eq!(
            (
                grading.global_hue,
                grading.global_saturation,
                grading.global_luminance
            ),
            (40.0, 10.0, -5.0)
        );
        assert_eq!((grading.blending, grading.balance), (80.0, -20.0));
        assert!(!settings.adjustments.color_grading.grading().is_identity());
        for bad in ["shadows=210", "teal=1,2", "midtones=1,2,3,4", "highlights"] {
            assert!(
                matches!(
                    apply_grade(&mut settings, bad),
                    Err(CliError::InvalidGrade(_))
                ),
                "{bad}"
            );
        }
        assert!(matches!(
            apply_grade(&mut settings, "highlights=400,10"),
            Err(CliError::OutOfRange { .. })
        ));
    }

    #[test]
    fn a_profile_is_chosen_by_file_or_name_and_off_removes_it() {
        let dir = std::env::temp_dir().join(format!("pwl254-cli-profile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let bytes = camera_profiles::write(&camera_profiles::synthetic_parts(
            "PWL Synthetic",
            "PWL Test Camera",
            1.0,
        ));
        let path = dir.join("synthetic.dcp");
        std::fs::write(&path, &bytes).expect("writes");
        let mut settings = DevelopSettings::default();
        apply_profile(&mut settings, path.to_str().expect("utf-8")).expect("file");
        assert_eq!(
            settings.adjustments.profile,
            ProfileAdjustments::from_file("PWL Synthetic", &camera_profiles::hash_of(&bytes))
        );
        // A photo of another camera renders without it, and says so.
        let edits = settings.to_edit_parameters().expect("valid");
        assert_eq!(profile_warning(&edits, "PWL Test Camera"), None);
        let warning = profile_warning(&edits, "Other Camera").expect("missing");
        assert!(
            warning.contains("“PWL Synthetic” for the Other Camera"),
            "{warning}"
        );
        // A file without a ProfileName is named by its file name.
        let unnamed = camera_profiles::write(&camera_profiles::synthetic_parts(
            "",
            "PWL Test Camera",
            0.5,
        ));
        let unnamed_path = dir.join("My Look.dcp");
        std::fs::write(&unnamed_path, &unnamed).expect("writes");
        apply_profile(&mut settings, unnamed_path.to_str().expect("utf-8")).expect("unnamed");
        assert_eq!(
            settings.adjustments.profile,
            ProfileAdjustments::from_file("My Look", &camera_profiles::hash_of(&unnamed))
        );
        apply_profile(&mut settings, "Adobe Standard").expect("name");
        assert_eq!(
            settings.adjustments.profile,
            ProfileAdjustments::named("Adobe Standard")
        );
        for off in ["off", "none"] {
            apply_profile(&mut settings, off).expect("off");
            assert_eq!(settings.adjustments.profile, ProfileAdjustments::none());
        }
        apply_profile(&mut settings, "embedded").expect("embedded");
        assert_eq!(settings.adjustments.profile, ProfileAdjustments::embedded());
        std::fs::write(dir.join("bad.dcp"), b"not a profile").expect("writes");
        let error =
            apply_profile(&mut settings, dir.join("bad.dcp").to_str().expect("utf-8")).unwrap_err();
        assert!(
            error.to_string().contains("cannot use the camera profile"),
            "{error}"
        );
        assert!(apply_profile(&mut settings, " ").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lut_is_read_named_guessed_and_weakened_after_it() {
        let dir = std::env::temp_dir().join(format!("pwl-cli-lut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("ETERNA F-Log2.cube");
        let cube = image_domain::Lut3d::from_fn(3, |[r, g, b]| [g, b, r])
            .expect("lut")
            .to_cube();
        std::fs::write(&path, &cube).expect("write");
        let mut settings = DevelopSettings::default();
        assert!(matches!(
            apply_assignment(&mut settings, "lut.strength=50"),
            Err(CliError::NeedsLut("lut.strength"))
        ));
        assert!(apply_lut_input(&mut settings, "f_log").is_err());
        apply_lut(&mut settings, path.to_str().expect("utf-8")).expect("lut");
        let lut = &settings.adjustments.lut;
        assert_eq!(
            lut.id.as_deref(),
            Some(luts::id_of(cube.as_bytes()).as_str())
        );
        assert_eq!(
            (lut.name.as_str(), lut.input),
            ("ETERNA F-Log2", LutInput::FLog2)
        );
        assert!(!lut.is_missing(), "read, so it resolves");
        apply_assignment(&mut settings, "lut.strength=50").expect("strength");
        apply_lut_input(&mut settings, "display").expect("input");
        assert_eq!(settings.adjustments.lut.strength, 50.0);
        assert_eq!(settings.adjustments.lut.input, LutInput::Display);
        let error = apply_lut_input(&mut settings, "s_log3").unwrap_err();
        assert!(
            error.to_string().contains("display, f_log, f_log2"),
            "{error}"
        );
        apply_lut(&mut settings, "off").expect("off");
        assert!(settings.adjustments.lut.is_default());
        std::fs::write(dir.join("bad.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").expect("bad");
        let error =
            apply_lut(&mut settings, dir.join("bad.cube").to_str().expect("utf-8")).unwrap_err();
        assert!(error.to_string().contains("bad.cube"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_mask_reads_kind_shape_edits_and_options() {
        use develop_settings::{MaskPoint, MaskShape};
        let mask = parse_mask("linear, 0.5,0,0.5,0.4, exposure=-1,highlights=-30").expect("valid");
        assert_eq!(
            mask.shape,
            MaskShape::Linear {
                start: MaskPoint::new(0.5, 0.0),
                end: MaskPoint::new(0.5, 0.4),
            }
        );
        assert_eq!((mask.edits.exposure, mask.edits.highlights), (-1.0, -30.0));
        assert!(mask.renders() && !mask.invert && mask.amount == 100.0);
        let mask = parse_mask("radial,0.3,0.6,0.1,0.2,angle=30,feather=80,roundness=40,invert,amount=50,saturation=-60")
            .expect("valid");
        assert_eq!(
            mask.shape,
            MaskShape::Radial {
                centre: MaskPoint::new(0.3, 0.6),
                radius: MaskPoint::new(0.1, 0.2),
                angle: 30.0,
                feather: 80.0,
                roundness: 40.0,
            }
        );
        assert!(mask.invert);
        assert_eq!((mask.amount, mask.edits.saturation), (50.0, -60.0));
        let mask = parse_mask("linear,0,0,0,1,temperature=40,tint=-15").expect("valid");
        assert_eq!((mask.edits.temperature, mask.edits.tint), (40.0, -15.0));
        let mask = parse_mask("radial,0.5,0.5,0.2,0.2,texture=60,clarity=-35").expect("valid");
        assert_eq!((mask.edits.texture, mask.edits.clarity), (60.0, -35.0));
        let mask =
            parse_mask("brush,0.2,0.5,0.4,0.55,0.6,0.5,radius=0.05,feather=30,flow=70,exposure=1")
                .expect("valid");
        let develop_settings::MaskShape::Brush { strokes } = mask.shape else {
            panic!("{:?}", mask.shape);
        };
        let strokes = strokes.strokes();
        assert_eq!(strokes.len(), 1);
        assert_eq!(
            strokes[0].points,
            [(0.2, 0.5), (0.4, 0.55), (0.6, 0.5)]
                .map(|(x, y)| image_domain::BrushStroke::grid(x, y))
        );
        assert_eq!(
            (
                strokes[0].radius,
                strokes[0].feather,
                strokes[0].flow,
                strokes[0].erase
            ),
            (0.05, 30.0, 70.0, false)
        );
        assert!(mask.renders());
        let dab = parse_mask("brush,0.5,0.5,exposure=-1").expect("one dab");
        assert!(dab.renders() && dab.name == "Brush");
        for bad in [
            "",
            "lasso,0.5,0.5,0.1,0.1",
            "brush",
            "brush,0.5,0.5,0.1",
            "brush,0.5,1.5",
            "brush,0.5,0.5,radius=0.9",
            "brush,0.5,0.5,roundness=10",
            "radial,0.5,0.5,0.2,0.2,flow=10",
            "linear,0.5,0,0.5",
            "linear,0.5,0,0.5,0.4,0.1",
            "linear,0.5,0,0.5,3",
            "radial,0.5,0.5,0.001,0.1",
            "linear,0.5,0,0.5,0.4,angle=10",
            "linear,0.5,0,0.5,0.4,exposure=5",
            "radial,0.5,0.5,0.2,0.2,clarity=-101",
            "linear,0.5,0,0.5,0.4,contrast=x",
            "linear,0.5,0,0.5,0.4,dehaze=10",
            "radial,0.5,0.5,0.1,0.1,feather=101",
        ] {
            assert!(parse_mask(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_mask_reads_ranges_and_components() {
        use develop_settings::{MaskMode, MaskShape};
        let mask = parse_mask("luminance,60,100,feather=10,exposure=-1").expect("valid");
        assert_eq!(
            mask.shape,
            MaskShape::Luminance {
                low: 60.0,
                high: 100.0,
                feather: 10.0
            }
        );
        assert_eq!(mask.edits.exposure, -1.0);
        let mask = parse_mask("colour,220,40,30,saturation=-50,invert").expect("valid");
        assert_eq!(
            mask.shape,
            MaskShape::Colour {
                hue: 220.0,
                saturation: 40.0,
                range: 30.0,
                feather: MaskShape::COLOUR.number("feather").unwrap()
            }
        );
        assert_eq!(mask.edits.saturation, -50.0, "an option is the edit");
        assert!(mask.invert);
        let component =
            parse_mask_component("intersect,luminance,50,100,feather=30").expect("valid");
        assert_eq!(component.mode, MaskMode::Intersect);
        assert_eq!(component.shape.number("feather"), Some(30.0));
        let component =
            parse_mask_component("subtract, radial,0.5,0.5,0.1,0.1,angle=20").expect("valid");
        assert_eq!(component.shape.number("angle"), Some(20.0));
        assert!(parse_mask_component("add,brush,0.2,0.2,0.3,0.3,radius=0.05").is_ok());
        for bad in [
            "luminance,60",
            "luminance,60,101",
            "colour,400,40,30",
            "colour,220,40",
            "luminance,0,50,roundness=20",
            "hue,1,2",
        ] {
            assert!(parse_mask(bad).is_err(), "{bad}");
        }
        for bad in [
            "luminance,50,100",
            "mix,luminance,50,100",
            "add,luminance,50,100,exposure=1",
            "add,luminance,50,100,invert",
            "add,linear,0,0,1",
        ] {
            assert!(parse_mask_component(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn parse_spot_reads_mode_centre_radius_source_and_options() {
        let spot = parse_spot("clone, 0.25,0.5,0.01,0.3,0.5").expect("valid");
        assert_eq!(spot.mode, image_domain::SpotMode::Clone);
        assert_eq!((spot.x, spot.y, spot.radius), (0.25, 0.5, 0.01));
        assert_eq!((spot.source_x, spot.source_y), (0.3, 0.5));
        assert_eq!(
            (spot.feather, spot.opacity),
            (image_domain::DEFAULT_SPOT_FEATHER, 1.0)
        );
        let spot = parse_spot("heal,0.25,0.5,0.01,0.3,0.5,0.8,0.6").expect("valid");
        assert_eq!(spot.mode, image_domain::SpotMode::Heal);
        assert_eq!((spot.feather, spot.opacity), (0.8, 0.6));
        for bad in [
            "",
            "blur,0.2,0.2,0.01,0.3,0.3",
            "heal,0.2,0.2,0.01,0.3",
            "heal,1.2,0.2,0.01,0.3,0.3",
            "heal,0.2,0.2,0.5,0.3,0.3",
            "heal,0.2,0.2,0.01,0.3,0.3,0.5,0.5,0.5",
            "heal,0.2,x,0.01,0.3,0.3",
        ] {
            assert!(parse_spot(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn grain_takes_an_amount_and_optionally_size_and_roughness() {
        let mut settings = DevelopSettings::default();
        apply_grain(&mut settings, "35").expect("amount");
        let grain = settings.adjustments.effects.grain();
        assert_eq!(
            (grain.amount, grain.size, grain.roughness),
            (35.0, 25.0, 50.0)
        );
        apply_grain(&mut settings, "40, 60,80").expect("all three");
        let grain = settings.adjustments.effects.grain();
        assert_eq!(
            (grain.amount, grain.size, grain.roughness),
            (40.0, 60.0, 80.0)
        );
        apply_grain(&mut settings, "0").expect("off");
        assert!(!settings.adjustments.effects.grain().is_active());
        for bad in ["", "x", "101", "-1", "10,20,30,40", "10,,20", "10,200"] {
            let error = apply_grain(&mut settings, bad).unwrap_err();
            assert!(error.to_string().contains("--grain"), "{bad}: {error}");
        }
    }

    #[test]
    fn the_vignette_style_is_exposure_or_paint() {
        use image_domain::VignetteStyle;

        let mut settings = DevelopSettings::default();
        assert_eq!(
            settings.adjustments.effects.vignette_style,
            VignetteStyle::Exposure
        );
        apply_vignette_style(&mut settings, "Paint").expect("paint");
        assert_eq!(
            settings.adjustments.effects.vignette_style,
            VignetteStyle::Paint
        );
        apply_vignette_style(&mut settings, "exposure").expect("exposure");
        assert_eq!(
            settings.adjustments.effects.vignette_style,
            VignetteStyle::Exposure
        );
        let error = apply_vignette_style(&mut settings, "overlay").unwrap_err();
        assert!(error.to_string().contains("exposure, paint"), "{error}");
    }

    #[test]
    fn black_white_takes_a_filter_and_the_mix_follows_set() {
        let mut settings = DevelopSettings::default();
        apply_black_white(&mut settings, "Red").expect("filter");
        assert!(settings.adjustments.black_white.enabled);
        assert_eq!(
            settings.adjustments.black_white.filter(),
            Some(BlackWhiteFilter::Red)
        );
        apply_assignment(&mut settings, "blue=-20").expect("short id");
        apply_assignment(&mut settings, "black_white.aqua=15").expect("full id");
        assert_eq!(settings.adjustments.black_white.blue, -20.0);
        assert_eq!(settings.adjustments.black_white.aqua, 15.0);
        assert_eq!(settings.adjustments.black_white.filter(), None);
        apply_black_white(&mut settings, "off").expect("off");
        assert!(settings.adjustments.black_white.is_default());
        // A mix value alone turns black & white on.
        apply_assignment(&mut settings, "magenta=40").expect("mix");
        assert!(settings.adjustments.black_white.enabled);
        let error = apply_black_white(&mut settings, "sepia").unwrap_err();
        assert!(
            error.to_string().contains("neutral, red, orange"),
            "{error}"
        );
    }

    #[test]
    fn assignments_accept_short_and_full_ids_and_reject_bad_values() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "exposure=0.5").expect("short id");
        assert_eq!(settings.adjustments.light.exposure_ev, 0.5);
        apply_assignment(&mut settings, "light.exposure=-1.25").expect("full id");
        assert_eq!(settings.adjustments.light.exposure_ev, -1.25);
        assert!(matches!(
            apply_assignment(&mut settings, "exposure=6"),
            Err(CliError::OutOfRange { .. })
        ));
        apply_assignment(&mut settings, "contrast=25").expect("tone control");
        assert_eq!(settings.adjustments.light.contrast, 25.0);
        apply_assignment(&mut settings, "color.vibrance=-40").expect("colour control");
        assert_eq!(settings.adjustments.color.vibrance, -40.0);
        assert!(matches!(
            apply_assignment(&mut settings, "contrast=101"),
            Err(CliError::OutOfRange { .. })
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "dehaze=1"),
            Err(CliError::UnknownControl(_))
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "exposure"),
            Err(CliError::InvalidAssignment(_))
        ));
        assert!(matches!(
            apply_assignment(&mut settings, "exposure=NaN"),
            Err(CliError::OutOfRange { .. })
        ));
        assert_eq!(settings.adjustments.light.exposure_ev, -1.25);
        // Lens ▸ Defringe (#173), 0…20 and hues in degrees.
        apply_assignment(&mut settings, "defringe_purple_amount=8").expect("defringe");
        apply_assignment(&mut settings, "lens.defringe_green_hue_max=170").expect("hue");
        let defringe = settings.adjustments.lens.defringe();
        assert_eq!(
            (defringe.purple_amount, defringe.green_hue_max),
            (8.0, 170.0)
        );
        assert!(
            settings
                .to_edit_parameters()
                .expect("parameters")
                .defringe
                .is_active()
        );
        assert!(matches!(
            apply_assignment(&mut settings, "defringe_purple_amount=21"),
            Err(CliError::OutOfRange { .. })
        ));
    }

    #[test]
    fn perspective_and_distortion_are_assignments() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "geometry.perspective_vertical=-40").expect("full id");
        apply_assignment(&mut settings, "perspective_horizontal=15").expect("short id");
        apply_assignment(&mut settings, "distortion=20").expect("distortion");
        let geometry = settings.adjustments.geometry;
        assert_eq!(geometry.warp_sliders(), [-40.0, 15.0, 20.0]);
        assert!(matches!(
            apply_assignment(&mut settings, "distortion=-101"),
            Err(CliError::OutOfRange { .. })
        ));
    }

    #[test]
    fn sharpening_assignments_reach_the_detail_section() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "detail.sharpen_amount=90").expect("full id");
        apply_assignment(&mut settings, "sharpen_radius=1.6").expect("short id");
        apply_assignment(&mut settings, "sharpen_detail=40").expect("detail");
        apply_assignment(&mut settings, "sharpen_masking=55").expect("masking");
        let detail = &settings.adjustments.detail;
        assert_eq!(
            (
                detail.sharpen_amount,
                detail.sharpen_radius,
                detail.sharpen_detail,
                detail.sharpen_masking
            ),
            (90.0, 1.6, 40.0, 55.0)
        );
        for bad in [
            "sharpen_amount=151",
            "sharpen_radius=0.4",
            "sharpen_masking=-1",
        ] {
            assert!(
                matches!(
                    apply_assignment(&mut settings, bad),
                    Err(CliError::OutOfRange { .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn presence_assignments_reach_the_detail_section() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "detail.texture=-35").expect("full id");
        apply_assignment(&mut settings, "clarity=60").expect("short id");
        let detail = &settings.adjustments.detail;
        assert_eq!((detail.texture, detail.clarity), (-35.0, 60.0));
        for bad in ["texture=101", "clarity=-100.5"] {
            assert!(
                matches!(
                    apply_assignment(&mut settings, bad),
                    Err(CliError::OutOfRange { .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn vignetting_assignments_reach_lens_and_effects() {
        let mut settings = DevelopSettings::default();
        apply_assignment(&mut settings, "lens.vignetting=40").expect("full id");
        apply_assignment(&mut settings, "vignetting_roundness=20").expect("short id");
        apply_assignment(&mut settings, "vignette=-30").expect("short id");
        apply_assignment(&mut settings, "effects.vignette_feather=80").expect("full id");
        let (lens, effects) = (&settings.adjustments.lens, &settings.adjustments.effects);
        assert_eq!((lens.vignetting, lens.vignetting_roundness), (40.0, 20.0));
        assert_eq!((effects.vignette, effects.vignette_feather), (-30.0, 80.0));
        // The amounts reach ±200 (#204), the lens correction's ±400 (#384).
        apply_assignment(&mut settings, "vignetting=400").expect("in range");
        apply_assignment(&mut settings, "effects.vignette=-150").expect("in range");
        let (lens, effects) = (&settings.adjustments.lens, &settings.adjustments.effects);
        assert_eq!((lens.vignetting, effects.vignette), (400.0, -150.0));
        for bad in [
            "vignetting=401",
            "vignette=-200.5",
            "vignette_midpoint=-1",
            "vignetting_x=100.5",
        ] {
            assert!(
                matches!(
                    apply_assignment(&mut settings, bad),
                    Err(CliError::OutOfRange { .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn white_balance_modes_parse_by_name_and_temperature_makes_custom() {
        let mut settings = DevelopSettings::default();
        apply_white_balance(&mut settings, "Daylight").expect("preset");
        assert_eq!(
            settings.adjustments.white_balance.mode,
            WhiteBalanceMode::Daylight
        );
        apply_white_balance(&mut settings, "as_shot").expect("as shot");
        assert_eq!(
            settings.adjustments.white_balance.mode,
            WhiteBalanceMode::AsShot
        );
        apply_assignment(&mut settings, "temperature=4300").expect("temperature");
        apply_assignment(&mut settings, "white_balance.tint=12").expect("tint");
        let white_balance = settings.adjustments.white_balance;
        assert_eq!(white_balance.mode, WhiteBalanceMode::Custom);
        assert_eq!(
            (white_balance.temperature_k, white_balance.tint),
            (4300.0, 12.0)
        );
        assert!(matches!(
            apply_white_balance(&mut settings, "sunny"),
            Err(CliError::UnknownWhiteBalance(_))
        ));
    }

    #[test]
    fn crop_syntax() {
        assert_eq!(
            parse_crop("1, 2,3,4").expect("valid"),
            PixelRect::new(1, 2, 3, 4)
        );
        for bad in ["1,2,3", "1,2,0,4", "a,b,c,d", "1,2,3,4,5", "-1,2,3,4"] {
            assert!(parse_crop(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn geometry_syntax() {
        assert_eq!(
            parse_frame("0.125, 0,0.5,1").expect("valid"),
            CropRect::new(0.125, 0.0, 0.5, 1.0)
        );
        for bad in [
            "0,0,1",
            "0,0,0,1",
            "0.6,0,0.5,1",
            "-0.1,0,0.5,0.5",
            "a,b,c,d",
        ] {
            assert!(parse_frame(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_straighten("-2.5").expect("valid"), -2.5);
        for bad in ["45.5", "nan", "x"] {
            assert!(parse_straighten(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_rotation("270").expect("valid"), 3);
        assert!(parse_rotation("45").is_err());
    }
}
