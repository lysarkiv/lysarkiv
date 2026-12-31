//! Camera profiles (#254): the colour data of a DNG camera profile (a
//! `.dcp` file, read by the `camera-profiles` crate) and its evaluation as
//! the Profile stage of the final pass.
//!
//! Everything here follows Adobe's public DNG specification (1.7.1.0,
//! chapter 6, "Mapping Camera Color Space to CIE XYZ Space", and the
//! profile tags of chapter 4); no other raw converter's code was used.
//!
//! Where the stage sits. Development gives white-balanced camera RGB
//! through Lysarkiv's own camera matrix `M` (linear Rec. 709, D65; see
//! `raw_loader::CameraWhiteBalance`). The profile replaces that colour
//! rendering in the final pass:
//!
//! 1. **Matrices** (after lens vignetting, before exposure): the working
//!    pixel is taken back to white-balanced camera RGB (`M⁻¹`), through the
//!    profile's forward matrix (interpolated for the white balance) to XYZ
//!    D50, or, without forward matrices, through the inverse colour matrix
//!    and a linear Bradford adaptation to D50, and on to linear ProPhoto
//!    RGB (the spec's RIMM space). One 3×3 matrix, [`ProfileStage::input`],
//!    does all of it; its rows are normalised so a neutral stays neutral.
//! 2. **HueSatMap** in ProPhoto RGB, the two tables blended by the same
//!    weight as the matrices; then back to the working space
//!    ([`PROPHOTO_TO_WORKING`], linear Bradford D50 → D65), times
//!    `2^BaselineExposureOffset`.
//! 3. **LookTable** after exposure and the tone controls (the spec's "after
//!    any exposure compensation and/or fill light stages, but before any
//!    tone curve stage"), again in ProPhoto RGB.
//! 4. **ProfileToneCurve**, when the profile has one, replaces the
//!    process's base tone curve (#55), applied the same hue-preserving way
//!    (to the largest and smallest channel, the middle one following), in
//!    ProPhoto RGB. Without one (Adobe Standard has none) the base curve
//!    stays: it plays the part of a converter's default curve.
//!
//! The spec does not define the HSV transform; this uses the standard
//! hexcone model (`V = max`, `S = (max − min) / max`, hue in sixths). The
//! spec clips the mapped value at 1 for standard-dynamic-range profiles;
//! Lysarkiv keeps scene values above 1 (highlight headroom the tone controls
//! and the curve roll off), so `V` is only clamped for the table lookup.
//! A pixel whose smallest channel is negative (outside ProPhoto) has a
//! saturation above 1: it may not be pushed further out.
//!
//! [`ProfileStage`] mirrors `profile.wgsl` operation for operation.

use std::fmt;

use crate::tone::{LUMINANCE, TONE_INPUT_MAX};
use crate::white_balance::{Chromaticity, TemperatureTint};

/// A row-major 3×3 matrix.
pub type Matrix3 = [[f32; 3]; 3];

/// Samples of a profile tone curve, at inputs `0, 1/1024, …, 1`.
pub const PROFILE_TONE_SAMPLES: usize = 1025;
/// The most entries one HSV table may have (the spec sets no limit; real
/// profiles have under 70 000).
pub const PROFILE_TABLE_MAX_ENTRIES: usize = 1 << 20;
/// The most points a profile tone curve may have.
pub const PROFILE_CURVE_MAX_POINTS: usize = 8192;
/// The width of the profile texture the GPU reads its tables from.
pub const PROFILE_TEXTURE_WIDTH: usize = 1024;
/// Floats of [`ProfileStage::uniform`].
pub const PROFILE_UNIFORM_LEN: usize = 32;

/// Linear Rec. 709 (D65) to linear ProPhoto RGB (D50), through XYZ with a
/// linear Bradford adaptation; rows sum to 1.
pub const WORKING_TO_PROPHOTO: Matrix3 = [
    [0.529_280_4, 0.330_153, 0.140_566_6],
    [0.098_366_22, 0.873_464, 0.028_169_824],
    [0.016_875_341, 0.117_659_41, 0.865_465_2],
];
/// The inverse of [`WORKING_TO_PROPHOTO`].
pub const PROPHOTO_TO_WORKING: Matrix3 = [
    [2.034_367_5, -0.727_634_5, -0.306_733_07],
    [-0.228_826_8, 1.231_753_4, -0.002_926_598],
    [-0.008_558_424, -0.153_268_2, 1.161_826_6],
];

/// CIE D50, the profile connection space's white.
const D50: Chromaticity = Chromaticity::new(0.3457, 0.3585);
/// ProPhoto (ROMM) primaries: red, green, blue.
const PROPHOTO_PRIMARIES: [Chromaticity; 3] = [
    Chromaticity::new(0.7347, 0.2653),
    Chromaticity::new(0.1596, 0.8404),
    Chromaticity::new(0.0366, 0.0001),
];
/// The linear Bradford cone response matrix.
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// Why profile data was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    /// The profile has no colour matrix.
    MissingColorMatrix,
    /// A matrix has a value that is not finite or is singular.
    InvalidMatrix(&'static str),
    /// An HSV table's dimensions are outside the spec's ranges, too large,
    /// or do not match its data.
    InvalidTable(&'static str),
    /// The tone curve is not a strictly increasing set of at least two
    /// finite points with `x` in `0..=1`.
    InvalidToneCurve,
    /// A value that must be finite is not.
    NotFinite(&'static str),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingColorMatrix => formatter.write_str("the profile has no colour matrix"),
            Self::InvalidMatrix(which) => write!(formatter, "{which} is not a usable matrix"),
            Self::InvalidTable(which) => write!(formatter, "{which} is not a usable HSV table"),
            Self::InvalidToneCurve => formatter.write_str("the profile tone curve is not usable"),
            Self::NotFinite(which) => write!(formatter, "{which} is not finite"),
        }
    }
}

impl std::error::Error for ProfileError {}

/// A hue/saturation/value mapping table (ProfileHueSatMap or
/// ProfileLookTable): per entry, a hue shift in degrees, a saturation
/// scale and a value scale, stored with value outermost, then hue, then
/// saturation.
#[derive(Clone, Debug, PartialEq)]
pub struct HsvTable {
    hue: u32,
    saturation: u32,
    value: u32,
    srgb_value: bool,
    entries: Vec<[f32; 3]>,
}

impl HsvTable {
    /// `dims` are the hue, saturation and value divisions; `srgb_value`
    /// the encoding tag's value 1 (sRGB-encode `V` before indexing a table
    /// with more than one value division).
    pub fn new(
        dims: [u32; 3],
        srgb_value: bool,
        entries: Vec<[f32; 3]>,
        which: &'static str,
    ) -> Result<Self, ProfileError> {
        let [hue, saturation, value] = dims;
        if hue < 1 || saturation < 2 || value < 1 {
            return Err(ProfileError::InvalidTable(which));
        }
        let count = (hue as u128) * (saturation as u128) * (value as u128);
        if count > PROFILE_TABLE_MAX_ENTRIES as u128 || count != entries.len() as u128 {
            return Err(ProfileError::InvalidTable(which));
        }
        if entries.iter().flatten().any(|value| !value.is_finite()) {
            return Err(ProfileError::NotFinite(which));
        }
        Ok(Self {
            hue,
            saturation,
            value,
            srgb_value,
            entries,
        })
    }

    /// Hue, saturation and value divisions.
    pub fn dims(&self) -> [u32; 3] {
        [self.hue, self.saturation, self.value]
    }

    pub fn srgb_value(&self) -> bool {
        self.srgb_value
    }

    pub fn entries(&self) -> &[[f32; 3]] {
        &self.entries
    }

    fn entry(&self, value: u32, hue: u32, saturation: u32) -> [f32; 3] {
        self.entries[((value * self.hue + hue) * self.saturation + saturation) as usize]
    }

    /// The table's trilinear interpolation at hue `hue` (in sixths,
    /// `0..6`), saturation and value; hue wraps around.
    pub fn lookup(&self, hue: f32, saturation: f32, value: f32) -> [f32; 3] {
        let hue_scaled = hue * (self.hue as f32 / 6.0);
        let hue_floor = hue_scaled.floor();
        let hue_fraction = hue_scaled - hue_floor;
        let h0 = (hue_floor.max(0.0) as u32) % self.hue;
        let h1 = (h0 + 1) % self.hue;
        let saturation_scaled = saturation.clamp(0.0, 1.0) * (self.saturation - 1) as f32;
        let s0 = (saturation_scaled.floor() as u32).min(self.saturation - 2);
        let saturation_fraction = saturation_scaled - s0 as f32;
        let (v0, v1, value_fraction) = if self.value > 1 {
            let mut index = value.clamp(0.0, 1.0);
            if self.srgb_value {
                index = srgb_encode(index);
            }
            let value_scaled = index * (self.value - 1) as f32;
            let v0 = (value_scaled.floor() as u32).min(self.value - 2);
            (v0, v0 + 1, value_scaled - v0 as f32)
        } else {
            (0, 0, 0.0)
        };
        let plane = |v: u32| {
            let at = |h: u32| {
                let low = self.entry(v, h, s0);
                let high = self.entry(v, h, s0 + 1);
                std::array::from_fn::<f32, 3, _>(|c| {
                    low[c] + (high[c] - low[c]) * saturation_fraction
                })
            };
            let (a, b) = (at(h0), at(h1));
            std::array::from_fn::<f32, 3, _>(|c| a[c] + (b[c] - a[c]) * hue_fraction)
        };
        let (low, high) = (plane(v0), plane(v1));
        std::array::from_fn(|c| low[c] + (high[c] - low[c]) * value_fraction)
    }
}

