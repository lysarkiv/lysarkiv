//! Stage keys (#21): `Source → Spots → Linear → Spatial`, plus the
//! non-keyed final pass.
//!
//! Each key holds exactly the inputs its stage depends on, so a control
//! invalidates only the stages at and after the one it belongs to:
//!
//! - [`SourceKey`]: which image, which level and tile, the halo and the
//!   pipeline version. No edit is part of it, so no edit ever re-develops.
//! - [`SpotKey`]: spot removal (#131), a source-side stage: the developed
//!   plane plus a hash of the spots that reach it. A plane no spot reaches
//!   skips the stage, so a spot change reruns only the planes under the
//!   spots it touches.
//! - [`LinearKey`]: the source key plus the linear-stage parameters: the
//!   white balance (#59) and a per-pixel matrix, operations that must
//!   precede a spatial one.
//! - [`SpatialKey`]: the linear key plus the spatial-stage parameters
//!   (process 6's sharpening and chroma noise reduction). The level and
//!   source are part of the source key, so the per-level kernel and the
//!   source's ISO that it is resampled for need no key of their own. Local
//!   Texture and Clarity (#198) key only the planes their masks reach
//!   ([`SpatialPlane`]), so a plane outside them keeps its key.
//! - [`FinalParams`]: exposure and the per-pixel look and display transform
//!   (process 4's base tone curve). They are applied while composing and
//!   invalidate nothing, so their cost is the same at every zoom level.
//!
//! An identity stage is fused: its output *is* its input plane, so no plane
//! is allocated for it. Processes 1 to 5 have only final-pass edits
//! (exposure, plus the base tone curve from process 4) and white balance, so
//! the linear matrix and the spatial stage are identities; process 6 adds
//! the spatial stage. The keys change exactly when their inputs do, which
//! the tests pin.
//!
//! White balance belongs to the linear stage but runs inside development:
//! its multipliers replace the as-shot ones before highlight handling and
//! the camera matrix (raw-loader), so a tile under a custom white balance is
//! developed from the retained mosaic rather than derived from the as-shot
//! plane. [`DevelopKey`] names such a plane: the source key plus the white
//! balance it was developed under. [`WhiteBalance::AsShot`] is the source
//! stage's own output, so as-shot development stays bit-identical and a
//! white balance change never invalidates a source key. A spatial stage runs
//! on that white-balanced plane, so its key holds the linear key (and with it
//! the white balance).
//!
//! What a process does at the source (process 2's highlight
//! reconstruction, process 5's lens vignetting correction) is fixed when
//! the source opens: a [`SourceId`] stands for one file developed under one
//! process, and a process change reopens the file under a new id, so no
//! source key can mix processes.

use image_domain::{
    ColourGrading, EditParameters, FalloffPreview, FilmEdit, FilmField, Grain, LensVignetting,
    LocalDetail, LocalEdits, LocalMasks, LocalTerms, LookLut, MaskFields, PostCropVignette,
    PresenceControls, ProcessVersion, ProfileStage, RangeScene, SPATIAL_KEY_BITS, SpatialKernel,
    SpatialLook, SpatialPreview, TemperatureTint, ToneAdjustments, ToneCurve, ToneCurves,
    Vignettes, WhiteBalance,
};

use crate::tiles::TileId;

/// Bumped whenever the pixels behind a [`SourceKey`] change for the same
/// image, level and tile: the develop, the binning, the 1:2 reduction or
/// the plane encoding.
pub const PIPELINE_VERSION: u32 = 1;

/// One opened image source under one process version. A reopened file, or
/// the same file under another process, gets a new id.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SourceId(pub u64);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SourceKey {
    pub source: SourceId,
    pub pipeline: u32,
    pub tile: TileId,
    pub halo: u32,
}

impl SourceKey {
    pub const fn new(source: SourceId, tile: TileId, halo: u32) -> Self {
        Self {
            source,
            pipeline: PIPELINE_VERSION,
            tile,
            halo,
        }
    }
}

/// The exact white balance setting that keys a plane: as shot, or the
/// bits of a custom temperature and tint.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum WhiteBalanceKey {
    #[default]
    AsShot,
    Auto,
    Custom {
        temperature_k: u32,
        tint: u32,
    },
}

impl WhiteBalanceKey {
    pub fn of(white_balance: WhiteBalance) -> Self {
        match white_balance {
            WhiteBalance::AsShot => Self::AsShot,
            WhiteBalance::Auto => Self::Auto,
            WhiteBalance::Custom(setting) => Self::Custom {
                temperature_k: setting.temperature_k.to_bits(),
                tint: setting.tint.to_bits(),
            },
        }
    }

    pub fn white_balance(self) -> WhiteBalance {
        match self {
            Self::AsShot => WhiteBalance::AsShot,
            Self::Auto => WhiteBalance::Auto,
            Self::Custom {
                temperature_k,
                tint,
            } => WhiteBalance::Custom(TemperatureTint::new(
                f32::from_bits(temperature_k),
                f32::from_bits(tint),
            )),
        }
    }
}

/// A plane developed from the mosaic: a source tile or plane under one
/// white balance.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DevelopKey {
    pub source: SourceKey,
    pub white_balance: WhiteBalanceKey,
}

/// The linear stage: the white balance development runs with, then a 3×3
/// matrix on scene-linear working RGB (row-major).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearParams {
    pub white_balance: WhiteBalance,
    pub matrix: [f32; 9],
}

impl LinearParams {
    pub const IDENTITY: Self = Self {
        white_balance: WhiteBalance::AsShot,
        matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    };

    pub fn is_identity(&self) -> bool {
        self.white_balance == WhiteBalance::AsShot && self.matrix_is_identity()
    }

    /// Whether the matrix part is the identity (the white balance is
    /// applied during development, not by the matrix).
    pub fn matrix_is_identity(&self) -> bool {
        self.key_bits() == Self::IDENTITY.key_bits()
    }

    /// The exact bits of the matrix that key the stage (so `-0.0` and
    /// `0.0` differ, as they may in output).
    pub fn key_bits(&self) -> [u32; 9] {
        self.matrix.map(f32::to_bits)
    }
}

