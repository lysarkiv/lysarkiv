//! The Fujifilm maker notes' image settings (the "recipe").
//!
//! The maker note starts with `FUJIFILM` and a little-endian offset to its
//! IFD; its offsets are relative to the note's own start and it is always
//! little-endian, whatever the enclosing TIFF's order. Tag ids and their
//! meanings come from ExifTool's published FujiFilm tag table, checked
//! against exiftool dumps (as a black box) of the reviewed fixtures.

use photo_metadata::FujifilmRecipe;

use super::tiff::Tiff;

const MAGIC: &[u8] = b"FUJIFILM";

const SHARPNESS: u16 = 0x1001;
const WHITE_BALANCE: u16 = 0x1002;
const SATURATION: u16 = 0x1003;
const COLOR_TEMPERATURE: u16 = 0x1005;
const WHITE_BALANCE_FINE_TUNE: u16 = 0x100a;
const NOISE_REDUCTION_BASIC: u16 = 0x100b;
const NOISE_REDUCTION: u16 = 0x100e;
const CLARITY: u16 = 0x100f;
const SHADOW_TONE: u16 = 0x1040;
const HIGHLIGHT_TONE: u16 = 0x1041;
const GRAIN_EFFECT_ROUGHNESS: u16 = 0x1047;
const COLOR_CHROME_EFFECT: u16 = 0x1048;
const GRAIN_EFFECT_SIZE: u16 = 0x104c;
const COLOR_CHROME_FX_BLUE: u16 = 0x104e;
const FILM_MODE: u16 = 0x1401;
const DYNAMIC_RANGE_SETTING: u16 = 0x1402;
const DEVELOPMENT_DYNAMIC_RANGE: u16 = 0x1403;
const AUTO_DYNAMIC_RANGE: u16 = 0x140b;