/// The sRGB encoding curve (IEC 61966-2-1), its power segment continued
/// above 1.
fn srgb_encode(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// The inverse of [`srgb_encode`], likewise continued above 1.
fn srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// One calibration of a profile: its illuminant (an EXIF LightSource
/// code), colour matrix (XYZ to camera) and optional forward matrix
/// (white-balanced camera to XYZ D50).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileCalibration {
    pub illuminant: u16,
    pub color_matrix: Matrix3,
    pub forward_matrix: Option<Matrix3>,
}

/// The parts of a camera profile, as read from its tags.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ProfileParts {
    /// ProfileName.
    pub name: String,
    /// UniqueCameraModel: the camera the profile is for.
    pub camera_model: String,
    /// One or two calibrations (the spec's third illuminant is not read).
    pub calibrations: Vec<ProfileCalibration>,
    /// ProfileHueSatMapData1 and 2: none, one (used at every white
    /// balance) or one per calibration.
    pub hue_sat_maps: Vec<HsvTable>,
    pub look_table: Option<HsvTable>,
    /// ProfileToneCurve points `(x, y)`, linear, `x` strictly increasing
    /// from 0 to 1.
    pub tone_curve: Option<Vec<[f32; 2]>>,
    /// BaselineExposureOffset in EV.
    pub baseline_exposure_offset: f32,
    /// DefaultBlackRender: 0 Auto, 1 None (read and reported only).
    pub default_black_render: Option<u32>,
    /// ProfileEmbedPolicy: 0 allow copying, 1 embed if used, 2 never
    /// embed, 3 no restrictions.
    pub embed_policy: Option<u32>,
    pub copyright: Option<String>,
}

/// A validated camera profile, with its tone curve sampled.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraProfile {
    parts: ProfileParts,
    tone_samples: Option<Vec<f32>>,
}

impl CameraProfile {
    pub fn new(parts: ProfileParts) -> Result<Self, ProfileError> {
        if parts.calibrations.is_empty() {
            return Err(ProfileError::MissingColorMatrix);
        }
        for calibration in &parts.calibrations {
            check_matrix(&calibration.color_matrix, "a colour matrix", true)?;
            if let Some(forward) = &calibration.forward_matrix {
                check_matrix(forward, "a forward matrix", true)?;
            }
        }
        if parts.calibrations.len() > 2 {
            return Err(ProfileError::InvalidMatrix("a third calibration"));
        }
        let forward = parts
            .calibrations
            .iter()
            .filter(|calibration| calibration.forward_matrix.is_some())
            .count();
        if forward != 0 && forward != parts.calibrations.len() {
            return Err(ProfileError::InvalidMatrix("a forward matrix"));
        }
        match parts.hue_sat_maps.as_slice() {
            [] | [_] => {}
            [first, second] => {
                if first.dims() != second.dims()
                    || first.srgb_value != second.srgb_value
                    || parts.calibrations.len() != 2
                {
                    return Err(ProfileError::InvalidTable("ProfileHueSatMapData2"));
                }
            }
            _ => return Err(ProfileError::InvalidTable("ProfileHueSatMapData")),
        }
        if !parts.baseline_exposure_offset.is_finite()
            || parts.baseline_exposure_offset.abs() > 10.0
        {
            return Err(ProfileError::NotFinite("BaselineExposureOffset"));
        }
        let tone_samples = match &parts.tone_curve {
            Some(points) => Some(sample_tone_curve(points)?),
            None => None,
        };
        Ok(Self {
            parts,
            tone_samples,
        })
    }

    pub fn parts(&self) -> &ProfileParts {
        &self.parts
    }

    pub fn name(&self) -> &str {
        &self.parts.name
    }

    pub fn camera_model(&self) -> &str {
        &self.parts.camera_model
    }

    /// The tone curve sampled at [`PROFILE_TONE_SAMPLES`] even inputs.
    pub fn tone_samples(&self) -> Option<&[f32]> {
        self.tone_samples.as_deref()
    }

    /// The weight of the first calibration for a camera neutral (camera
    /// RGB of a neutral under the scene's light, the inverse of the white
    /// balance multipliers): the spec's iteration, from a guess of D50, of
    /// `xy → weight → colour matrix → XYZ of the neutral → xy`; the weight
    /// is linear in inverse correlated colour temperature between the two
    /// calibration illuminants, and 1 or 0 outside them. A profile with one
    /// calibration, or with an illuminant whose temperature is unknown,
    /// uses the first.
    pub fn weight_for_neutral(&self, neutral: [f64; 3]) -> f64 {
        let [first, second] = match self.parts.calibrations.as_slice() {
            [first, second] => [first, second],
            _ => return 1.0,
        };
        let (Some(t1), Some(t2)) = (
            illuminant_temperature(first.illuminant),
            illuminant_temperature(second.illuminant),
        ) else {
            return 1.0;
        };
        if (t1 - t2).abs() < 1.0 {
            return 1.0;
        }
        white_of_neutral(
            (&widen(&first.color_matrix), t1),
            (&widen(&second.color_matrix), t2),
            neutral,
        )
        .1
    }

    /// The camera-to-XYZ D50 matrix for white-balanced camera RGB (the
    /// camera values divided by the neutral), at `weight`.
    fn balanced_to_xyz(&self, neutral: [f64; 3], weight: f64) -> Option<[[f64; 3]; 3]> {
        let calibrations = &self.parts.calibrations;
        let pick = |matrix: fn(&ProfileCalibration) -> Option<Matrix3>| -> Option<[[f64; 3]; 3]> {
            let first = widen(&matrix(&calibrations[0])?);
            Some(match calibrations.get(1) {
                Some(second) => blend(&first, &widen(&matrix(second)?), weight),
                None => first,
            })
        };
        if let Some(forward) = pick(|calibration| calibration.forward_matrix) {
            return Some(forward);
        }
        let color = pick(|calibration| Some(calibration.color_matrix))?;
        color_balanced_to_xyz(&color, neutral)
    }

    /// The profile's tables packed for the GPU, one RGBA texel per entry:
    /// the HueSatMap(s), the LookTable, then the tone curve's samples in
    /// red; and the offsets [`ProfileStage::uniform`] names.
    pub fn texels(&self) -> Vec<[f32; 4]> {
        let mut texels = Vec::with_capacity(self.layout().total);
        let tables = self
            .parts
            .hue_sat_maps
            .iter()
            .chain(self.parts.look_table.iter());
        for table in tables {
            texels.extend(table.entries.iter().map(|[h, s, v]| [*h, *s, *v, 0.0]));
        }
        if let Some(samples) = &self.tone_samples {
            texels.extend(samples.iter().map(|value| [*value, 0.0, 0.0, 0.0]));
        }
        texels
    }

    fn layout(&self) -> Layout {
        let maps = &self.parts.hue_sat_maps;
        let map_len = maps.first().map_or(0, |table| table.entries.len());
        let second_map = if maps.len() == 2 { map_len } else { 0 };
        let look = map_len + second_map;
        let curve = look
            + self
                .parts
                .look_table
                .as_ref()
                .map_or(0, |t| t.entries.len());
        let total = curve + self.tone_samples.as_ref().map_or(0, Vec::len);
        Layout {
            second_map,
            look,
            curve,
            total,
        }
    }
}

/// The DNG specification's iteration for the white of a camera neutral
/// between two calibrations `(colour matrix, temperature)`: from a guess
/// of D50, `xy → weight → colour matrix → XYZ of the neutral → xy`, the
/// weight of `first` linear in inverse correlated colour temperature and
/// clamped to `0..=1`. Returns the white and the weight.
fn white_of_neutral(
    first: (&[[f64; 3]; 3], f64),
    second: (&[[f64; 3]; 3], f64),
    neutral: [f64; 3],
) -> (Chromaticity, f64) {
    let (t1, t2) = (first.1, second.1);
    let weight_at = |xy: Chromaticity| {
        let temperature = f64::from(TemperatureTint::from_chromaticity(xy).temperature_k);
        ((1.0 / temperature - 1.0 / t2) / (1.0 / t1 - 1.0 / t2)).clamp(0.0, 1.0)
    };
    let mut xy = D50;
    let mut weight = weight_at(xy);
    for _ in 0..30 {
        let matrix = blend(first.0, second.0, weight);
        let Some(inverse) = invert(&matrix) else {
            break;
        };
        let Some(next) = Chromaticity::from_xyz(apply(&inverse, neutral)) else {
            break;
        };
        let converged = (next.x - xy.x).abs() < 1e-7 && (next.y - xy.y).abs() < 1e-7;
        xy = next;
        weight = weight_at(xy);
        if converged {
            break;
        }
    }
    (xy, weight)
}