/// The spatial stage: the process's [`SpatialLook`], defined in
/// developed-frame pixels, or none (processes 1 to 5). Each level evaluates
/// `look.kernel(iso, level.scale)`, resampled to its density, which reaches
/// at most [`image_domain::MAX_KERNEL_RADIUS`] level pixels, after a
/// defringe pre-pass (#173) reaching at most
/// [`image_domain::MAX_DEFRINGE_RADIUS`]: within the tile halo together
/// with the display sampling (decision record #4, [`crate::TILE_HALO`]).
///
/// `preview` is a viewport display mode (#127): the stage draws its edge
/// mask or sharpening detail as grey instead of the image. It never comes
/// from edits, so exports and thumbnails never see it.
///
/// `masks` are the masks with local Texture or Clarity (#198, step 4),
/// which add to the global `presence` per pixel; none without a look
/// (processes 1 to 5), as the global controls need process 6 too.
/// `presence` holds only the global Texture and Clarity, and only while
/// there are such masks (the look has the rest), so an edit the stage
/// does not use leaves it equal.
///
/// `range_exposure` and `range_lens` are the steps the final pass takes on
/// a pixel before its range masks (step 6) read it, which the stage's
/// ranges read its input under ([`RangeScene`]) so both select the same
/// pixels: 1 and `None` unless one of `masks` has a range, so exposure and
/// Lens ▸ Vignetting change no spatial key otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialParams {
    pub look: Option<SpatialLook>,
    pub preview: SpatialPreview,
    pub masks: LocalMasks,
    pub presence: PresenceControls,
    pub range_exposure: f32,
    pub range_lens: Option<LensVignetting>,
}

/// The masks of [`SpatialParams`] resolved over a developed frame, and the
/// scene their ranges read under.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DetailFields {
    pub fields: MaskFields,
    pub scene: RangeScene,
}

impl DetailFields {
    pub const NONE: Self = Self {
        fields: MaskFields::NONE,
        scene: RangeScene::IDENTITY,
    };
}

impl Default for SpatialParams {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl SpatialParams {
    pub const IDENTITY: Self = Self {
        look: None,
        preview: SpatialPreview::Off,
        masks: LocalMasks::NONE,
        presence: PresenceControls::DEFAULT,
        range_exposure: 1.0,
        range_lens: None,
    };

    /// The stage of a process's `look` under the edits' presence controls
    /// and masks: the masks with Texture or Clarity, none without a look,
    /// and the global Texture and Clarity they add to (only while there
    /// are such masks, so that otherwise the stage is exactly the look's).
    /// `lens` is the final pass's Lens ▸ Vignetting, which ranges read
    /// under.
    fn of(look: Option<SpatialLook>, edits: &EditParameters, lens: Option<LensVignetting>) -> Self {
        let masks = if look.is_some() {
            edits.masks.filtered(LocalEdits::changes_detail)
        } else {
            LocalMasks::NONE
        };
        let presence = if masks.is_empty() {
            PresenceControls::DEFAULT
        } else {
            PresenceControls {
                texture: edits.presence.texture,
                clarity: edits.presence.clarity,
                ..PresenceControls::DEFAULT
            }
        };
        let (range_exposure, range_lens) = if masks.has_range() {
            (edits.exposure.scale(), lens)
        } else {
            (1.0, None)
        };
        Self {
            look,
            preview: SpatialPreview::Off,
            masks,
            presence,
            range_exposure,
            range_lens,
        }
    }

    /// The masks' fields over a developed frame of `stored` pixels shown
    /// under `orientation`, and the scene their ranges read under, both
    /// resolved like the final pass's ([`FinalParams::vignettes`]).
    pub fn detail_fields(
        &self,
        stored: (f64, f64),
        orientation: crate::Orientation,
    ) -> DetailFields {
        if self.look.is_none() || self.masks.is_empty() {
            return DetailFields::NONE;
        }
        let as_shot = if orientation.swaps_axes() {
            (stored.1, stored.0)
        } else {
            stored
        };
        DetailFields {
            fields: self
                .masks
                .detail_fields(as_shot, orientation.stored_affine(stored)),
            scene: RangeScene {
                lens: self
                    .range_lens
                    .and_then(|lens| lens.field(stored, orientation.stored_vector(lens.offset()))),
                exposure: self.range_exposure,
            },
        }
    }

    /// The stage of one plane whose pixel centres span `rect` (`[x0, y0,
    /// x1, y1]` in the developed frame): the masks of `detail` that reach
    /// it ([`MaskFields::restricted`]), the look with their terms and, when
    /// one of them has a range, the scene it reads under. A plane no mask
    /// reaches is exactly the stage without masks.
    pub fn plane(&self, detail: &DetailFields, rect: [f64; 4]) -> SpatialPlane {
        let fields = if detail.fields.is_empty() {
            MaskFields::NONE
        } else {
            detail.fields.restricted(rect)
        };
        let scene = if fields.has_range() {
            detail.scene
        } else {
            RangeScene::IDENTITY
        };
        let local = fields
            .as_slice()
            .iter()
            .fold(LocalTerms::NONE, |terms, field| LocalTerms {
                texture: terms.texture || field.edits.texture != 0.0,
                clarity: terms.clarity || field.edits.clarity != 0.0,
            });
        SpatialPlane {
            look: self.look.map(|look| look.with_local(local)),
            preview: self.preview,
            fields,
            scene,
            presence: self.presence,
        }
    }

    pub const fn is_identity(&self) -> bool {
        self.look.is_none()
    }

    /// The exact bits that key the stage, with the preview mode.
    pub fn key_bits(&self) -> Option<([u32; SPATIAL_KEY_BITS], u32)> {
        self.look
            .as_ref()
            .map(|look| (look.key_bits(), self.preview.code()))
    }

    /// Whether Clarity is on, globally or in a mask (#198), so the stage
    /// reads a Clarity base (#128).
    pub fn has_clarity(&self) -> bool {
        self.look.is_some_and(|look| look.has_clarity()) || self.masks.detail_terms().1
    }

    /// The level kernel, previewing as asked.
    pub fn kernel(&self, iso: Option<u32>, scale: f64) -> Option<SpatialKernel> {
        self.look
            .map(|look| look.kernel(iso, scale).with_preview(self.preview))
    }
}

/// The spatial stage of one plane ([`SpatialParams::plane`]): the look
/// with the local terms of the masks that reach it, those masks and the
/// scene their ranges read under (identity without a range).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialPlane {
    pub look: Option<SpatialLook>,
    pub preview: SpatialPreview,
    pub fields: MaskFields,
    pub scene: RangeScene,
    pub presence: PresenceControls,
}

impl SpatialPlane {
    /// The exact bits that key the stage, with the preview mode.
    pub fn key_bits(&self) -> Option<([u32; SPATIAL_KEY_BITS], u32)> {
        self.look
            .as_ref()
            .map(|look| (look.key_bits(), self.preview.code()))
    }

    /// Whether the plane reads a Clarity base.
    pub fn has_clarity(&self) -> bool {
        self.look.is_some_and(|look| look.has_clarity())
    }

    /// The level kernel, previewing as asked.
    pub fn kernel(&self, iso: Option<u32>, scale: f64) -> Option<SpatialKernel> {
        self.look
            .map(|look| look.kernel(iso, scale).with_preview(self.preview))
    }