/// The recipe in a maker note, or `None` when it is not a Fujifilm note or
/// records none of the fields.
pub(crate) fn recipe(note: &[u8]) -> Option<FujifilmRecipe> {
    if !note.starts_with(MAGIC) {
        return None;
    }
    let tiff = Tiff::with_order(note, true);
    let ifd = tiff.ifd(tiff.u32_at(MAGIC.len())?)?;
    let u16_of = |tag| ifd.entry(tag).and_then(|entry| entry.uint16());
    let i32_of = |tag| ifd.entry(tag).and_then(|entry| entry.int32(0));
    let recipe = FujifilmRecipe {
        film_mode: u16_of(FILM_MODE),
        saturation: u16_of(SATURATION),
        grain_roughness: i32_of(GRAIN_EFFECT_ROUGHNESS),
        grain_size: i32_of(GRAIN_EFFECT_SIZE),
        color_chrome: i32_of(COLOR_CHROME_EFFECT),
        color_chrome_fx_blue: i32_of(COLOR_CHROME_FX_BLUE),
        white_balance: u16_of(WHITE_BALANCE),
        color_temperature: u16_of(COLOR_TEMPERATURE),
        white_balance_shift: ifd
            .entry(WHITE_BALANCE_FINE_TUNE)
            .filter(|entry| entry.count == 2)
            .and_then(|entry| Some([entry.int32(0)?, entry.int32(1)?])),
        highlight_tone: i32_of(HIGHLIGHT_TONE),
        shadow_tone: i32_of(SHADOW_TONE),
        sharpness: u16_of(SHARPNESS),
        noise_reduction: u16_of(NOISE_REDUCTION),
        noise_reduction_basic: u16_of(NOISE_REDUCTION_BASIC),
        clarity: i32_of(CLARITY),
        dynamic_range_setting: u16_of(DYNAMIC_RANGE_SETTING),
        development_dynamic_range: u16_of(DEVELOPMENT_DYNAMIC_RANGE),
        auto_dynamic_range: u16_of(AUTO_DYNAMIC_RANGE),
    };
    (!recipe.is_empty()).then_some(recipe)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tiff::build::{Field, Writer};
    use super::*;

    /// A Fujifilm maker note: magic, offset 12, then the IFD.
    pub(crate) fn note(fields: impl FnOnce(&Writer) -> Vec<Field>) -> Vec<u8> {
        let writer = Writer {
            little_endian: true,
        };
        let mut out = MAGIC.to_vec();
        out.extend(12_u32.to_le_bytes());
        let mut fields = fields(&writer);
        writer.ifd(&mut out, 0, &mut fields);
        out
    }

    /// The tags exiftool reports in Thomas's GFX 50R RAFs, written as the
    /// camera writes them (values only, no pixels).
    pub(crate) fn gfx_50r_recipe(writer: &Writer) -> Vec<Field> {
        vec![
            writer.field_u16(SHARPNESS, &[3]),
            writer.field_u16(WHITE_BALANCE, &[0]),
            writer.field_u16(SATURATION, &[0xe0]),
            writer.field_i32(WHITE_BALANCE_FINE_TUNE, &[-40, 60]),
            writer.field_u16(NOISE_REDUCTION, &[0x2e0]),
            writer.field_i32(SHADOW_TONE, &[0]),
            writer.field_i32(HIGHLIGHT_TONE, &[16]),
            writer.field_i32(GRAIN_EFFECT_ROUGHNESS, &[0]),
            writer.field_i32(COLOR_CHROME_EFFECT, &[64]),
            writer.field_u16(FILM_MODE, &[0]),
            writer.field_u16(DYNAMIC_RANGE_SETTING, &[1]),
            writer.field_u16(DEVELOPMENT_DYNAMIC_RANGE, &[100]),
        ]
    }

    /// The tags exiftool reports in Thomas's XF10 RAFs: no grain or Color
    /// Chrome tags, and a white balance shift not in steps of 20.
    pub(crate) fn xf10_recipe(writer: &Writer) -> Vec<Field> {
        vec![
            writer.field_u16(SHARPNESS, &[2]),
            writer.field_u16(WHITE_BALANCE, &[0]),
            writer.field_u16(SATURATION, &[0x100]),
            writer.field_i32(WHITE_BALANCE_FINE_TUNE, &[32, 0]),
            writer.field_u16(NOISE_REDUCTION, &[0x200]),
            writer.field_i32(SHADOW_TONE, &[-16]),
            writer.field_i32(HIGHLIGHT_TONE, &[16]),
            writer.field_u16(FILM_MODE, &[0x500]),
            writer.field_u16(DYNAMIC_RANGE_SETTING, &[1]),
            writer.field_u16(DEVELOPMENT_DYNAMIC_RANGE, &[100]),
        ]
    }

    #[test]
    fn reads_the_gfx_50r_recipe() {
        let recipe = recipe(&note(gfx_50r_recipe)).expect("recipe");
        assert_eq!(
            recipe,
            FujifilmRecipe {
                film_mode: Some(0),
                saturation: Some(0xe0),
                grain_roughness: Some(0),
                color_chrome: Some(64),
                white_balance: Some(0),
                white_balance_shift: Some([-40, 60]),
                highlight_tone: Some(16),
                shadow_tone: Some(0),
                sharpness: Some(3),
                noise_reduction: Some(0x2e0),
                dynamic_range_setting: Some(1),
                development_dynamic_range: Some(100),
                ..FujifilmRecipe::default()
            }
        );
        use photo_metadata::labels;
        assert_eq!(
            labels::film_simulation(&recipe).as_deref(),
            Some("Provia/Standard")
        );
        assert_eq!(labels::color(0xe0).as_deref(), Some("+4"));
        assert_eq!(labels::white_balance_shift([-40, 60]), "R \u{2212}2, B +3");
        assert_eq!(labels::tone(16), "\u{2212}1");
    }

    #[test]
    fn reads_the_xf10_recipe_without_grain_or_color_chrome() {
        let recipe = recipe(&note(xf10_recipe)).expect("recipe");
        assert_eq!(recipe.film_mode, Some(0x500));
        assert_eq!(recipe.grain_roughness, None);
        assert_eq!(recipe.color_chrome, None);
        assert_eq!(recipe.white_balance_shift, Some([32, 0]));
        assert_eq!(recipe.shadow_tone, Some(-16));
        assert_eq!(photo_metadata::labels::tone(-16), "+1");
    }

    #[test]
    fn reads_newer_grain_size_clarity_and_fx_blue() {
        let recipe = recipe(&note(|writer| {
            vec![
                writer.field_i32(GRAIN_EFFECT_ROUGHNESS, &[64]),
                writer.field_u16(GRAIN_EFFECT_SIZE, &[32]),
                writer.field_i32(COLOR_CHROME_FX_BLUE, &[32]),
                writer.field_i32(CLARITY, &[-3000]),
                writer.field_u16(WHITE_BALANCE, &[0xff0]),
                writer.field_u16(COLOR_TEMPERATURE, &[5500]),
                writer.field_u16(SATURATION, &[0x501]),
            ]
        }))
        .expect("recipe");
        assert_eq!(recipe.grain_size, Some(32));
        assert_eq!(recipe.color_chrome_fx_blue, Some(32));
        assert_eq!(recipe.clarity, Some(-3000));
        assert_eq!(recipe.color_temperature, Some(5500));
        assert_eq!(
            photo_metadata::labels::grain(recipe.grain_roughness, recipe.grain_size).as_deref(),
            Some("Strong, large")
        );
    }

    #[test]
    fn foreign_empty_and_malformed_notes_have_no_recipe() {
        assert_eq!(recipe(b""), None);
        assert_eq!(recipe(b"Nikon\0\x02\x10\0\0"), None);
        assert_eq!(recipe(&note(|_| Vec::new())), None);
        let mut wrong_type = note(|writer| vec![writer.field_ascii(FILM_MODE, "x")]);
        assert_eq!(recipe(&wrong_type), None);
        wrong_type.truncate(14);
        assert_eq!(recipe(&wrong_type), None);
        // An entry count past the limit, and an offset past the end.
        let mut huge = MAGIC.to_vec();
        huge.extend(12_u32.to_le_bytes());
        huge.extend(0xffff_u16.to_le_bytes());
        assert_eq!(recipe(&huge), None);
        let mut far = MAGIC.to_vec();
        far.extend(u32::MAX.to_le_bytes());
        assert_eq!(recipe(&far), None);
    }
}