/// White-balanced camera RGB (the camera values divided by `neutral`) to
/// XYZ D50 through the inverse of the colour matrix `color` and a linear
/// Bradford adaptation from the neutral's white to D50, scaled so the
/// neutral has `Y = 1`.
fn color_balanced_to_xyz(color: &[[f64; 3]; 3], neutral: [f64; 3]) -> Option<[[f64; 3]; 3]> {
    let camera_to_xyz = invert(color)?;
    let white = Chromaticity::from_xyz(apply(&camera_to_xyz, neutral))?;
    let adapted = multiply(&bradford(white, D50)?, &camera_to_xyz);
    let balanced: [[f64; 3]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|k| adapted[row][k] * neutral[k]));
    let luminance: f64 = balanced[1].iter().sum();
    (luminance.is_finite() && luminance > 1e-9)
        .then(|| balanced.map(|row| row.map(|value| value / luminance)))
}

/// A camera's own colour calibration in the DNG specification's model
/// (chapter 6, "Mapping Camera Color Space to CIE XYZ Space"), for a photo
/// developed without a camera profile: one or two colour matrices (XYZ to
/// camera) with the temperatures of their illuminants, or (DNG 1.6, see
/// [`Self::from_dng`]) three, weighted by the whites of their illuminants.
///
/// The white balance picks the matrix: the camera neutral's white is found
/// by [`CameraProfile::weight_for_neutral`]'s iteration, the two matrices
/// are blended by inverse temperature, and the blended matrix's inverse
/// takes white-balanced camera RGB to XYZ, adapted from the white to D50
/// with linear Bradford (as a profile without forward matrices binds, see
/// [`ProfileStage::bind`]). From there it goes to working RGB through
/// linear ProPhoto RGB, so a neutral stays neutral.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraCalibrations {
    first: ([[f64; 3]; 3], f64),
    second: Option<([[f64; 3]; 3], f64)>,
    third: Option<Triple>,
}

/// One calibration of a DNG's own colour for
/// [`CameraCalibrations::from_dng`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IlluminantCalibration {
    /// The EXIF LightSource code (`CalibrationIlluminant`).
    pub illuminant: u16,
    /// The illuminant's white from `IlluminantData` when the code is 255
    /// ("other"); ignored for the other codes.
    pub white: Option<Chromaticity>,
    /// The colour matrix (XYZ to camera), with any balance and camera
    /// calibration already folded in.
    pub color_matrix: Matrix3,
}

/// The DNG 1.6 triple-illuminant model: three colour matrices and the
/// points of their illuminants in the SDK's weighting space.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Triple {
    matrices: [[[f64; 3]; 3]; 3],
    points: [[f64; 2]; 3],
}

impl CameraCalibrations {
    /// The model of up to two calibrations `(EXIF LightSource code, colour
    /// matrix)`. A second calibration is used only when both illuminants
    /// have a known temperature at least 1 K apart; otherwise the first is
    /// used at every white balance. `None` without a calibration or when a
    /// matrix is not finite and invertible.
    pub fn new(calibrations: &[(u16, Matrix3)]) -> Option<Self> {
        let temperatures: Vec<Option<f64>> = calibrations
            .iter()
            .map(|(code, _)| illuminant_temperature(*code))
            .collect();
        Self::from_pairs(calibrations, &temperatures)
    }

    /// The model of a DNG's own calibrations, in the file's order, as the
    /// DNG SDK builds it (DNG 1.6, chapter 6). With one or two
    /// calibrations it is [`Self::new`], except that an "other"
    /// illuminant (code 255) takes its temperature from its `white`. With
    /// three, when the first two would make a dual model and every
    /// illuminant has a white (a standard one, or `white` for code 255),
    /// the matrices are weighted by how close the scene's white is to each
    /// illuminant in temperature and tint, as the SDK's
    /// `CalculateTripleIlluminantWeights` does; otherwise the third is
    /// dropped.
    pub fn from_dng(calibrations: &[IlluminantCalibration]) -> Option<Self> {
        let white_of = |calibration: &IlluminantCalibration| match calibration.illuminant {
            OTHER_ILLUMINANT => calibration.white,
            code => Some(standard_illuminant_white(code)),
        };
        let pairs: Vec<(u16, Matrix3)> = calibrations
            .iter()
            .take(2)
            .map(|calibration| (calibration.illuminant, calibration.color_matrix))
            .collect();
        let temperature_of = |calibration: &IlluminantCalibration| match calibration.illuminant {
            OTHER_ILLUMINANT => calibration
                .white
                .map(|white| f64::from(TemperatureTint::from_chromaticity(white).temperature_k)),
            code => illuminant_temperature(code),
        };
        let mut model = Self::from_pairs(
            &pairs,
            &calibrations
                .iter()
                .take(2)
                .map(temperature_of)
                .collect::<Vec<_>>(),
        )?;
        let (Some((second, _)), Some(third)) = (model.second, calibrations.get(2)) else {
            return Some(model);
        };
        check_matrix(&third.color_matrix, "a colour matrix", true).ok()?;
        let whites: Option<Vec<Chromaticity>> = calibrations[..3].iter().map(white_of).collect();
        if let Some(whites) = whites {
            model.third = Some(Triple {
                matrices: [
                    widen(&calibrations[0].color_matrix),
                    second,
                    widen(&third.color_matrix),
                ],
                points: [0, 1, 2].map(|index| triple_point(whites[index])),
            });
        }
        Some(model)
    }

    /// [`Self::new`] with the temperatures given rather than looked up.
    fn from_pairs(calibrations: &[(u16, Matrix3)], temperatures: &[Option<f64>]) -> Option<Self> {
        let usable = |index: usize| {
            let (_, matrix) = calibrations.get(index)?;
            check_matrix(matrix, "a colour matrix", true).ok()?;
            Some((widen(matrix), temperatures.get(index).copied().flatten()))
        };
        let (first, first_temperature) = usable(0)?;
        let second = match calibrations.get(1) {
            Some(_) => {
                let (second, second_temperature) = usable(1)?;
                match (first_temperature, second_temperature) {
                    (Some(t1), Some(t2)) if (t1 - t2).abs() >= 1.0 => Some((second, t2)),
                    _ => None,
                }
            }
            None => None,
        };
        Some(Self {
            first: (first, first_temperature.unwrap_or(6504.0)),
            second,
            third: None,
        })
    }

    /// Whether the model blends two calibrations.
    pub fn is_dual(&self) -> bool {
        self.second.is_some() && self.third.is_none()
    }

    /// Whether the model blends three calibrations (DNG 1.6).
    pub fn is_triple(&self) -> bool {
        self.third.is_some()
    }

    /// The white of a camera neutral (camera RGB of a neutral under the
    /// scene's light) and the colour matrix there.
    fn solve(&self, neutral: [f64; 3]) -> Option<(Chromaticity, [[f64; 3]; 3])> {
        if let Some(triple) = &self.third {
            let white = triple.white_of_neutral(neutral)?;
            return Some((white, triple.color_matrix(white)));
        }
        let (white, weight) = self.solve_dual(neutral)?;
        Some((white, self.color_matrix(weight)))
    }

    /// [`Self::solve`] for one or two calibrations, with the first
    /// calibration's weight.
    fn solve_dual(&self, neutral: [f64; 3]) -> Option<(Chromaticity, f64)> {
        match &self.second {
            Some((second, t2)) => Some(white_of_neutral(
                (&self.first.0, self.first.1),
                (second, *t2),
                neutral,
            )),
            None => Some((
                Chromaticity::from_xyz(apply(&invert(&self.first.0)?, neutral))?,
                1.0,
            )),
        }
    }

    /// The colour matrix at the first calibration's `weight`.
    fn color_matrix(&self, weight: f64) -> [[f64; 3]; 3] {
        match &self.second {
            Some((second, _)) => blend(&self.first.0, second, weight),
            None => self.first.0,
        }
    }

    /// The first calibration's weight for the white `white`.
    fn weight_for_white(&self, white: Chromaticity) -> f64 {
        match &self.second {
            Some((_, t2)) => {
                let t1 = self.first.1;
                let temperature =
                    f64::from(TemperatureTint::from_chromaticity(white).temperature_k);
                ((1.0 / temperature - 1.0 / t2) / (1.0 / t1 - 1.0 / t2)).clamp(0.0, 1.0)
            }
            None => 1.0,
        }
    }