    /// The masks' detail for the plane whose pixel `(x, y)` is at
    /// `first + (x·step.0, y·step.1)` in the developed frame; `None` while
    /// no mask reaches it.
    pub fn detail(&self, first: (f64, f64), step: (f64, f64)) -> Option<LocalDetail<'_>> {
        (!self.fields.is_empty()).then_some(LocalDetail {
            fields: &self.fields,
            scene: self.scene,
            texture: self.presence.texture,
            clarity: self.presence.clarity,
            first,
            step,
        })
    }

    /// The stage key of `source` for this plane: `linear` and whether it
    /// read its photo's Clarity base (`clarity_base`, only while it has
    /// Clarity).
    pub fn key(&self, linear: LinearKey, clarity_base: bool) -> SpatialKey {
        SpatialKey {
            linear,
            spatial: self.key_bits(),
            clarity_base: clarity_base && self.has_clarity(),
            masks: if self.fields.has_range() {
                self.fields.detail_key_with(&self.scene.key_bits())
            } else {
                self.fields.detail_key()
            },
        }
    }
}

/// Per-pixel parameters applied while composing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FinalParams {
    /// Linear-light multiplier (`2^EV`).
    pub exposure_scale: f32,
    /// The base tone curve applied after exposure, if the process has one.
    pub tone_curve: Option<ToneCurve>,
    /// The tone controls (#56), black & white (#130), the Colour Mixer and
    /// Calibration (#249), between exposure and the tone curve. They are
    /// per-pixel, so a change only reruns the final pass.
    pub tone: ToneAdjustments,
    /// The 3D LUT look (#81), the last step; `None` without one or at a
    /// strength of 0, so either renders exactly as no LUT. It does not
    /// depend on the process: every process applies it the same way.
    pub lut: Option<LookLut>,
    /// The Tone Curve (#248) on the display values after the LUT; `None`
    /// at its identity, so it renders exactly as without one. Like the LUT
    /// it does not depend on the process.
    pub curves: Option<ToneCurves>,
    /// Colour Grading (#267) on the display values after the Tone Curve;
    /// `None` at its identity, so it renders exactly as without one. It
    /// does not depend on the process.
    pub grading: Option<ColourGrading>,
    /// Lens ▸ Vignetting (#189), process 10's scene-linear gain in the
    /// developed frame before exposure; `None` before process 10 and at an
    /// amount of 0. Position-only, so it never keys a stage.
    pub lens_vignetting: Option<LensVignetting>,
    /// Effects ▸ Vignette (#189), on display values after the LUT, relative
    /// to the cropped frame; `None` at an amount of 0. Like the LUT it does
    /// not depend on the process.
    pub post_crop_vignette: Option<PostCropVignette>,
    /// Effects ▸ Grain (#265), on display values after the Tone Curve and
    /// the painted vignette, in the developed frame; `None` at an Amount of
    /// 0. Like the LUT it does not depend on the process.
    pub grain: Option<Grain>,
    /// Masked local adjustments (#198) in the as-shot frame, under every
    /// process; [`LocalMasks::NONE`] (or masks without an edit) renders
    /// exactly as without them. Position-only, so they never key a stage.
    pub masks: LocalMasks,
    /// The camera profile (#254), bound to the photo: its matrices and
    /// HueSatMap on the scene before exposure, its LookTable after the
    /// tone controls and its tone curve in place of the base curve.
    /// [`StageParams::from_edits`] leaves it `None` (it needs the photo's
    /// camera); [`StageParams::with_profile`] sets it. Like the LUT it does
    /// not depend on the process, and `None` renders exactly as before.
    pub profile: Option<ProfileStage>,
    /// The film look (#479) after the tone and colour controls, in place
    /// of the base curve and the profile's LookTable and tone curve;
    /// `None` renders exactly as before film existed. Like the LUT it
    /// does not depend on the process.
    pub film: Option<FilmEdit>,
}

impl FinalParams {
    /// The vignettes over a developed frame of `stored` pixels shown under
    /// `orientation` (EXIF), with the cropped frame at `frame` in the
    /// coordinates the final pass is evaluated in (`None`: no post-crop
    /// vignette, as in the crop tool). The local masks (#198) are resolved
    /// from the as-shot frame (`stored` under `orientation`) into the
    /// stored frame. The grain (#265) is the photo's: `grain_seed` is its
    /// identity (`raw_loader::CameraMetadata::grain_seed`).
    pub fn vignettes(
        &self,
        stored: (f64, f64),
        orientation: crate::Orientation,
        frame: Option<[f64; 4]>,
        grain_seed: u32,
    ) -> Vignettes {
        Vignettes {
            lens: self
                .lens_vignetting
                .and_then(|lens| lens.field(stored, orientation.stored_vector(lens.offset()))),
            post_crop: self
                .post_crop_vignette
                .zip(frame)
                .and_then(|(vignette, frame)| vignette.field(frame)),
            masks: if self.masks.is_empty() {
                MaskFields::NONE
            } else {
                let as_shot = if orientation.swaps_axes() {
                    (stored.1, stored.0)
                } else {
                    stored
                };
                self.masks
                    .fields(as_shot, orientation.stored_affine(stored))
            },
            preview: FalloffPreview::Off,
            overlay: None,
            grain: self.grain.and_then(|grain| grain.field(grain_seed)),
            film: self.film.zip(frame).map(|(film, frame)| FilmField {
                key: film.key,
                seed: grain_seed,
                frame,
                stored_long_edge: stored.0.max(stored.1),
                draft: false,
                content: 0,
            }),
        }
    }
}

/// The masks with a final-pass edit: a Texture- or Clarity-only mask
/// leaves the final pass as without it.
fn final_masks(edits: &EditParameters) -> LocalMasks {
    if edits.masks.is_empty() {
        LocalMasks::NONE
    } else {
        edits.masks.filtered(LocalEdits::changes_final)
    }
}

/// The post-crop vignette every process applies, when it is on.
fn post_crop_vignette(edits: EditParameters) -> Option<PostCropVignette> {
    Some(edits.post_crop_vignette).filter(PostCropVignette::is_active)
}

/// The grain every process applies, when it is on.
fn grain(edits: EditParameters) -> Option<Grain> {
    Some(edits.grain).filter(Grain::is_active)
}

/// Every stage's parameters for one edit state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageParams {
    pub linear: LinearParams,
    pub spatial: SpatialParams,
    pub final_pass: FinalParams,
}

