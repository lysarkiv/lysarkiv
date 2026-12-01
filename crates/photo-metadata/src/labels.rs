//! English display labels for recorded codes, as the Info panel shows them.
//!
//! EXIF meanings follow the EXIF 2.32 specification (CIPA DC-008); the
//! Fujifilm meanings follow ExifTool's published FujiFilm tag table. An
//! unknown code is shown as such, never guessed.

use crate::{FujifilmRecipe, GpsPosition, LensSpecification};

const MINUS: char = '\u{2212}';

/// A signed number with a typographic minus, `+` for positive values and
/// at most `decimals` decimals (trailing zeros dropped).
pub fn signed(value: f64, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value.abs());
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    };
    if text.chars().all(|c| c == '0' || c == '.') {
        "0".to_owned()
    } else if value < 0.0 {
        format!("{MINUS}{text}")
    } else {
        format!("+{text}")
    }
}

fn unknown(code: impl Into<i64>) -> String {
    format!("Unknown ({:#x})", code.into())
}

/// Exposure compensation in thirds or halves of a stop where it is one,
/// e.g. `−2/3 EV`, `+1 1/3 EV`, `0 EV`.
pub fn exposure_bias(ev: f64) -> String {
    if !ev.is_finite() {
        return unknown(0);
    }
    for denominator in [3_i64, 2] {
        let parts = (ev * denominator as f64).round();
        if (ev * denominator as f64 - parts).abs() < 0.02 {
            let parts = parts as i64;
            if parts == 0 {
                return "0 EV".to_owned();
            }
            let sign = if parts < 0 { MINUS } else { '+' };
            let (whole, rest) = (parts.abs() / denominator, parts.abs() % denominator);
            return match (whole, rest) {
                (whole, 0) => format!("{sign}{whole} EV"),
                (0, rest) => format!("{sign}{rest}/{denominator} EV"),
                (whole, rest) => format!("{sign}{whole} {rest}/{denominator} EV"),
            };
        }
    }
    format!("{} EV", signed(ev, 2))
}

/// EXIF `MeteringMode`.
pub fn metering_mode(code: u16) -> String {
    match code {
        0 => "Unknown".into(),
        1 => "Average".into(),
        2 => "Center-weighted average".into(),
        3 => "Spot".into(),
        4 => "Multi-spot".into(),
        5 => "Multi-segment".into(),
        6 => "Partial".into(),
        255 => "Other".into(),
        code => unknown(code),
    }
}

/// EXIF `ExposureProgram`.
pub fn exposure_program(code: u16) -> String {
    match code {
        0 => "Not defined".into(),
        1 => "Manual".into(),
        2 => "Program AE".into(),
        3 => "Aperture priority".into(),
        4 => "Shutter priority".into(),
        5 => "Creative (slow speed)".into(),
        6 => "Action (high speed)".into(),
        7 => "Portrait".into(),
        8 => "Landscape".into(),
        code => unknown(code),
    }
}

/// EXIF `ExposureMode`.
pub fn exposure_mode(code: u16) -> String {
    match code {
        0 => "Auto".into(),
        1 => "Manual".into(),
        2 => "Auto bracket".into(),
        code => unknown(code),
    }
}

/// EXIF `Flash`: whether it fired, and the mode when recorded.
pub fn flash(code: u16) -> String {
    if code & 0x20 != 0 {
        return "No flash function".into();
    }
    let fired = code & 1 != 0;
    let mode = match (code >> 3) & 3 {
        1 => Some("on"),
        2 => Some("off"),
        3 => Some("auto"),
        _ => None,
    };
    let mut text = String::from(if fired { "Fired" } else { "Did not fire" });
    if let Some(mode) = mode {
        text.push_str(", ");
        text.push_str(mode);
    }
    if code & 0x40 != 0 {
        text.push_str(", red-eye reduction");
    }
    text
}

/// EXIF `WhiteBalance`.
pub fn exif_white_balance(code: u16) -> String {
    match code {
        0 => "Auto".into(),
        1 => "Manual".into(),
        code => unknown(code),
    }
}