    /// The white (chromaticity) a camera neutral stands for; `None` when a
    /// matrix is singular or the neutral maps to no chromaticity.
    pub fn white_for_neutral(&self, neutral: [f64; 3]) -> Option<Chromaticity> {
        self.solve(neutral).map(|(white, _)| white)
    }

    /// The camera neutral of the white `white` at luminance `Y = 1`: its
    /// XYZ through the colour matrix blended for its temperature. The
    /// inverse of [`Self::white_for_neutral`].
    pub fn neutral_for_white(&self, white: Chromaticity) -> [f64; 3] {
        if let Some(triple) = &self.third {
            return apply(&triple.color_matrix(white), white.xyz());
        }
        apply(
            &self.color_matrix(self.weight_for_white(white)),
            white.xyz(),
        )
    }

    /// The matrix that takes camera RGB white-balanced for `neutral` (the
    /// camera values divided by it) to working RGB (linear Rec. 709, D65);
    /// `None` when a matrix is singular.
    pub fn balanced_to_working(&self, neutral: [f64; 3]) -> Option<[[f64; 3]; 3]> {
        let (_, color) = self.solve(neutral)?;
        let balanced_to_xyz = color_balanced_to_xyz(&color, neutral)?;
        let to_prophoto = multiply(&xyz_d50_to_prophoto()?, &balanced_to_xyz);
        let mut normalised = [[0.0_f64; 3]; 3];
        for (row, values) in to_prophoto.iter().enumerate() {
            let sum: f64 = values.iter().sum();
            if !sum.is_finite() || sum.abs() < 1e-9 {
                return None;
            }
            normalised[row] = values.map(|value| value / sum);
        }
        Some(multiply(&widen(&PROPHOTO_TO_WORKING), &normalised))
    }
}

impl Triple {
    /// The SDK's `CalculateTripleIlluminantWeights`: inverse squared
    /// distances to the three illuminants, normalised, smoothed, small
    /// weights suppressed, renormalised.
    fn weights(&self, white: Chromaticity) -> [f64; 3] {
        let point = triple_point(white);
        let inverse = self.points.map(|other| {
            let distance = (point[0] - other[0]).powi(2) + (point[1] - other[1]).powi(2);
            1.0 / (distance + 1e-8)
        });
        let sum: f64 = inverse.iter().sum();
        let smoothed = inverse.map(|weight| {
            let weight = weight / sum;
            let weight = weight * weight * (3.0 - 2.0 * weight);
            ((weight - 0.02) / 0.98).clamp(0.0, 1.0)
        });
        let sum: f64 = smoothed.iter().sum();
        let (w1, w2) = (smoothed[0] / sum, smoothed[1] / sum);
        [w1, w2, (1.0 - w1 - w2).max(0.0)]
    }

    fn color_matrix(&self, white: Chromaticity) -> [[f64; 3]; 3] {
        let weights = self.weights(white);
        std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                (0..3)
                    .map(|index| weights[index] * self.matrices[index][row][column])
                    .sum()
            })
        })
    }

    /// The SDK's `NeutralToXY`: from D50, take the white the neutral maps
    /// to through the matrix weighted for the last estimate; stop when it
    /// moves less than 1e-7 in `x + y`, and average the last two estimates
    /// when 30 passes do not settle (a two-value oscillation).
    fn white_of_neutral(&self, neutral: [f64; 3]) -> Option<Chromaticity> {
        const PASSES: usize = 30;
        let mut last = D50;
        for pass in 0..PASSES {
            let inverse = invert(&self.color_matrix(last))?;
            let mut next = Chromaticity::from_xyz(apply(&inverse, neutral))?;
            if (next.x - last.x).abs() + (next.y - last.y).abs() < 1e-7 {
                return Some(next);
            }
            if pass == PASSES - 1 {
                next = Chromaticity::new(0.5 * (last.x + next.x), 0.5 * (last.y + next.y));
            }
            last = next;
        }
        Some(last)
    }
}

/// A white's point in the SDK's triple-illuminant weighting space: tint
/// over 200 across, and 1500 K over the temperature (at most 1) up.
fn triple_point(white: Chromaticity) -> [f64; 2] {
    let balance = TemperatureTint::from_chromaticity(white);
    [
        f64::from(balance.tint) / 200.0,
        (1500.0 / f64::from(balance.temperature_k)).min(1.0),
    ]
}

/// The EXIF LightSource code for "other", whose white a DNG gives in
/// `IlluminantData`.
const OTHER_ILLUMINANT: u16 = 255;

/// The white of a standard EXIF LightSource code as the DNG SDK sets it
/// (`dng_illuminant_data`); D50 for unknown and unlisted codes.
fn standard_illuminant_white(code: u16) -> Chromaticity {
    let (x, y) = match code {
        3 | 17 => (0.4476, 0.4074),
        24 => {
            return TemperatureTint::new(3200.0, 0.0).chromaticity();
        }
        18 => (0.348_483, 0.351_747),
        19 => (0.310_061, 0.316_150),
        1 | 4 | 9 | 20 => (0.3324, 0.3474),
        10 | 21 => (0.3127, 0.3290),
        11 | 22 => (0.2990, 0.3149),
        12 => (0.313_10, 0.337_27),
        13 => (0.345_88, 0.358_75),
        14 => (0.374_17, 0.372_81),
        2 => (0.372_08, 0.375_29),
        15 => (0.409_10, 0.394_30),
        16 => (0.440_18, 0.403_29),
        _ => return D50,
    };
    Chromaticity::new(x, y)
}

struct Layout {
    /// The second HueSatMap's offset, or 0 when there is one map.
    second_map: usize,
    look: usize,
    curve: usize,
    total: usize,
}

fn check_matrix(
    matrix: &Matrix3,
    which: &'static str,
    invertible: bool,
) -> Result<(), ProfileError> {
    if matrix.iter().flatten().any(|value| !value.is_finite()) {
        return Err(ProfileError::NotFinite(which));
    }
    if invertible && invert(&widen(matrix)).is_none() {
        return Err(ProfileError::InvalidMatrix(which));
    }
    Ok(())
}

/// The correlated colour temperature of an EXIF LightSource code (the
/// standard illuminants' published values; the fluorescent classes at the
/// middle of their EXIF ranges); `None` for unknown, other and the codes
/// with no single temperature.
pub fn illuminant_temperature(code: u16) -> Option<f64> {
    Some(match code {
        1 | 4 | 9 => 5500.0,
        2 | 14 => 4150.0,
        3 => 2850.0,
        10 => 6500.0,
        11 => 7500.0,
        12 => 6400.0,
        13 => 5000.0,
        15 => 3450.0,
        16 => 2940.0,
        17 => 2856.0,
        18 => 4874.0,
        19 => 6774.0,
        20 => 5503.0,
        21 => 6504.0,
        22 => 7504.0,
        23 => 5003.0,
        24 => 3200.0,
        _ => return None,
    })
}

/// A natural cubic spline through the curve's points (the spec asks for
/// cubic spline interpolation), sampled at [`PROFILE_TONE_SAMPLES`] even
/// inputs and clamped to `0..=1`. The spec requires SDR curves to run from
/// (0, 0) to (1, 1), but some shipped profiles end short of `x = 1` (at
/// 1.0 output); outside the points the curve holds its end values.
fn sample_tone_curve(points: &[[f32; 2]]) -> Result<Vec<f32>, ProfileError> {
    let valid = points.len() >= 2
        && points.len() <= PROFILE_CURVE_MAX_POINTS
        && points.iter().flatten().all(|value| value.is_finite())
        && points[0][0] >= 0.0
        && points[points.len() - 1][0] <= 1.0
        && points.windows(2).all(|pair| pair[1][0] > pair[0][0]);
    if !valid {
        return Err(ProfileError::InvalidToneCurve);
    }
    let x: Vec<f64> = points.iter().map(|point| f64::from(point[0])).collect();
    let y: Vec<f64> = points.iter().map(|point| f64::from(point[1])).collect();
    let n = x.len();
    // Second derivatives, zero at both ends (Thomas algorithm).
    let mut second = vec![0.0_f64; n];
    if n > 2 {
        let mut diagonal = vec![0.0_f64; n];
        let mut rhs = vec![0.0_f64; n];
        for i in 1..n - 1 {
            let (h0, h1) = (x[i] - x[i - 1], x[i + 1] - x[i]);
            diagonal[i] = 2.0 * (h0 + h1);
            rhs[i] = 6.0 * ((y[i + 1] - y[i]) / h1 - (y[i] - y[i - 1]) / h0);
        }
        for i in 2..n - 1 {
            let h = x[i] - x[i - 1];
            let factor = h / diagonal[i - 1];
            diagonal[i] -= factor * h;
            rhs[i] -= factor * rhs[i - 1];
        }
        for i in (1..n - 1).rev() {
            let h1 = x[i + 1] - x[i];
            second[i] = (rhs[i] - h1 * second[i + 1]) / diagonal[i];
        }
    }
    let last = (PROFILE_TONE_SAMPLES - 1) as f64;
    let mut segment = 0;
    Ok((0..PROFILE_TONE_SAMPLES)
        .map(|index| {
            let t = index as f64 / last;
            if t <= x[0] {
                return y[0].clamp(0.0, 1.0) as f32;
            }
            if t >= x[n - 1] {
                return y[n - 1].clamp(0.0, 1.0) as f32;
            }
            while segment + 2 < n && t > x[segment + 1] {
                segment += 1;
            }
            let (x0, x1) = (x[segment], x[segment + 1]);
            let h = x1 - x0;
            let a = (x1 - t) / h;
            let b = (t - x0) / h;
            let value = a * y[segment]
                + b * y[segment + 1]
                + ((a * a * a - a) * second[segment] + (b * b * b - b) * second[segment + 1])
                    * (h * h)
                    / 6.0;
            value.clamp(0.0, 1.0) as f32
        })
        .collect())
}