impl StageParams {
    /// Splits edits into stages under the edits' own process version. The
    /// match is exhaustive and wildcard-free: a new process cannot compile
    /// until its stage assignment is chosen.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn from_edits(edits: EditParameters) -> Self {
        match edits.process {
            ProcessVersion::V1 | ProcessVersion::V2 | ProcessVersion::V3 => Self {
                linear: LinearParams {
                    white_balance: edits.white_balance,
                    ..LinearParams::IDENTITY
                },
                spatial: SpatialParams::IDENTITY,
                final_pass: FinalParams {
                    exposure_scale: edits.exposure.scale(),
                    tone_curve: None,
                    tone: edits.tone,
                    lut: edits.lut.filter(LookLut::is_active),
                    curves: edits.curves.active(),
                    grading: edits.grading.active(),
                    lens_vignetting: None,
                    post_crop_vignette: post_crop_vignette(edits),
                    grain: grain(edits),
                    masks: final_masks(&edits),
                    profile: None,
                    film: edits.film,
                },
            },
            // Process 5's vignetting correction happens at the source, so
            // its stages split like process 4's.
            ProcessVersion::V4 | ProcessVersion::V5 => Self {
                linear: LinearParams {
                    white_balance: edits.white_balance,
                    ..LinearParams::IDENTITY
                },
                spatial: SpatialParams::IDENTITY,
                final_pass: FinalParams {
                    exposure_scale: edits.exposure.scale(),
                    tone_curve: Some(ToneCurve::BASE_V4),
                    tone: edits.tone,
                    lut: edits.lut.filter(LookLut::is_active),
                    curves: edits.curves.active(),
                    grading: edits.grading.active(),
                    lens_vignetting: None,
                    post_crop_vignette: post_crop_vignette(edits),
                    grain: grain(edits),
                    masks: final_masks(&edits),
                    profile: None,
                    film: edits.film,
                },
            },
            // Process 7 corrects lens distortion in framing, process 8
            // compensates the as-shot dynamic range at the source and
            // process 9 changes the spatial stage's look (#172), so their
            // stages split like process 6's.
            ProcessVersion::V6 | ProcessVersion::V7 | ProcessVersion::V8 | ProcessVersion::V9 => {
                Self {
                    linear: LinearParams {
                        white_balance: edits.white_balance,
                        ..LinearParams::IDENTITY
                    },
                    spatial: SpatialParams::of(SpatialLook::for_parameters(&edits), &edits, None),
                    final_pass: FinalParams {
                        exposure_scale: edits.exposure.scale(),
                        tone_curve: Some(ToneCurve::BASE_V4),
                        tone: edits.tone,
                        lut: edits.lut.filter(LookLut::is_active),
                        curves: edits.curves.active(),
                        grading: edits.grading.active(),
                        lens_vignetting: None,
                        post_crop_vignette: post_crop_vignette(edits),
                        grain: grain(edits),
                        masks: final_masks(&edits),
                        profile: None,
                        film: edits.film,
                    },
                }
            }
            // Process 10 adds Lens ▸ Vignetting (#189) to the final pass,
            // before exposure; its other stages are process 9's. Process 11
            // only changes the spatial stage's look (#176), process 12 only
            // the source's develop (#167) and process 13 only the highlight
            // reconstruction at the source (#213). Process 14 changes a
            // LinearRaw DNG's develop at the source and binds its embedded
            // profile (#284) where `profile` is bound, not here, process 15
            // only the decode of a JPEG XL LinearRaw DNG (#290) and process
            // 16 only a CRW's ISO, which the source's metadata carries
            // (#288). Process 17 adds Noise Reduction's controls (#321) to
            // the spatial stage's look. Process 19 changes the base curve to
            // one that carries signed colour.
            ProcessVersion::V10
            | ProcessVersion::V11
            | ProcessVersion::V12
            | ProcessVersion::V13
            | ProcessVersion::V14
            | ProcessVersion::V15
            | ProcessVersion::V16
            | ProcessVersion::V17
            | ProcessVersion::V18
            | ProcessVersion::V19 => {
                let lens_vignetting = Some(edits.lens_vignetting).filter(LensVignetting::is_active);
                Self {
                    linear: LinearParams {
                        white_balance: edits.white_balance,
                        ..LinearParams::IDENTITY
                    },
                    spatial: SpatialParams::of(
                        SpatialLook::for_parameters(&edits),
                        &edits,
                        lens_vignetting,
                    ),
                    final_pass: FinalParams {
                        exposure_scale: edits.exposure.scale(),
                        tone_curve: ToneCurve::for_process(edits.process),
                        tone: edits.tone,
                        lut: edits.lut.filter(LookLut::is_active),
                        curves: edits.curves.active(),
                        grading: edits.grading.active(),
                        lens_vignetting,
                        post_crop_vignette: post_crop_vignette(edits),
                        grain: grain(edits),
                        masks: final_masks(&edits),
                        profile: None,
                        film: edits.film,
                    },
                }
            }
        }
    }

    /// Shows the spatial stage's edge mask or sharpening detail instead of
    /// the image (a viewport display mode, #127). The preview grey is
    /// display-referred, so the final pass becomes neutral: no exposure,
    /// tone controls or tone curve. Processes without a spatial stage are
    /// unchanged.
    pub fn with_preview(mut self, preview: SpatialPreview) -> Self {
        if self.spatial.look.is_none() || preview == SpatialPreview::Off {
            return self;
        }
        self.spatial.preview = preview;
        self.final_pass = FinalParams {
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            lut: None,
            curves: None,
            grading: None,
            lens_vignetting: None,
            post_crop_vignette: None,
            grain: None,
            masks: LocalMasks::NONE,
            profile: None,
            film: None,
        };
        self
    }

    /// The camera profile (#254) bound to the photo (see
    /// [`FinalParams::profile`]); a spatial preview keeps its neutral
    /// final pass.
    pub fn with_profile(mut self, profile: Option<ProfileStage>) -> Self {
        if self.spatial.preview == SpatialPreview::Off {
            self.final_pass.profile = profile;
        }
        self
    }

    pub fn linear_key(&self, source: SourceKey) -> LinearKey {
        LinearKey {
            source,
            white_balance: WhiteBalanceKey::of(self.linear.white_balance),
            matrix: self.linear.key_bits(),
            spots: 0,
        }
    }

    /// The developed plane the linear stage starts from.
    pub fn develop_key(&self, source: SourceKey) -> DevelopKey {
        DevelopKey {
            source,
            white_balance: WhiteBalanceKey::of(self.linear.white_balance),
        }
    }

    /// The spatial stage's key when it reads its own white balance's
    /// Clarity base, if Clarity is on (#128), for a plane no local
    /// Texture or Clarity reaches.
    pub fn spatial_key(&self, source: SourceKey) -> SpatialKey {
        SpatialKey {
            linear: self.linear_key(source),
            spatial: self.spatial.key_bits(),
            clarity_base: self.spatial.look.is_some_and(|look| look.has_clarity()),
            masks: 0,
        }
    }
}

