//! `pwl render`: a headless front end of [`render_core`].
//!
//! The render itself (strip develop, scene-linear fit, EXIF orientation and
//! the shared final pass) lives in `crates/render-core`, so the CLI, the
//! desktop and the tests all produce the same pixels for the same
//! settings and size. This crate adds argument parsing and PNG output.

use std::fmt;
use std::path::Path;

use develop_settings::{CONTROLS, DevelopSettings, SettingsError};
use raw_loader::PixelRect;

pub use render_core::{
    EditParameters, RenderControl, RenderError, RenderRequest, Rendered, Timings, fit_dimensions,
    render, render_with,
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
    control.set(&mut settings.adjustments, value)?;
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

/// A command-line argument or output failure.
#[derive(Debug)]
pub enum CliError {
    Settings(SettingsError),
    UnknownControl(String),
    InvalidAssignment(String),
    OutOfRange {
        control: &'static str,
        value: f32,
        minimum: f32,
        maximum: f32,
    },
    InvalidCropSyntax(String),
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
        assert!(matches!(
            apply_assignment(&mut settings, "contrast=1"),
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
}