/// The profile a photo's settings choose (#254): its name and, when it was
/// chosen from a file, that file's SHA-256 (lower-case hex, or empty).
/// Which file renders is decided per photo, where its camera is known
/// (`camera_profiles::resolve`): the file with this hash if it is for the
/// photo's camera, else the one of that name for the camera. So a preset or
/// a paste that names "Adobe Standard" finds each camera's own.
///
/// Choices are interned for the life of the process (there are few), so
/// [`crate::EditParameters`] stays `Copy`; two are equal when they name the
/// same profile and hash.
#[derive(Clone, Copy)]
pub struct ProfileChoice(&'static (String, String));

impl ProfileChoice {
    pub fn new(name: &str, hash: &str) -> Self {
        static CHOICES: std::sync::Mutex<Vec<&'static (String, String)>> =
            std::sync::Mutex::new(Vec::new());
        let mut choices = CHOICES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = choices
            .iter()
            .find(|known| known.0 == name && known.1 == hash)
        {
            return Self(known);
        }
        let interned: &'static (String, String) =
            Box::leak(Box::new((name.to_owned(), hash.to_owned())));
        choices.push(interned);
        Self(interned)
    }

    pub fn name(self) -> &'static str {
        &self.0.0
    }

    /// The chosen file's SHA-256, or empty when chosen by name only.
    pub fn hash(self) -> &'static str {
        &self.0.1
    }
}

impl PartialEq for ProfileChoice {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for ProfileChoice {}

impl std::hash::Hash for ProfileChoice {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0, state);
    }
}

impl fmt::Debug for ProfileChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileChoice")
            .field("name", &self.name())
            .field("hash", &self.hash())
            .finish()
    }
}

/// An interned profile, compared by identity (like [`crate::LookLut`]'s
/// table): the registry in `camera-profiles` keeps each profile for the
/// life of the process, so edits stay `Copy`.
#[derive(Clone, Copy)]
pub struct ProfileRef(pub &'static CameraProfile);

impl ProfileRef {
    pub fn profile(self) -> &'static CameraProfile {
        self.0
    }
}

impl PartialEq for ProfileRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl fmt::Debug for ProfileRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProfileRef")
            .field("name", &self.0.name())
            .field("camera_model", &self.0.camera_model())
            .field("at", &(self.0 as *const CameraProfile))
            .finish()
    }
}

/// A profile bound to one photo: its camera matrix and white balance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileStage {
    pub profile: ProfileRef,
    /// Working RGB (as developed) to linear ProPhoto RGB through the
    /// profile's matrices; rows sum to 1.
    pub input: Matrix3,
    /// The first calibration's weight (its HueSatMap's share).
    pub weight: f32,
    /// `2^BaselineExposureOffset`.
    pub gain: f32,
}

impl ProfileStage {
    /// Binds `profile` to a photo whose white-balanced camera RGB develops
    /// to working RGB through `camera_to_working`, developed with the
    /// white balance `multipliers` (camera neutral `1 / multipliers`).
    /// `None` when a matrix is singular or a multiplier not positive.
    pub fn bind(
        profile: ProfileRef,
        camera_to_working: [[f64; 3]; 3],
        multipliers: [f32; 3],
    ) -> Option<Self> {
        if multipliers
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return None;
        }
        let neutral = multipliers.map(|value| 1.0 / f64::from(value));
        let profile_data = profile.0;
        let weight = profile_data.weight_for_neutral(neutral);
        let balanced_to_xyz = profile_data.balanced_to_xyz(neutral, weight)?;
        let working_to_camera = invert(&camera_to_working)?;
        let to_prophoto = multiply(
            &xyz_d50_to_prophoto()?,
            &multiply(&balanced_to_xyz, &working_to_camera),
        );
        let mut input = [[0.0_f32; 3]; 3];
        for (row, values) in to_prophoto.iter().enumerate() {
            let sum: f64 = values.iter().sum();
            if !sum.is_finite() || sum.abs() < 1e-9 {
                return None;
            }
            input[row] = values.map(|value| (value / sum) as f32);
        }
        Some(Self {
            profile,
            input,
            weight: weight as f32,
            gain: 2.0_f32.powf(profile_data.parts.baseline_exposure_offset),
        })
    }

    /// Step 1 and 2: the matrices and the HueSatMap, on a working pixel
    /// before exposure; working RGB again.
    pub fn scene(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mut prophoto = apply_f32(&self.input, rgb);
        let maps = &self.profile.0.parts.hue_sat_maps;
        if let Some(first) = maps.first() {
            let second = maps.get(1).unwrap_or(first);
            prophoto = map_hsv(prophoto, first, second, self.weight);
        }
        apply_f32(&PROPHOTO_TO_WORKING, prophoto).map(|value| value * self.gain)
    }

    /// Step 3: the LookTable, on an adjusted working pixel.
    pub fn look(&self, rgb: [f32; 3]) -> [f32; 3] {
        match &self.profile.0.parts.look_table {
            Some(table) => {
                let prophoto = apply_f32(&WORKING_TO_PROPHOTO, rgb);
                apply_f32(&PROPHOTO_TO_WORKING, map_hsv(prophoto, table, table, 1.0))
            }
            None => rgb,
        }
    }

    /// Whether the profile's tone curve replaces the base curve.
    pub fn has_tone_curve(&self) -> bool {
        self.profile.0.tone_samples.is_some()
    }

    /// Step 4: the profile's tone curve on an adjusted working pixel, to
    /// display-linear working RGB in `0..=1`; the pixel unchanged (but
    /// clamped) without one.
    pub fn tone(&self, rgb: [f32; 3]) -> [f32; 3] {
        let Some(samples) = self.profile.0.tone_samples.as_deref() else {
            return rgb.map(|value| value.clamp(0.0, 1.0));
        };
        let x = apply_f32(&WORKING_TO_PROPHOTO, rgb).map(|value| value.clamp(0.0, 1.0));
        let high = x[0].max(x[1]).max(x[2]);
        let low = x[0].min(x[1]).min(x[2]);
        let tone_high = curve_sample(samples, high);
        let tone_low = curve_sample(samples, low);
        let mapped = if high > low {
            let slope = (tone_high - tone_low) / (high - low);
            x.map(|value| tone_low + (value - low) * slope)
        } else {
            [tone_high; 3]
        };
        apply_f32(&PROPHOTO_TO_WORKING, mapped).map(|value| value.clamp(0.0, 1.0))
    }

    /// Process 19's [`Self::tone`], which keeps the range and the hue of
    /// colours the curve's domain does not cover instead of clipping each
    /// channel. Inside ProPhoto's `0..=1` it is Adobe's `RGBTone` as
    /// before, except that the result is not clipped back into working RGB
    /// (the display encoding compresses the gamut softly). Above 1 the
    /// curve continues with its end slope. A pixel with a negative ProPhoto
    /// channel and positive luminance is toned as
    /// [`crate::ToneCurve::BASE_V19`] tones one: its neighbour towards grey
    /// at the same luminance with the smallest channel at 0 goes through
    /// `RGBTone`, and the pixel follows that affine map, so the sign is
    /// kept. Without a curve the pixel is returned unchanged.
    pub fn tone_signed(&self, rgb: [f32; 3]) -> [f32; 3] {
        let Some(samples) = self.profile.0.tone_samples.as_deref() else {
            return rgb;
        };
        let signed = rgb.map(|value| value.clamp(-TONE_INPUT_MAX, TONE_INPUT_MAX));
        let x = apply_f32(&WORKING_TO_PROPHOTO, signed);
        let low = x[0].min(x[1]).min(x[2]);
        if low < 0.0 {
            let luminance =
                signed[0] * LUMINANCE[0] + signed[1] * LUMINANCE[1] + signed[2] * LUMINANCE[2];
            if luminance > 0.0 {
                let scale = luminance / (luminance - low);
                let inside = x.map(|value| luminance + (value - luminance) * scale);
                let high = inside[0].max(inside[1]).max(inside[2]);
                let tone_zero = samples[0];
                let slope = (curve_sample_extended(samples, high) - tone_zero) / high;
                return apply_f32(
                    &PROPHOTO_TO_WORKING,
                    x.map(|value| tone_zero + value * slope),
                );
            }
        }
        let x = x.map(|value| value.max(0.0));
        let high = x[0].max(x[1]).max(x[2]);
        let low = x[0].min(x[1]).min(x[2]);
        let tone_high = curve_sample_extended(samples, high);
        let tone_low = curve_sample_extended(samples, low);
        let mapped = if high > low {
            let slope = (tone_high - tone_low) / (high - low);
            x.map(|value| tone_low + (value - low) * slope)
        } else {
            [tone_high; 3]
        };
        apply_f32(&PROPHOTO_TO_WORKING, mapped)
    }

    /// The constants `profile.wgsl` evaluates, as eight `vec4<f32>`:
    /// `[1, weight, gain, tone curve on]`, the input matrix's rows (xyz),
    /// the HueSatMap's `[hue, saturation, value divisions, sRGB]` (hue 0
    /// when there is none) and `[first offset, second offset, 0, 0]`, the
    /// LookTable's divisions likewise and `[look offset, curve offset, 0,
    /// 0]`, in texels of [`CameraProfile::texels`].
    pub fn uniform(&self) -> [f32; PROFILE_UNIFORM_LEN] {
        let profile = self.profile.0;
        let layout = profile.layout();
        let mut uniform = [0.0_f32; PROFILE_UNIFORM_LEN];
        let curve_on = if profile.tone_samples.is_some() {
            1.0
        } else {
            0.0
        };
        uniform[..4].copy_from_slice(&[1.0, self.weight, self.gain, curve_on]);
        for (row, values) in self.input.iter().enumerate() {
            uniform[4 + 4 * row..7 + 4 * row].copy_from_slice(values);
        }
        let dims = |table: &HsvTable| {
            let [h, s, v] = table.dims();
            [
                h as f32,
                s as f32,
                v as f32,
                if table.srgb_value { 1.0 } else { 0.0 },
            ]
        };
        if let Some(map) = profile.parts.hue_sat_maps.first() {
            uniform[16..20].copy_from_slice(&dims(map));
            uniform[20] = 0.0;
            uniform[21] = layout.second_map as f32;
        }
        if let Some(look) = &profile.parts.look_table {
            uniform[24..28].copy_from_slice(&dims(look));
        }
        uniform[28] = layout.look as f32;
        uniform[29] = layout.curve as f32;
        uniform
    }
}