/// Spot removal (#131) on one developed plane: `spots` hashes the spots
/// that reach it (never 0; a plane no spot reaches has no spot stage).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpotKey {
    pub develop: DevelopKey,
    pub spots: u64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LinearKey {
    pub source: SourceKey,
    pub white_balance: WhiteBalanceKey,
    pub matrix: [u32; 9],
    /// The [`SpotKey::spots`] of the plane the stage reads, 0 without spots.
    pub spots: u64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpatialKey {
    pub linear: LinearKey,
    pub spatial: Option<([u32; SPATIAL_KEY_BITS], u32)>,
    /// Whether the plane read its photo's Clarity base (#128), at the
    /// plane's own white balance. A plane filtered before the base was
    /// built skips Clarity, so it is keyed apart and reruns once the base
    /// arrives.
    pub clarity_base: bool,
    /// [`MaskFields::detail_key`] of the masks with local Texture or
    /// Clarity that reach the plane (#198); 0 where none does.
    pub masks: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Orientation;
    use crate::levels::LevelKey;
    use image_domain::{ExposureEv, LocalMask, LocalShape, PresenceControls, SharpeningControls};

    fn source() -> SourceKey {
        SourceKey::new(
            SourceId(7),
            TileId {
                level: LevelKey::FULL,
                col: 3,
                row: 2,
            },
            16,
        )
    }

    fn params(ev: f32) -> StageParams {
        StageParams::from_edits(EditParameters::with_process(
            ProcessVersion::V5,
            ExposureEv::new(ev).expect("ev"),
        ))
    }

    #[test]
    fn exposure_changes_no_stage_key() {
        let (a, b) = (params(0.0), params(2.5));
        assert_ne!(a.final_pass, b.final_pass);
        assert_eq!(a.linear_key(source()), b.linear_key(source()));
        assert_eq!(a.spatial_key(source()), b.spatial_key(source()));
        assert!(a.linear.is_identity() && a.spatial.is_identity());
    }

    #[test]
    fn the_tone_curve_is_final_pass_only() {
        let edits = |process| {
            StageParams::from_edits(EditParameters::with_process(
                process,
                ExposureEv::new(0.5).expect("ev"),
            ))
        };
        let (v3, v4) = (edits(ProcessVersion::V3), edits(ProcessVersion::V4));
        assert_eq!(v3.final_pass.tone_curve, None);
        assert_eq!(v4.final_pass.tone_curve, Some(ToneCurve::BASE_V4));
        assert_eq!(v3.final_pass.exposure_scale, v4.final_pass.exposure_scale);
        assert_eq!(v3.linear_key(source()), v4.linear_key(source()));
        assert_eq!(v3.spatial_key(source()), v4.spatial_key(source()));
        for process in ProcessVersion::ALL {
            assert_eq!(
                edits(process).final_pass.tone_curve,
                ToneCurve::for_process(process)
            );
        }
    }

    #[test]
    fn colour_grading_is_final_pass_only_and_off_at_its_identity() {
        let mut grading = ColourGrading::NEUTRAL;
        grading.balance = 40.0;
        grading.shadows.hue = 220.0;
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.0).expect("ev"));
            // Hue and balance alone change nothing, so the stage is off.
            let off = StageParams::from_edits(edits.with_grading(grading));
            assert_eq!(off.final_pass.grading, None);
            grading.shadows.saturation = 30.0;
            let on = StageParams::from_edits(edits.with_grading(grading));
            assert_eq!(on.final_pass.grading, Some(grading));
            assert_eq!(off.linear_key(source()), on.linear_key(source()));
            assert_eq!(off.spatial_key(source()), on.spatial_key(source()));
            grading.shadows.saturation = 0.0;
        }
    }

    #[test]
    fn defringe_keys_the_spatial_stage_of_processes_with_one() {
        let defringe = image_domain::DefringeControls {
            purple_amount: 6.0,
            ..image_domain::DefringeControls::OFF
        };
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.0).expect("ev"));
            let (off, on) = (
                StageParams::from_edits(edits),
                StageParams::from_edits(edits.with_defringe(defringe)),
            );
            // At its defaults it is not in the look at all.
            assert_eq!(
                off.spatial.look,
                SpatialLook::for_edits(process, edits.sharpening, edits.presence)
            );
            assert_eq!(off.linear_key(source()), on.linear_key(source()));
            assert_eq!(off.final_pass, on.final_pass);
            match off.spatial.look {
                None => assert_eq!(off, on, "{process:?} has no spatial stage"),
                Some(look) => {
                    assert_eq!(on.spatial.look, Some(look.with_defringe(defringe)));
                    assert_ne!(off.spatial_key(source()), on.spatial_key(source()));
                }
            }
        }
    }

    #[test]
    fn process_six_adds_the_spatial_stage_and_exposure_still_changes_no_key() {
        let edits = |process, ev| {
            StageParams::from_edits(EditParameters::with_process(
                process,
                ExposureEv::new(ev).expect("ev"),
            ))
        };
        let (v5, v6) = (
            edits(ProcessVersion::V5, 0.0),
            edits(ProcessVersion::V6, 0.0),
        );
        assert!(v5.spatial.is_identity());
        assert_eq!(
            v6.spatial.look,
            SpatialLook::for_process(ProcessVersion::V6)
        );
        assert!(!v6.spatial.is_identity());
        assert_eq!(v5.final_pass, v6.final_pass);
        assert_eq!(v5.linear_key(source()), v6.linear_key(source()));
        assert_ne!(v5.spatial_key(source()), v6.spatial_key(source()));
        let brighter = edits(ProcessVersion::V6, 1.5);
        assert_eq!(v6.spatial_key(source()), brighter.spatial_key(source()));
        for process in ProcessVersion::ALL {
            assert_eq!(
                edits(process, 0.0).spatial.look,
                SpatialLook::for_process(process)
            );
        }
    }

    #[test]
    fn tone_controls_are_final_pass_only() {
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.5).expect("ev"));
            let neutral = StageParams::from_edits(edits);
            let toned = StageParams::from_edits(edits.with_tone(ToneAdjustments {
                contrast: 40.0,
                shadows: 60.0,
                saturation: -20.0,
                ..ToneAdjustments::IDENTITY
            }));
            assert_ne!(neutral.final_pass, toned.final_pass, "{process:?}");
            assert_eq!(toned.final_pass.tone.contrast, 40.0);
            assert_eq!(neutral.linear_key(source()), toned.linear_key(source()));
            assert_eq!(neutral.spatial_key(source()), toned.spatial_key(source()));
        }
    }

    #[test]
    fn black_white_is_final_pass_only() {
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.5).expect("ev"));
            let neutral = StageParams::from_edits(edits);
            let grey = StageParams::from_edits(edits.with_tone(ToneAdjustments {
                black_white: image_domain::BlackWhiteFilter::Red.black_white(),
                ..ToneAdjustments::IDENTITY
            }));
            assert_ne!(neutral.final_pass, grey.final_pass, "{process:?}");
            assert!(grey.final_pass.tone.black_white.enabled);
            assert_eq!(neutral.linear_key(source()), grey.linear_key(source()));
            assert_eq!(neutral.spatial_key(source()), grey.spatial_key(source()));
        }
    }

    #[test]
    fn colour_mixer_and_calibration_are_final_pass_only() {
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.5).expect("ev"));
            let neutral = StageParams::from_edits(edits);
            let mut tone = ToneAdjustments::IDENTITY;
            tone.colour_mixer.hue[5] = 12.0;
            tone.calibration.red_hue = 10.0;
            let mixed = StageParams::from_edits(edits.with_tone(tone));
            assert_ne!(neutral.final_pass, mixed.final_pass, "{process:?}");
            assert_eq!(mixed.final_pass.tone.colour_mixer.hue[5], 12.0);
            assert_eq!(neutral.linear_key(source()), mixed.linear_key(source()));
            assert_eq!(neutral.spatial_key(source()), mixed.spatial_key(source()));
        }
    }

    #[test]
    fn sharpening_is_spatial_only_and_previews_are_viewport_modes() {
        let sharpened = SharpeningControls {
            amount: 90.0,
            masking: 40.0,
            ..SharpeningControls::DEFAULT
        };
        for process in ProcessVersion::ALL {
            let edits = EditParameters::with_process(process, ExposureEv::new(0.5).expect("ev"));
            let default = StageParams::from_edits(edits);
            let changed = StageParams::from_edits(edits.with_sharpening(sharpened));
            assert_eq!(default.final_pass, changed.final_pass);
            assert_eq!(default.linear_key(source()), changed.linear_key(source()));
            assert_eq!(
                default.spatial.look,
                SpatialLook::for_process(process),
                "default sharpening is the process's own"
            );
            let preview = default.with_preview(SpatialPreview::Mask);
            if default.spatial.is_identity() {
                assert_eq!(changed, default, "{process:?} has no sharpening");
                assert_eq!(preview, default, "nothing to preview");
                continue;
            }
            assert_ne!(default.spatial_key(source()), changed.spatial_key(source()));
            assert_eq!(
                changed.spatial.look,
                SpatialLook::for_edits(process, sharpened, PresenceControls::DEFAULT)
            );
            // A preview keys the spatial stage apart and shows its grey
            // through a neutral final pass, sharing the linear stage.
            assert_eq!(preview.spatial.preview, SpatialPreview::Mask);
            assert_eq!(preview.spatial.look, default.spatial.look);
            assert_eq!(preview.linear_key(source()), default.linear_key(source()));
            assert_ne!(preview.spatial_key(source()), default.spatial_key(source()));
            assert_ne!(
                preview.spatial_key(source()),
                default
                    .with_preview(SpatialPreview::Detail)
                    .spatial_key(source())
            );
            assert_eq!(preview.final_pass.exposure_scale, 1.0);
            assert_eq!(preview.final_pass.tone_curve, None);
            assert!(preview.final_pass.tone.is_identity());
            assert_eq!(default.with_preview(SpatialPreview::Off), default);
            let kernel = preview.spatial.kernel(Some(100), 0.5).expect("kernel");
            assert_eq!(kernel.preview, SpatialPreview::Mask);
        }
    }

    #[test]
    fn presence_is_spatial_stage_only() {
        let edits =
            EditParameters::with_process(ProcessVersion::V6, ExposureEv::new(0.5).expect("ev"));
        let default = StageParams::from_edits(edits);
        assert_eq!(
            StageParams::from_edits(edits.with_presence(PresenceControls::DEFAULT)),
            default
        );
        assert!(!default.spatial.has_clarity());
        assert!(!default.spatial_key(source()).clarity_base);
        let texture = StageParams::from_edits(edits.with_presence(PresenceControls {
            texture: 40.0,
            clarity: 0.0,
            ..PresenceControls::DEFAULT
        }));
        let clarity = StageParams::from_edits(edits.with_presence(PresenceControls {
            texture: 0.0,
            clarity: -40.0,
            ..PresenceControls::DEFAULT
        }));
        for changed in [texture, clarity] {
            assert_eq!(changed.final_pass, default.final_pass);
            assert_eq!(changed.linear_key(source()), default.linear_key(source()));
            assert_ne!(changed.spatial_key(source()), default.spatial_key(source()));
        }
        assert!(!texture.spatial.has_clarity());
        assert!(clarity.spatial.has_clarity());
        assert!(clarity.spatial_key(source()).clarity_base);
        // Processes without a spatial stage ignore presence.
        let old =
            EditParameters::with_process(ProcessVersion::V5, ExposureEv::new(0.5).expect("ev"));
        assert_eq!(
            StageParams::from_edits(old.with_presence(PresenceControls {
                texture: 40.0,
                clarity: 40.0,
                ..PresenceControls::DEFAULT
            })),
            StageParams::from_edits(old)
        );
    }

    fn detail_mask(shape: LocalShape, edits: LocalEdits) -> LocalMask {
        LocalMask {
            parts: image_domain::LocalParts::NONE,
            shape,
            invert: false,
            edits,
        }
    }

    /// A range under local Texture or Clarity (step 6) reads the stage's
    /// input under the final pass's lens vignetting and exposure
    /// ([`RangeScene`]): they key the planes such a mask reaches, and
    /// nothing else does.
    #[test]
    fn the_range_scene_keys_the_stage_only_through_a_detail_mask_s_range() {
        use image_domain::{LocalParts, MaskMode};
        let everywhere = LocalShape::Linear {
            start: (0.0, 2.0),
            end: (0.0, 3.0),
        };
        let texture = LocalEdits {
            texture: 40.0,
            ..LocalEdits::NONE
        };
        let plain = detail_mask(everywhere, texture);
        let ranged = |shape| LocalMask {
            parts: LocalParts::new([(MaskMode::Intersect, shape)]),
            ..plain
        };
        let bright = ranged(LocalShape::Luminance {
            low: 60.0,
            high: 100.0,
            feather: 0.3,
        });
        let blue = ranged(LocalShape::Colour {
            hue: 220.0,
            saturation: 0.4,
            range: 0.3,
            feather: 0.3,
        });
        let edits = |mask: LocalMask, process, ev: f32, lens: f32| {
            let base = EditParameters::with_process(process, ExposureEv::new(ev).expect("ev"));
            EditParameters {
                masks: LocalMasks::new([mask]),
                lens_vignetting: LensVignetting {
                    amount: lens,
                    ..base.lens_vignetting
                },
                ..base
            }
        };
        let stage =
            |mask, process, ev, lens| StageParams::from_edits(edits(mask, process, ev, lens));
        let v13 = ProcessVersion::V13;
        for mask in [plain, bright, blue] {
            let (still, moved) = (stage(mask, v13, 0.0, 0.0), stage(mask, v13, 1.0, 60.0));
            if mask == plain {
                assert_eq!(still.spatial, moved.spatial, "no range, no scene");
                assert_eq!(still.spatial.range_lens, None);
            } else {
                assert_ne!(still.spatial, moved.spatial);
                assert_eq!(moved.spatial.range_exposure, 2.0);
                assert_eq!(moved.spatial.range_lens, moved.final_pass.lens_vignetting);
            }
        }
        // Before process 10 there is no Lens ▸ Vignetting to read under.
        assert_eq!(
            stage(bright, ProcessVersion::V9, 1.0, 60.0)
                .spatial
                .range_lens,
            None
        );
        let stored = (6000.0, 4000.0);
        let key = |mask, ev, lens| {
            let spatial = stage(mask, v13, ev, lens).spatial;
            let detail = spatial.detail_fields(stored, Orientation::NORMAL);
            spatial
                .plane(&detail, [1000.0, 700.0, 1500.0, 1200.0])
                .key(stage(mask, v13, ev, lens).linear_key(source()), false)
        };
        assert_eq!(key(plain, 0.0, 0.0), key(plain, 1.0, 60.0));
        for mask in [bright, blue] {
            assert_ne!(key(mask, 0.0, 0.0), key(mask, 1.0, 0.0));
            assert_ne!(key(mask, 0.0, 0.0), key(mask, 0.0, 60.0));
        }
        // A range under an Exposure-only mask stays out of the stage.
        let exposure_only = LocalMask {
            edits: LocalEdits {
                exposure: 0.5,
                ..LocalEdits::NONE
            },
            ..bright
        };
        assert_eq!(
            stage(exposure_only, v13, 1.0, 60.0).spatial,
            stage(exposure_only, v13, 0.0, 0.0).spatial
        );
    }

    /// The spatial stage's ranges and the final pass's select the same
    /// pixels: for a mask with Texture and Exposure under a luminance and
    /// a colour range, Lens ▸ Vignetting, exposure and a rotated frame, the
    /// stage's weight of a plane pixel under its scene is, bit for bit, the
    /// final pass's weight of that pixel after its lens gain and exposure.
    #[test]
    fn the_spatial_stage_and_the_final_pass_weigh_ranges_on_the_same_pixel() {
        use image_domain::{LocalParts, MaskMode};
        let mask = LocalMask {
            parts: LocalParts::new([
                (
                    MaskMode::Intersect,
                    LocalShape::Luminance {
                        low: 35.0,
                        high: 80.0,
                        feather: 0.4,
                    },
                ),
                (
                    MaskMode::Subtract,
                    LocalShape::Colour {
                        hue: 30.0,
                        saturation: 0.5,
                        range: 0.4,
                        feather: 0.5,
                    },
                ),
            ]),
            ..detail_mask(
                LocalShape::Radial {
                    centre: (0.45, 0.55),
                    radius: (0.4, 0.3),
                    angle: 20.0,
                    feather: 0.6,
                    roundness: 0.5,
                },
                LocalEdits {
                    texture: 50.0,
                    exposure: 0.4,
                    ..LocalEdits::NONE
                },
            )
        };
        let base =
            EditParameters::with_process(ProcessVersion::V13, ExposureEv::new(0.7).expect("ev"));
        let lensed = EditParameters {
            lens_vignetting: LensVignetting {
                amount: 80.0,
                offset_x: 20.0,
                ..base.lens_vignetting
            },
            ..base
        };
        let stages = StageParams::from_edits(EditParameters {
            masks: LocalMasks::new([mask]),
            ..lensed
        });
        let stored = (6000.0, 4000.0);
        let orientation = Orientation::from_exif(6);
        let vignettes = stages.final_pass.vignettes(stored, orientation, None, 0);
        let detail = stages.spatial.detail_fields(stored, orientation);
        assert!(vignettes.lens.is_some() && vignettes.lens == detail.scene.lens);
        let plane = stages
            .spatial
            .plane(&detail, [0.0, 0.0, stored.0, stored.1]);
        assert_eq!(plane.scene, detail.scene);
        let (stage_mask, final_mask) =
            (&plane.fields.as_slice()[0], &vignettes.masks.as_slice()[0]);
        let mut selected = 0;
        for (i, rgb) in [
            [0.02_f32, 0.03, 0.05],
            [0.1, 0.12, 0.2],
            [0.18, 0.18, 0.18],
            [0.3, 0.2, 0.1],
            [0.5, 0.45, 0.6],
            [0.9, 0.7, 0.4],
        ]
        .into_iter()
        .enumerate()
        {
            for point in [
                (500.0, 400.0),
                (3000.0, 2000.0),
                (2400.0, 3100.0),
                (5600.0, 900.0),
            ] {
                let point = (point.0 + i as f64 * 37.0, point.1);
                let lens = vignettes.lens.expect("lens");
                let exposed = lens
                    .apply(rgb, point)
                    .map(|channel| channel * stages.final_pass.exposure_scale);
                assert_eq!(plane.scene.pixel(rgb, point), exposed);
                let weight = final_mask.weight(point, exposed);
                assert_eq!(
                    stage_mask
                        .weight(point, plane.scene.pixel(rgb, point))
                        .to_bits(),
                    weight.to_bits(),
                    "{rgb:?} at {point:?}"
                );
                selected += usize::from(weight > 0.0 && weight < 1.0);
            }
        }
        assert!(selected > 0, "the ranges fade some pixels");
        // A camera profile (#254) maps the final pass's scene after the
        // pixel its ranges read (`viewport_renderer::reference`'s
        // `range_masks_read_the_pixel_before_the_camera_profile`), so it
        // leaves the stage and the scene its ranges read as they are.
        let parts =
            camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Test Camera", 1.0);
        let profile: &'static image_domain::CameraProfile = Box::leak(Box::new(
            image_domain::CameraProfile::new(parts).expect("valid"),
        ));
        let profiled = stages.with_profile(image_domain::ProfileStage::bind(
            image_domain::ProfileRef(profile),
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [1.0, 1.0, 1.0],
        ));
        assert!(profiled.final_pass.profile.is_some());
        assert_eq!(profiled.spatial, stages.spatial);
        assert_eq!(
            profiled.spatial.detail_fields(stored, orientation).scene,
            detail.scene
        );
        // Without a range the plane reads its input as it is.
        let plain = StageParams::from_edits(EditParameters {
            masks: LocalMasks::new([LocalMask {
                parts: LocalParts::NONE,
                ..mask
            }]),
            ..lensed
        });
        let detail = plain.spatial.detail_fields(stored, orientation);
        assert_eq!(
            plain
                .spatial
                .plane(&detail, [0.0, 0.0, stored.0, stored.1])
                .scene,
            RangeScene::IDENTITY
        );
    }

    /// Local Texture and Clarity (#198 step 4) are spatial-stage edits
    /// keyed per plane: a plane no such mask reaches keeps the key it has
    /// without masks, and the final pass never sees them.
    #[test]
    fn local_detail_keys_only_the_planes_its_masks_reach() {
        let corner = LocalShape::Radial {
            centre: (0.2, 0.2),
            radius: (0.1, 0.1),
            angle: 0.0,
            feather: 0.5,
            roundness: 1.0,
        };
        let texture = detail_mask(
            corner,
            LocalEdits {
                texture: -40.0,
                ..LocalEdits::NONE
            },
        );
        let exposure = detail_mask(
            corner,
            LocalEdits {
                exposure: 0.5,
                ..LocalEdits::NONE
            },
        );
        let edits =
            EditParameters::with_process(ProcessVersion::V9, ExposureEv::new(0.5).expect("ev"));
        let plain = StageParams::from_edits(edits);
        let masked = StageParams::from_edits(EditParameters {
            masks: LocalMasks::new([texture, exposure]),
            ..edits
        });
        // The final pass has the Exposure mask only, the stage the Texture one.
        assert_eq!(
            masked.final_pass,
            StageParams::from_edits(EditParameters {
                masks: LocalMasks::new([exposure]),
                ..edits
            })
            .final_pass
        );
        assert_eq!(masked.spatial.masks, LocalMasks::new([texture]));
        assert!(!masked.spatial.has_clarity());
        assert_eq!(masked.spatial_key(source()), plain.spatial_key(source()));
        let stored = (6000.0, 4000.0);
        let fields = masked.spatial.detail_fields(stored, Orientation::NORMAL);
        assert_eq!(fields.fields.len(), 1);
        let linear = masked.linear_key(source());
        // A plane far from the mask is the plane without masks.
        let far = masked
            .spatial
            .plane(&fields, [4000.0, 3000.0, 4500.0, 3500.0]);
        assert_eq!(far.look, plain.spatial.look);
        assert!(far.detail((0.5, 0.5), (1.0, 1.0)).is_none());
        assert_eq!(far.key(linear, true), plain.spatial_key(source()));
        // One under it has its own key and the local terms.
        let near = masked
            .spatial
            .plane(&fields, [1000.0, 700.0, 1500.0, 1200.0]);
        let key = near.key(linear, true);
        assert_ne!(key, plain.spatial_key(source()));
        assert!(key.masks != 0 && !key.clarity_base);
        assert!(
            near.look
                .is_some_and(|look| look.local.texture && !look.local.clarity)
        );
        assert!(near.detail((0.5, 0.5), (1.0, 1.0)).is_some());
        // Clarity in a mask needs the base, wherever the global control is.
        let clarity = StageParams::from_edits(EditParameters {
            masks: LocalMasks::new([detail_mask(
                corner,
                LocalEdits {
                    clarity: 30.0,
                    ..LocalEdits::NONE
                },
            )]),
            ..edits
        });
        assert!(clarity.spatial.has_clarity());
        let fields = clarity.spatial.detail_fields(stored, Orientation::NORMAL);
        let near = clarity
            .spatial
            .plane(&fields, [1000.0, 700.0, 1500.0, 1200.0]);
        assert!(near.key(linear, true).clarity_base && !near.key(linear, false).clarity_base);
        assert_eq!(clarity.final_pass, plain.final_pass);
        // Processes without a spatial stage have no local detail either.
        let old =
            EditParameters::with_process(ProcessVersion::V5, ExposureEv::new(0.5).expect("ev"));
        let old_masked = StageParams::from_edits(EditParameters {
            masks: LocalMasks::new([texture]),
            ..old
        });
        assert_eq!(old_masked, StageParams::from_edits(old));
    }

    #[test]
    fn a_linear_change_invalidates_linear_and_spatial_but_not_source() {
        let neutral = params(0.0);
        let mut warm = neutral;
        warm.linear.matrix[0] = 1.25;
        warm.linear.matrix[8] = 0.8;
        assert!(!warm.linear.is_identity());
        assert_eq!(
            neutral.linear_key(source()).source,
            warm.linear_key(source()).source
        );
        assert_ne!(neutral.linear_key(source()), warm.linear_key(source()));
        assert_ne!(neutral.spatial_key(source()), warm.spatial_key(source()));
    }

    #[test]
    fn white_balance_is_linear_stage_and_keeps_the_source_key() {
        let edits = EditParameters::new(ExposureEv::new(0.0).expect("ev"));
        let as_shot = StageParams::from_edits(edits);
        let warm = StageParams::from_edits(
            edits.with_white_balance(WhiteBalance::Custom(TemperatureTint::new(3200.0, 8.0))),
        );
        assert!(as_shot.linear.is_identity());
        assert!(!warm.linear.is_identity());
        assert!(warm.linear.matrix_is_identity());
        assert_eq!(as_shot.final_pass, warm.final_pass);
        let (a, b) = (as_shot.linear_key(source()), warm.linear_key(source()));
        assert_eq!(a.source, b.source);
        assert_ne!(a, b);
        assert_ne!(as_shot.spatial_key(source()), warm.spatial_key(source()));
        assert_ne!(as_shot.develop_key(source()), warm.develop_key(source()));
        assert_eq!(
            as_shot.develop_key(source()).white_balance,
            WhiteBalanceKey::AsShot
        );
        for white_balance in [
            WhiteBalance::AsShot,
            WhiteBalance::Auto,
            WhiteBalance::Custom(TemperatureTint::new(5500.0, -0.0)),
        ] {
            assert_eq!(
                WhiteBalanceKey::of(white_balance).white_balance(),
                white_balance
            );
        }
        assert_ne!(
            WhiteBalanceKey::of(WhiteBalance::Custom(TemperatureTint::new(5500.0, 0.0))),
            WhiteBalanceKey::of(WhiteBalance::Custom(TemperatureTint::new(5500.0, -0.0)))
        );
    }

    #[test]
    fn source_keys_differ_by_image_tile_halo_and_pipeline() {
        let key = source();
        let mut other_image = key;
        other_image.source = SourceId(8);
        let mut other_tile = key;
        other_tile.tile.col += 1;
        let mut other_level = key;
        other_level.tile.level = LevelKey::HALF;
        let mut other_halo = key;
        other_halo.halo = 8;
        let mut other_pipeline = key;
        other_pipeline.pipeline += 1;
        for other in [
            other_image,
            other_tile,
            other_level,
            other_halo,
            other_pipeline,
        ] {
            assert_ne!(key, other);
            assert_ne!(params(0.0).spatial_key(key), params(0.0).spatial_key(other));
        }
        assert_eq!(key.pipeline, PIPELINE_VERSION);
    }
}