/// EXIF `LightSource`.
pub fn light_source(code: u16) -> String {
    match code {
        0 => "Unknown".into(),
        1 => "Daylight".into(),
        2 => "Fluorescent".into(),
        3 => "Tungsten".into(),
        4 => "Flash".into(),
        9 => "Fine weather".into(),
        10 => "Cloudy".into(),
        11 => "Shade".into(),
        12 => "Daylight fluorescent".into(),
        13 => "Day white fluorescent".into(),
        14 => "Cool white fluorescent".into(),
        15 => "White fluorescent".into(),
        16 => "Warm white fluorescent".into(),
        17 => "Standard light A".into(),
        18 => "Standard light B".into(),
        19 => "Standard light C".into(),
        20 => "D55".into(),
        21 => "D65".into(),
        22 => "D75".into(),
        23 => "D50".into(),
        24 => "ISO studio tungsten".into(),
        255 => "Other".into(),
        code => unknown(code),
    }
}

fn millimetres(value: f64) -> String {
    format!("{} mm", signed(value, 1).trim_start_matches('+'))
}

fn aperture(value: f64) -> String {
    format!("f/{}", signed(value, 1).trim_start_matches('+'))
}

/// EXIF `LensSpecification`, e.g. `16–55 mm f/2.8` or `45 mm f/2.8`.
pub fn lens_specification(spec: &LensSpecification) -> String {
    let focal = if (spec.focal_max_mm - spec.focal_min_mm).abs() < 0.05 {
        millimetres(spec.focal_min_mm)
    } else {
        format!(
            "{}\u{2013}{}",
            signed(spec.focal_min_mm, 1).trim_start_matches('+'),
            millimetres(spec.focal_max_mm)
        )
    };
    match (spec.aperture_at_min, spec.aperture_at_max) {
        (Some(wide), Some(long)) if (wide - long).abs() >= 0.05 => format!(
            "{focal} {}\u{2013}{}",
            aperture(wide),
            signed(long, 1).trim_start_matches('+')
        ),
        (Some(wide), _) => format!("{focal} {}", aperture(wide)),
        (None, Some(long)) => format!("{focal} {}", aperture(long)),
        (None, None) => focal,
    }
}

/// `YYYY:MM:DD HH:MM:SS` as `YYYY-MM-DD HH:MM:SS`, with the offset when
/// recorded. Anything else is shown as recorded.
pub fn capture_time(date_time: &str, offset: Option<&str>) -> String {
    let bytes = date_time.as_bytes();
    let mut text = if bytes.len() >= 10 && bytes[4] == b':' && bytes[7] == b':' {
        format!(
            "{}-{}-{}",
            &date_time[..4],
            &date_time[5..7],
            &date_time[8..]
        )
    } else {
        date_time.to_owned()
    };
    if let Some(offset) = offset {
        text.push(' ');
        text.push_str(offset);
    }
    text
}

/// A position as `55.67610° N, 12.56830° E`.
pub fn gps_position(position: &GpsPosition) -> String {
    let hemisphere = |value: f64, positive: char, negative: char| {
        format!(
            "{:.5}\u{b0} {}",
            value.abs(),
            if value < 0.0 { negative } else { positive }
        )
    };
    format!(
        "{}, {}",
        hemisphere(position.latitude, 'N', 'S'),
        hemisphere(position.longitude, 'E', 'W')
    )
}

/// An altitude as `12 m` or `−3.5 m`.
pub fn altitude(metres: f64) -> String {
    format!("{} m", signed(metres, 1).trim_start_matches('+'))
}

const MONOCHROME: [(u16, &str); 9] = [
    (0x300, "Monochrome"),
    (0x301, "Monochrome + R filter"),
    (0x302, "Monochrome + Ye filter"),
    (0x303, "Monochrome + G filter"),
    (0x310, "Sepia"),
    (0x500, "Acros"),
    (0x501, "Acros + R filter"),
    (0x502, "Acros + Ye filter"),
    (0x503, "Acros + G filter"),
];

/// Nikon's built-in Picture Controls (the camera records them in capitals)
/// and its Creative Picture Controls, as the camera shows them.
const PICTURE_CONTROLS: [&str; 31] = [
    "Auto",
    "Standard",
    "Neutral",
    "Vivid",
    "Monochrome",
    "Portrait",
    "Landscape",
    "Flat",
    "Rich Tone Portrait",
    "Flat Monochrome",
    "Deep Tone Monochrome",
    "Dream",
    "Morning",
    "Pop",
    "Sunday",
    "Somber",
    "Dramatic",
    "Silence",
    "Bleached",
    "Melancholic",
    "Pure",
    "Denim",
    "Toy",
    "Sepia",
    "Blue",
    "Red",
    "Pink",
    "Charcoal",
    "Graphite",
    "Binary",
    "Carbon",
];