fn curve_sample(samples: &[f32], value: f32) -> f32 {
    let last = (samples.len() - 1) as f32;
    let position = value.clamp(0.0, 1.0) * last;
    let index = (position.floor() as usize).min(samples.len() - 2);
    let fraction = position - index as f32;
    samples[index] + (samples[index + 1] - samples[index]) * fraction
}

/// [`curve_sample`], continued above 1 with the slope of the last sample
/// interval.
fn curve_sample_extended(samples: &[f32], value: f32) -> f32 {
    if value > 1.0 {
        let last = samples.len() - 1;
        let slope = (samples[last] - samples[last - 1]) * last as f32;
        return samples[last] + (value - 1.0) * slope;
    }
    curve_sample(samples, value)
}

/// Steps 3 to 9 of the spec's table application, blending `first` and
/// `second` by `weight` (the same table twice for one).
fn map_hsv(rgb: [f32; 3], first: &HsvTable, second: &HsvTable, weight: f32) -> [f32; 3] {
    let high = rgb[0].max(rgb[1]).max(rgb[2]);
    if high <= 0.0 {
        return rgb;
    }
    let (hue, saturation) = hue_saturation(rgb, high);
    let a = first.lookup(hue, saturation, high);
    let entry = if std::ptr::eq(first, second) {
        a
    } else {
        let b = second.lookup(hue, saturation, high);
        std::array::from_fn(|c| b[c] + (a[c] - b[c]) * weight)
    };
    let hue = hue + entry[0] * (6.0 / 360.0);
    let saturation = (saturation * entry[1]).min(saturation.max(1.0));
    hsv_to_rgb(hue, saturation, scale_value(first, high, entry[2]))
}

/// `value` times the table's value scale: in the sRGB-encoded value for a
/// table with that encoding and more than one value division (the spec's
/// steps 2, 4 and 5: encode, scale, decode), else linearly. The curve
/// continues above 1, so scene headroom survives.
fn scale_value(table: &HsvTable, value: f32, scale: f32) -> f32 {
    if table.srgb_value && table.value > 1 {
        srgb_decode(srgb_encode(value) * scale)
    } else {
        value * scale
    }
}

/// Hexcone hue (in sixths, `0..6`) and saturation of a pixel whose largest
/// channel is `high > 0`.
fn hue_saturation(rgb: [f32; 3], high: f32) -> (f32, f32) {
    let low = rgb[0].min(rgb[1]).min(rgb[2]);
    let chroma = high - low;
    if chroma <= 0.0 {
        return (0.0, 0.0);
    }
    let mut hue = if rgb[0] == high {
        (rgb[1] - rgb[2]) / chroma
    } else if rgb[1] == high {
        2.0 + (rgb[2] - rgb[0]) / chroma
    } else {
        4.0 + (rgb[0] - rgb[1]) / chroma
    };
    if hue < 0.0 {
        hue += 6.0;
    }
    (hue, chroma / high)
}

fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> [f32; 3] {
    let hue = hue - 6.0 * (hue / 6.0).floor();
    let sector = hue.floor().clamp(0.0, 5.0);
    let fraction = hue - sector;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * fraction);
    let t = value * (1.0 - saturation * (1.0 - fraction));
    match sector as u32 {
        0 => [value, t, p],
        1 => [q, value, p],
        2 => [p, value, t],
        3 => [p, q, value],
        4 => [t, p, value],
        _ => [value, p, q],
    }
}

fn apply_f32(matrix: &Matrix3, rgb: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| {
        matrix[row][0] * rgb[0] + matrix[row][1] * rgb[1] + matrix[row][2] * rgb[2]
    })
}

fn widen(matrix: &Matrix3) -> [[f64; 3]; 3] {
    matrix.map(|row| row.map(f64::from))
}

fn blend(first: &[[f64; 3]; 3], second: &[[f64; 3]; 3], weight: f64) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            first[row][column] * weight + second[row][column] * (1.0 - weight)
        })
    })
}

fn apply(matrix: &[[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|row| (0..3).map(|k| matrix[row][k] * vector[k]).sum())
}

fn multiply(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| a[row][k] * b[k][column]).sum())
    })
}

fn invert(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let cofactor =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let determinant = m[0][0] * cofactor(1, 2, 1, 2) - m[0][1] * cofactor(1, 2, 0, 2)
        + m[0][2] * cofactor(1, 2, 0, 1);
    let scale = m.iter().flatten().fold(0.0_f64, |acc, v| acc.max(v.abs()));
    if !determinant.is_finite() || determinant.abs() <= 1e-12 * scale.powi(3).max(1e-300) {
        return None;
    }
    let inverse = [
        [
            cofactor(1, 2, 1, 2),
            -cofactor(0, 2, 1, 2),
            cofactor(0, 1, 1, 2),
        ],
        [
            -cofactor(1, 2, 0, 2),
            cofactor(0, 2, 0, 2),
            -cofactor(0, 1, 0, 2),
        ],
        [
            cofactor(1, 2, 0, 1),
            -cofactor(0, 2, 0, 1),
            cofactor(0, 1, 0, 1),
        ],
    ];
    Some(inverse.map(|row| row.map(|value| value / determinant)))
}

/// RGB-to-XYZ for primaries and a white point.
fn rgb_to_xyz(primaries: [Chromaticity; 3], white: Chromaticity) -> Option<[[f64; 3]; 3]> {
    let columns = primaries.map(Chromaticity::xyz);
    let matrix: [[f64; 3]; 3] = std::array::from_fn(|row| std::array::from_fn(|c| columns[c][row]));
    let scale = apply(&invert(&matrix)?, white.xyz());
    Some(std::array::from_fn(|row| {
        std::array::from_fn(|c| matrix[row][c] * scale[c])
    }))
}

fn xyz_d50_to_prophoto() -> Option<[[f64; 3]; 3]> {
    invert(&rgb_to_xyz(PROPHOTO_PRIMARIES, D50)?)
}

