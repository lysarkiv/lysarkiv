//! Stage keys (#21): `Source → Linear → Spatial`, plus the non-keyed final
//! pass.
//!
//! Each key holds exactly the inputs its stage depends on, so a control
//! invalidates only the stages at and after the one it belongs to:
//!
//! - [`SourceKey`]: which image, which level and tile, the halo and the
//!   pipeline version. No edit is part of it, so no edit ever re-develops.
//! - [`LinearKey`]: the source key plus the per-pixel linear-stage matrix
//!   (white balance and other operations that must precede a spatial one).
//! - [`SpatialKey`]: the linear key plus the spatial-stage parameters.
//! - [`FinalParams`]: exposure and the per-pixel look and display transform
//!   (process 4's base tone curve). They are applied while composing and
//!   invalidate nothing, so their cost is the same at every zoom level.
//!
//! An identity stage is fused: its output *is* its input plane, so no plane
//! is allocated for it. Processes 1 to 5 have only final-pass edits
//! (exposure, plus the base tone curve from process 4), so today both
//! upstream stages are identities; the keys still change exactly when their
//! inputs do, which the tests pin.
//!
//! What a process does at the source (process 2's highlight
//! reconstruction, process 5's lens vignetting correction) is fixed when
//! the source opens: a [`SourceId`] stands for one file developed under one
//! process, and a process change reopens the file under a new id, so no
//! source key can mix processes.

use image_domain::{EditParameters, ProcessVersion, ToneCurve};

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

/// The linear stage: a 3×3 matrix on scene-linear working RGB (row-major).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearParams {
    pub matrix: [f32; 9],
}

impl LinearParams {
    pub const IDENTITY: Self = Self {
        matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    };

    pub fn is_identity(&self) -> bool {
        self.key_bits() == Self::IDENTITY.key_bits()
    }

    /// The exact bits that key the stage (so `-0.0` and `0.0` differ, as
    /// they may in output).
    pub fn key_bits(&self) -> [u32; 9] {
        self.matrix.map(f32::to_bits)
    }
}

/// The spatial stage. No spatial operator exists in process 1, so it is
/// always the identity; operators added later must resample their kernels
/// per level and stay within the tile halo (decision record #4).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SpatialParams {}

impl SpatialParams {
    pub const IDENTITY: Self = Self {};

    pub const fn is_identity(&self) -> bool {
        true
    }
}

/// Per-pixel parameters applied while composing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FinalParams {
    /// Linear-light multiplier (`2^EV`).
    pub exposure_scale: f32,
    /// The base tone curve applied after exposure, if the process has one.
    pub tone_curve: Option<ToneCurve>,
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
                linear: LinearParams::IDENTITY,
                spatial: SpatialParams::IDENTITY,
                final_pass: FinalParams {
                    exposure_scale: edits.exposure.scale(),
                    tone_curve: None,
                },
            },
            // Process 5's vignetting correction happens at the source, so
            // its stages split like process 4's.
            ProcessVersion::V4 | ProcessVersion::V5 => Self {
                linear: LinearParams::IDENTITY,
                spatial: SpatialParams::IDENTITY,
                final_pass: FinalParams {
                    exposure_scale: edits.exposure.scale(),
                    tone_curve: Some(ToneCurve::BASE_V4),
                },
            },
        }
    }

    pub fn linear_key(&self, source: SourceKey) -> LinearKey {
        LinearKey {
            source,
            matrix: self.linear.key_bits(),
        }
    }

    pub fn spatial_key(&self, source: SourceKey) -> SpatialKey {
        SpatialKey {
            linear: self.linear_key(source),
            spatial: self.spatial,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LinearKey {
    pub source: SourceKey,
    pub matrix: [u32; 9],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpatialKey {
    pub linear: LinearKey,
    pub spatial: SpatialParams,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::levels::LevelKey;
    use image_domain::ExposureEv;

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
        StageParams::from_edits(EditParameters::new(ExposureEv::new(ev).expect("ev")))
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