/// A Nikon Picture Control's name for display: a built-in one as the
/// camera shows it (`AUTO` is "Auto"), a custom one as recorded.
pub fn picture_control(name: &str) -> String {
    PICTURE_CONTROLS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(name))
        .map_or_else(|| name.to_owned(), |known| (*known).to_owned())
}

/// The film simulation: a monochrome `Saturation` code, else `FilmMode`.
pub fn film_simulation(recipe: &FujifilmRecipe) -> Option<String> {
    if let Some(name) = recipe
        .saturation
        .and_then(|code| MONOCHROME.iter().find(|(known, _)| *known == code))
        .map(|(_, name)| (*name).to_owned())
    {
        return Some(name);
    }
    recipe.film_mode.map(|code| match code {
        0x000 => "Provia/Standard".into(),
        0x100 => "Studio Portrait".into(),
        0x110 => "Studio Portrait Enhanced Saturation".into(),
        0x120 => "Astia/Soft".into(),
        0x130 => "Studio Portrait Increased Sharpness".into(),
        0x200 => "Fujichrome (Velvia)".into(),
        0x300 => "Studio Portrait Ex".into(),
        0x400 => "Velvia/Vivid".into(),
        0x500 => "Pro Neg. Std".into(),
        0x501 => "Pro Neg. Hi".into(),
        0x600 => "Classic Chrome".into(),
        0x700 => "Eterna".into(),
        0x800 => "Classic Negative".into(),
        0x900 => "Eterna Bleach Bypass".into(),
        0xA00 => "Nostalgic Neg".into(),
        0xB00 => "Reala Ace".into(),
        code => unknown(code),
    })
}

/// The Color setting (`Saturation`); `None` for monochrome simulations,
/// which [`film_simulation`] names.
pub fn color(code: u16) -> Option<String> {
    if MONOCHROME.iter().any(|(known, _)| *known == code) {
        return None;
    }
    Some(match code {
        0x000 => "0".into(),
        0x080 => "+1".into(),
        0x100 => "+2".into(),
        0x0C0 => "+3".into(),
        0x0E0 => "+4".into(),
        0x180 => format!("{MINUS}1"),
        0x400 => format!("{MINUS}2"),
        0x4C0 => format!("{MINUS}3"),
        0x4E0 => format!("{MINUS}4"),
        0x200 => "Low".into(),
        0x8000 => "Film simulation".into(),
        code => unknown(code),
    })
}

/// Grain Effect strength (`GrainEffectRoughness`) and size
/// (`GrainEffectSize`), e.g. `Strong, large` or `Off`.
pub fn grain(roughness: Option<i32>, size: Option<i32>) -> Option<String> {
    let strength = match roughness? {
        0 => return Some("Off".into()),
        16 | 32 => "Weak",
        48 | 64 => "Strong",
        code => return Some(unknown(code)),
    };
    let size = match (size, roughness) {
        (Some(16), _) => Some("small"),
        (Some(32), _) => Some("large"),
        (_, Some(16 | 48)) => Some("small"),
        _ => None,
    };
    Some(match size {
        Some(size) => format!("{strength}, {size}"),
        None => strength.to_owned(),
    })
}

/// Color Chrome Effect and Color Chrome FX Blue.
pub fn effect(code: i32) -> String {
    match code {
        0 => "Off".into(),
        32 => "Weak".into(),
        64 => "Strong".into(),
        code => unknown(code),
    }
}

/// The maker notes' white balance, with the temperature when set in kelvin.
pub fn white_balance(code: u16, temperature: Option<u16>) -> String {
    match code {
        0x000 => "Auto".into(),
        0x001 => "Auto (white priority)".into(),
        0x002 => "Auto (ambiance priority)".into(),
        0x100 => "Daylight".into(),
        0x200 => "Cloudy".into(),
        0x300 => "Daylight fluorescent".into(),
        0x301 => "Day white fluorescent".into(),
        0x302 => "White fluorescent".into(),
        0x303 => "Warm white fluorescent".into(),
        0x304 => "Living room warm white fluorescent".into(),
        0x400 => "Incandescent".into(),
        0x500 => "Flash".into(),
        0x600 => "Underwater".into(),
        0xF00..=0xF04 => format!("Custom {}", code - 0xF00 + 1),
        0xFF0 => match temperature {
            Some(kelvin) => format!("Kelvin, {kelvin} K"),
            None => "Kelvin".into(),
        },
        code => unknown(code),
    }
}