/// The linear Bradford adaptation from white `from` to white `to`.
fn bradford(from: Chromaticity, to: Chromaticity) -> Option<[[f64; 3]; 3]> {
    let source = apply(&BRADFORD, from.xyz());
    let target = apply(&BRADFORD, to.xyz());
    if source.iter().any(|value| value.abs() < 1e-12) {
        return None;
    }
    let scale: [[f64; 3]; 3] = std::array::from_fn(|row| {
        std::array::from_fn(|c| if row == c { target[c] / source[c] } else { 0.0 })
    });
    Some(multiply(&invert(&BRADFORD)?, &multiply(&scale, &BRADFORD)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_srgb_encoded_table_scales_the_encoded_value() {
        let table = |srgb_value: bool| {
            HsvTable::new([1, 2, 2], srgb_value, vec![[0.0, 1.0, 0.5]; 4], "test").expect("valid")
        };
        let (linear, encoded) = (table(false), table(true));
        let grey = [0.2, 0.2, 0.2];
        let scaled = map_hsv(grey, &linear, &linear, 1.0);
        assert!(scaled.iter().all(|c| (c - 0.1).abs() < 1e-6), "{scaled:?}");
        // Encode, scale, decode (DNG 1.7.1.0, ProfileHueSatMapEncoding and
        // ProfileLookTableEncoding, steps 2, 4 and 5).
        let expected = srgb_decode(srgb_encode(0.2) * 0.5);
        assert!((expected - 0.1).abs() > 0.05, "the encodings differ");
        let mapped = map_hsv(grey, &encoded, &encoded, 1.0);
        assert!(
            mapped.iter().all(|c| (c - expected).abs() < 1e-6),
            "{mapped:?} vs {expected}"
        );
        // Above 1 the curve continues: headroom survives, still monotonic.
        let bright = map_hsv([3.0, 3.0, 3.0], &encoded, &encoded, 1.0)[0];
        assert!(bright > mapped[0] && bright < 3.0, "{bright}");
        assert!((srgb_decode(srgb_encode(3.0)) - 3.0).abs() < 1e-4);
        // A 2.5D table (one value division) scales linearly, whatever its tag.
        let flat = HsvTable::new([1, 2, 1], true, vec![[0.0, 1.0, 0.5]; 2], "test").expect("valid");
        let flat_mapped = map_hsv(grey, &flat, &flat, 1.0);
        assert!(
            flat_mapped.iter().all(|c| (c - 0.1).abs() < 1e-6),
            "{flat_mapped:?}"
        );
    }

    const D65: Chromaticity = Chromaticity::new(0.3127, 0.3290);
    const SRGB_PRIMARIES: [Chromaticity; 3] = [
        Chromaticity::new(0.64, 0.33),
        Chromaticity::new(0.30, 0.60),
        Chromaticity::new(0.15, 0.06),
    ];

    fn leak(parts: ProfileParts) -> ProfileRef {
        ProfileRef(Box::leak(Box::new(
            CameraProfile::new(parts).expect("valid"),
        )))
    }

    const IDENTITY: Matrix3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    /// A synthetic profile whose forward matrix is the working space's own
    /// (Rec. 709 to XYZ D50), so its matrices reproduce the working pixel.
    fn neutral_parts() -> ProfileParts {
        let to_xyz = multiply(
            &bradford(D65, D50).expect("adapts"),
            &rgb_to_xyz(SRGB_PRIMARIES, D65).expect("primaries"),
        );
        let forward = to_xyz.map(|row| row.map(|value| value as f32));
        let color = invert(&to_xyz)
            .expect("inverts")
            .map(|row| row.map(|value| value as f32));
        ProfileParts {
            name: "Synthetic".into(),
            camera_model: "Test Camera".into(),
            calibrations: vec![ProfileCalibration {
                illuminant: 21,
                color_matrix: color,
                forward_matrix: Some(forward),
            }],
            ..ProfileParts::default()
        }
    }

    fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
    }

    #[test]
    fn prophoto_constants_match_their_derivation() {
        let derived = multiply(
            &xyz_d50_to_prophoto().expect("inverts"),
            &multiply(
                &bradford(D65, D50).expect("adapts"),
                &rgb_to_xyz(SRGB_PRIMARIES, D65).expect("primaries"),
            ),
        );
        for row in 0..3 {
            for column in 0..3 {
                assert!(
                    (derived[row][column] as f32 - WORKING_TO_PROPHOTO[row][column]).abs() < 1e-6
                );
            }
        }
        let inverse = invert(&derived).expect("inverts");
        for row in 0..3 {
            for column in 0..3 {
                assert!(
                    (inverse[row][column] as f32 - PROPHOTO_TO_WORKING[row][column]).abs() < 1e-6
                );
            }
        }
    }

    #[test]
    fn a_working_space_profile_reproduces_the_pixel() {
        let profile = leak(neutral_parts());
        let stage = ProfileStage::bind(profile, widen(&IDENTITY), [1.0; 3]).expect("binds");
        for rgb in [[0.18, 0.18, 0.18], [0.5, 0.2, 0.05], [2.0, 1.0, 0.25]] {
            assert!(
                close(stage.scene(rgb), rgb, 1e-4),
                "{rgb:?} → {:?}",
                stage.scene(rgb)
            );
            assert_eq!(stage.look(rgb), rgb);
        }
    }

    #[test]
    fn neutral_stays_neutral_under_any_white_balance() {
        let mut parts = neutral_parts();
        parts.calibrations[0].forward_matrix = None;
        let profile = leak(parts);
        for multipliers in [[2.0, 1.0, 1.5], [1.2, 1.0, 2.4]] {
            let stage = ProfileStage::bind(profile, widen(&IDENTITY), multipliers).expect("binds");
            let grey = stage.scene([0.3; 3]);
            assert!(close(grey, [0.3; 3], 1e-4), "{grey:?}");
        }
    }

    #[test]
    fn hue_shift_table_rotates_hue_and_keeps_greys() {
        let mut parts = neutral_parts();
        // Six hues, two saturations: +60° at full saturation, none at 0.
        let entries = (0..6)
            .flat_map(|_| [[0.0, 1.0, 1.0], [60.0, 1.0, 1.0]])
            .collect();
        parts.hue_sat_maps = vec![HsvTable::new([6, 2, 1], false, entries, "map").expect("valid")];
        let stage = ProfileStage::bind(leak(parts), widen(&IDENTITY), [1.0; 3]).expect("binds");
        let grey = stage.scene([0.4; 3]);
        assert!(close(grey, [0.4; 3], 1e-4), "{grey:?}");
        let red = apply_f32(&PROPHOTO_TO_WORKING, [0.5, 0.0, 0.0]);
        let shifted = apply_f32(&WORKING_TO_PROPHOTO, stage.scene(red));
        assert!(close(shifted, [0.5, 0.5, 0.0], 1e-4), "{shifted:?}");
    }

    #[test]
    fn two_maps_blend_by_the_white_balance_weight() {
        let mut parts = neutral_parts();
        let first = parts.calibrations[0];
        parts.calibrations = vec![
            ProfileCalibration {
                illuminant: 17,
                ..first
            },
            first,
        ];
        let table = |scale: f32| {
            let entries = (0..2)
                .flat_map(|_| [[0.0, 1.0, 1.0], [0.0, scale, 1.0]])
                .collect();
            HsvTable::new([2, 2, 1], false, entries, "map").expect("valid")
        };
        parts.hue_sat_maps = vec![table(0.0), table(1.0)];
        let profile = leak(parts);
        let color = widen(&first.color_matrix);
        let neutral_under = |light: Chromaticity| apply(&color, light.xyz());
        let daylight = profile.0.weight_for_neutral(neutral_under(D65));
        assert!(daylight < 0.01, "{daylight}");
        let tungsten = profile
            .0
            .weight_for_neutral(neutral_under(Chromaticity::new(0.44757, 0.40745)));
        assert!(tungsten > 0.99, "{tungsten}");
        let between = profile.0.weight_for_neutral(neutral_under(D50));
        assert!((0.1..0.4).contains(&between), "{between}");
        let multipliers = neutral_under(D50).map(|value| (1.0 / value) as f32);
        let stage = ProfileStage::bind(profile, widen(&IDENTITY), multipliers).expect("binds");
        assert!((stage.weight as f64 - between).abs() < 1e-6);
    }

    #[test]
    fn tone_curve_samples_hit_the_points() {
        let points = vec![[0.0, 0.0], [0.25, 0.4], [0.5, 0.7], [1.0, 1.0]];
        let samples = sample_tone_curve(&points).expect("valid");
        assert_eq!(samples.len(), PROFILE_TONE_SAMPLES);
        assert!((samples[256] - 0.4).abs() < 1e-5);
        assert!((samples[512] - 0.7).abs() < 1e-5);
        assert_eq!(samples[1024], 1.0);
        assert!(sample_tone_curve(&[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0]]).is_err());
        assert!(sample_tone_curve(&[[-0.1, 0.0], [1.0, 1.0]]).is_err());
        assert!(sample_tone_curve(&[[0.0, 0.0], [1.5, 1.0]]).is_err());
        // A curve that ends short of 1 holds its last value.
        let short = sample_tone_curve(&[[0.0, 0.0], [0.5, 0.6], [0.75, 1.0]]).expect("valid");
        assert_eq!(short[768], 1.0);
        assert_eq!(short[1024], 1.0);
    }

    #[test]
    fn tone_curve_keeps_hue() {
        let mut parts = neutral_parts();
        parts.tone_curve = Some(vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]]);
        let stage = ProfileStage::bind(leak(parts), widen(&IDENTITY), [1.0; 3]).expect("binds");
        let toned = stage.tone([0.5, 0.5, 0.5]);
        assert!(close(toned, [0.75; 3], 1e-3), "{toned:?}");
    }

    #[test]
    fn invalid_tables_are_refused() {
        assert!(HsvTable::new([0, 2, 1], false, vec![], "map").is_err());
        assert!(HsvTable::new([1, 1, 1], false, vec![[0.0; 3]], "map").is_err());
        assert!(HsvTable::new([2, 2, 1], false, vec![[0.0; 3]; 3], "map").is_err());
        assert!(HsvTable::new([1, 2, 1], false, vec![[f32::NAN, 1.0, 1.0]; 2], "map").is_err());
    }

    #[test]
    fn uniform_layout_names_the_texels() {
        let mut parts = neutral_parts();
        let entries = vec![[0.0, 1.0, 1.0]; 4];
        parts.look_table = Some(HsvTable::new([2, 2, 1], true, entries, "look").expect("valid"));
        parts.tone_curve = Some(vec![[0.0, 0.0], [1.0, 1.0]]);
        let profile = leak(parts);
        let stage = ProfileStage::bind(profile, widen(&IDENTITY), [1.0; 3]).expect("binds");
        let uniform = stage.uniform();
        assert_eq!(uniform[3], 1.0);
        assert_eq!(uniform[16], 0.0, "no HueSatMap");
        assert_eq!(&uniform[24..28], &[2.0, 2.0, 1.0, 1.0]);
        assert_eq!(uniform[28], 0.0);
        assert_eq!(uniform[29], 4.0);
        assert_eq!(profile.0.texels().len(), 4 + PROFILE_TONE_SAMPLES);
    }

    const CM_A: Matrix3 = [
        [0.65, -0.12, -0.05],
        [-0.38, 1.12, 0.29],
        [-0.05, 0.17, 0.62],
    ];
    const CM_D65: Matrix3 = [
        [0.86, -0.32, -0.04],
        [-0.42, 1.26, 0.18],
        [-0.08, 0.21, 0.60],
    ];
    const CM_F2: Matrix3 = [
        [0.74, -0.18, -0.07],
        [-0.36, 1.20, 0.22],
        [-0.09, 0.23, 0.55],
    ];

    fn dng_calibration(
        illuminant: u16,
        white: Option<Chromaticity>,
        color_matrix: Matrix3,
    ) -> IlluminantCalibration {
        IlluminantCalibration {
            illuminant,
            white,
            color_matrix,
        }
    }

    #[test]
    fn a_dng_with_two_calibrations_keeps_the_dual_model() {
        let dual = CameraCalibrations::new(&[(17, CM_A), (21, CM_D65)]).expect("dual");
        let from_dng = CameraCalibrations::from_dng(&[
            dng_calibration(17, None, CM_A),
            dng_calibration(21, None, CM_D65),
        ])
        .expect("dual");
        assert_eq!(from_dng, dual);
        assert!(dual.is_dual() && !dual.is_triple());
        // An "other" illuminant counts with its IlluminantData white only.
        let d65 = Chromaticity::new(0.3127, 0.3290);
        let other = |white| {
            CameraCalibrations::from_dng(&[
                dng_calibration(17, None, CM_A),
                dng_calibration(255, white, CM_D65),
            ])
            .expect("model")
        };
        assert!(other(Some(d65)).is_dual());
        assert!(!other(None).is_dual());
        let neutral = dual.neutral_for_white(d65);
        let white = other(Some(d65)).white_for_neutral(neutral).expect("white");
        assert!((white.x - d65.x).abs() < 1e-4 && (white.y - d65.y).abs() < 1e-4);
    }

    #[test]
    fn three_calibrations_weight_each_by_its_illuminants_closeness() {
        let calibrations = [
            dng_calibration(17, None, CM_A),
            dng_calibration(21, None, CM_D65),
            dng_calibration(2, None, CM_F2),
        ];
        let triple = CameraCalibrations::from_dng(&calibrations).expect("triple");
        assert!(triple.is_triple() && !triple.is_dual());
        let dual = CameraCalibrations::from_dng(&calibrations[..2]).expect("dual");
        // At each calibration's own white, its matrix alone; a neutral there
        // finds that white again.
        for (white, matrix) in [
            (Chromaticity::new(0.4476, 0.4074), CM_A),
            (Chromaticity::new(0.3127, 0.3290), CM_D65),
            (Chromaticity::new(0.37208, 0.37529), CM_F2),
        ] {
            let neutral = triple.neutral_for_white(white);
            let own = apply(&widen(&matrix), white.xyz());
            for (a, e) in neutral.iter().zip(own) {
                assert!((a - e).abs() < 1e-6, "{white:?}: {neutral:?} vs {own:?}");
            }
            let found = triple.white_for_neutral(neutral).expect("white");
            assert!((found.x - white.x).abs() < 1e-6 && (found.y - white.y).abs() < 1e-6);
        }
        // The third calibration changes the model near its illuminant only.
        let f2 = Chromaticity::new(0.37208, 0.37529);
        let near_f2 = triple.neutral_for_white(f2);
        let dual_f2 = dual.neutral_for_white(f2);
        assert!((0..3).any(|c| (near_f2[c] - dual_f2[c]).abs() > 1e-3));
        let blue = TemperatureTint::new(9000.0, 0.0).chromaticity();
        let weights = triple.third.expect("triple").weights(blue);
        assert!(
            (weights.iter().sum::<f64>() - 1.0).abs() < 1e-12,
            "{weights:?}"
        );
        assert!(weights[1] > 0.9 && weights[2] < 0.05, "{weights:?}");
        assert!(triple.balanced_to_working(near_f2).is_some());
        // Without a white for an "other" third illuminant, the first two.
        let unknown = CameraCalibrations::from_dng(&[
            calibrations[0],
            calibrations[1],
            dng_calibration(255, None, CM_F2),
        ])
        .expect("dual");
        assert_eq!(unknown, dual);
    }

    #[test]
    fn the_signed_profile_curve_keeps_range_and_hue() {
        let mut parts = neutral_parts();
        parts.tone_curve = Some(vec![[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]]);
        let stage = ProfileStage::bind(leak(parts), widen(&IDENTITY), [1.0; 3]).expect("binds");
        let to_prophoto = |rgb| apply_f32(&WORKING_TO_PROPHOTO, rgb);
        // Inside ProPhoto and the working gamut it is RGBTone, as before.
        for rgb in [
            [0.18; 3],
            [0.4, 0.2, 0.1],
            [0.05, 0.3, 0.5],
            [0.7, 0.6, 0.65],
        ] {
            let (old, new) = (stage.tone(rgb), stage.tone_signed(rgb));
            for (a, b) in old.iter().zip(new) {
                assert!((a - b).abs() < 1e-6, "{rgb:?}: {old:?} vs {new:?}");
            }
        }
        // Above the curve's domain brightness keeps rising and the ProPhoto
        // channels keep their order, instead of all clipping to 1.
        let bright = [1.6, 0.9, 0.5];
        let (one, two) = (
            stage.tone_signed(bright),
            stage.tone_signed(bright.map(|v| v * 2.0)),
        );
        let luminance = |rgb: [f32; 3]| rgb.iter().zip(LUMINANCE).map(|(v, w)| v * w).sum::<f32>();
        assert!(luminance(two) > luminance(one), "{one:?} {two:?}");
        let (p_one, p_two) = (to_prophoto(one), to_prophoto(two));
        assert!(p_one[0] > p_one[1] && p_one[1] > p_one[2], "{p_one:?}");
        assert!(
            p_two[0] > 1.0 && p_two[0] > p_two[1] && p_two[1] > p_two[2],
            "{p_two:?}"
        );
        // Beyond ProPhoto the negative channel keeps its sign, and the map
        // meets RGBTone where the smallest channel reaches 0.
        let prophoto_to = |p| apply_f32(&PROPHOTO_TO_WORKING, p);
        let beyond = prophoto_to([0.5, 0.3, -0.05]);
        assert!(to_prophoto(stage.tone_signed(beyond))[2] < 0.0);
        let edge = prophoto_to([0.5, 0.3, 0.0]);
        let (below, at) = (
            stage.tone_signed(prophoto_to([0.5, 0.3, -1e-4])),
            stage.tone_signed(edge),
        );
        for (a, b) in below.iter().zip(at) {
            assert!((a - b).abs() < 1e-3, "{below:?} vs {at:?}");
        }
    }
}