/// White balance shift, red and blue. Cameras that record steps of 20
/// (all the reviewed X-Trans III and GFX bodies) are shown in the camera's
/// own steps; any other value is shown as recorded, in camera units.
pub fn white_balance_shift([red, blue]: [i32; 2]) -> String {
    let (red, blue, units) = if red % 20 == 0 && blue % 20 == 0 {
        (red / 20, blue / 20, "")
    } else {
        (red, blue, " (camera units)")
    };
    format!(
        "R {}, B {}{units}",
        signed(f64::from(red), 0),
        signed(f64::from(blue), 0)
    )
}

/// Highlight or Shadow tone: the setting is `−raw / 16`, in half steps on
/// cameras that offer them.
pub fn tone(raw: i32) -> String {
    signed(-f64::from(raw) / 16.0, 1)
}

/// `Sharpness`.
pub fn sharpness(code: u16) -> String {
    match code {
        0x00 => format!("{MINUS}4"),
        0x01 => format!("{MINUS}3"),
        0x02 => format!("{MINUS}2"),
        0x82 => format!("{MINUS}1"),
        0x03 => "0".into(),
        0x84 => "+1".into(),
        0x04 => "+2".into(),
        0x05 => "+3".into(),
        0x06 => "+4".into(),
        0x8000 => "Film simulation".into(),
        0xFFFF => "n/a".into(),
        code => unknown(code),
    }
}

/// High ISO noise reduction: `NoiseReduction` (0x100E), else the older
/// 0x100B tag.
pub fn noise_reduction(code: Option<u16>, basic: Option<u16>) -> Option<String> {
    if let Some(code) = code {
        return Some(match code {
            0x000 => "0".into(),
            0x180 => "+1".into(),
            0x100 => "+2".into(),
            0x1C0 => "+3".into(),
            0x1E0 => "+4".into(),
            0x280 => format!("{MINUS}1"),
            0x200 => format!("{MINUS}2"),
            0x2C0 => format!("{MINUS}3"),
            0x2E0 => format!("{MINUS}4"),
            code => unknown(code),
        });
    }
    match basic? {
        0x40 => Some("Low".into()),
        0x80 => Some("Normal".into()),
        0x100 => None,
        code => Some(unknown(code)),
    }
}

/// `Clarity`: the setting is `raw / 1000`.
pub fn clarity(raw: i32) -> String {
    signed(f64::from(raw) / 1000.0, 1)
}

/// The dynamic range setting, e.g. `DR 100 %` or `DR Auto (200 %)`.
pub fn dynamic_range(recipe: &FujifilmRecipe) -> Option<String> {
    let percent = |value: Option<u16>| value.filter(|percent| *percent > 0);
    match recipe.dynamic_range_setting? {
        0 => Some(
            match percent(recipe.auto_dynamic_range).or(percent(recipe.development_dynamic_range)) {
                Some(percent) => format!("DR Auto ({percent} %)"),
                None => "DR Auto".into(),
            },
        ),
        1 => percent(recipe.development_dynamic_range).map(|percent| format!("DR {percent} %")),
        code => Some(unknown(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_picture_controls_read_as_the_camera_shows_them() {
        assert_eq!(picture_control("AUTO"), "Auto");
        assert_eq!(picture_control("RICH TONE PORTRAIT"), "Rich Tone Portrait");
        assert_eq!(picture_control("MY PC-1"), "MY PC-1");
        assert_eq!(picture_control("Kodak look"), "Kodak look");
    }

    #[test]
    fn signs_and_fractions() {
        assert_eq!(signed(0.0, 1), "0");
        assert_eq!(signed(-0.04, 1), "0");
        assert_eq!(signed(-1.0, 1), "\u{2212}1");
        assert_eq!(signed(0.5, 1), "+0.5");
        assert_eq!(exposure_bias(-0.67), "\u{2212}2/3 EV");
        assert_eq!(exposure_bias(4.0 / 3.0), "+1 1/3 EV");
        assert_eq!(exposure_bias(0.0), "0 EV");
        assert_eq!(exposure_bias(-1.5), "\u{2212}1 1/2 EV");
        assert_eq!(exposure_bias(0.33), "+1/3 EV");
        assert_eq!(exposure_bias(0.3), "+0.3 EV");
    }

    #[test]
    fn exif_codes() {
        assert_eq!(metering_mode(5), "Multi-segment");
        assert_eq!(exposure_program(3), "Aperture priority");
        assert_eq!(flash(0), "Did not fire");
        assert_eq!(flash(16), "Did not fire, off");
        assert_eq!(flash(0x19), "Fired, auto");
        assert_eq!(flash(0x20), "No flash function");
        assert_eq!(metering_mode(77), "Unknown (0x4d)");
        assert_eq!(
            lens_specification(&LensSpecification {
                focal_min_mm: 16.0,
                focal_max_mm: 55.0,
                aperture_at_min: Some(2.8),
                aperture_at_max: Some(2.8),
            }),
            "16\u{2013}55 mm f/2.8"
        );
        assert_eq!(
            lens_specification(&LensSpecification {
                focal_min_mm: 18.0,
                focal_max_mm: 55.0,
                aperture_at_min: Some(2.8),
                aperture_at_max: Some(4.0),
            }),
            "18\u{2013}55 mm f/2.8\u{2013}4"
        );
        assert_eq!(
            capture_time("2019:01:24 14:03:03", Some("+01:00")),
            "2019-01-24 14:03:03 +01:00"
        );
        assert_eq!(
            gps_position(&GpsPosition {
                latitude: 40.7,
                longitude: -74.0,
                altitude_m: None
            }),
            "40.70000\u{b0} N, 74.00000\u{b0} W"
        );
    }

    #[test]
    fn fujifilm_recipe_values_match_exiftools_table() {
        let recipe = FujifilmRecipe {
            film_mode: Some(0x600),
            saturation: Some(0x0E0),
            ..FujifilmRecipe::default()
        };
        assert_eq!(film_simulation(&recipe).as_deref(), Some("Classic Chrome"));
        let acros = FujifilmRecipe {
            film_mode: Some(0),
            saturation: Some(0x501),
            ..FujifilmRecipe::default()
        };
        assert_eq!(film_simulation(&acros).as_deref(), Some("Acros + R filter"));
        assert_eq!(color(0x501), None);
        assert_eq!(color(0x0E0).as_deref(), Some("+4"));
        assert_eq!(grain(Some(64), None).as_deref(), Some("Strong"));
        assert_eq!(grain(Some(32), Some(32)).as_deref(), Some("Weak, large"));
        assert_eq!(grain(Some(48), None).as_deref(), Some("Strong, small"));
        assert_eq!(grain(Some(0), Some(16)).as_deref(), Some("Off"));
        assert_eq!(grain(None, Some(16)), None);
        assert_eq!(effect(64), "Strong");
        assert_eq!(white_balance_shift([-40, 60]), "R \u{2212}2, B +3");
        assert_eq!(white_balance_shift([32, 0]), "R +32, B 0 (camera units)");
        assert_eq!(tone(16), "\u{2212}1");
        assert_eq!(tone(-8), "+0.5");
        assert_eq!(tone(32), "\u{2212}2");
        assert_eq!(sharpness(3), "0");
        assert_eq!(sharpness(2), "\u{2212}2");
        assert_eq!(
            noise_reduction(Some(0x2E0), None).as_deref(),
            Some("\u{2212}4")
        );
        assert_eq!(noise_reduction(None, Some(0x100)), None);
        assert_eq!(clarity(-3000), "\u{2212}3");
        assert_eq!(white_balance(0xFF0, Some(5500)), "Kelvin, 5500 K");
        assert_eq!(white_balance(0xF02, None), "Custom 3");
        let manual = FujifilmRecipe {
            dynamic_range_setting: Some(1),
            development_dynamic_range: Some(100),
            ..FujifilmRecipe::default()
        };
        assert_eq!(dynamic_range(&manual).as_deref(), Some("DR 100 %"));
        let auto = FujifilmRecipe {
            dynamic_range_setting: Some(0),
            auto_dynamic_range: Some(200),
            ..FujifilmRecipe::default()
        };
        assert_eq!(dynamic_range(&auto).as_deref(), Some("DR Auto (200 %)"));
    }
}
