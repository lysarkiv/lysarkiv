//! What this crate reads of a file beyond `rawler`, per camera maker
//! (#275): one enum dispatch instead of chained fallbacks such as
//! `raf::aspect_ratio(file).or_else(|| nef::aspect_ratio(file))`.
//!
//! The maker is the make the file records in its container: the RAF magic,
//! the X3F magic, the CIFF (Canon CRW) signature or a TIFF file's IFD0
//! `Make`, which is also what `rawler`
//! picks its decoder by. It is read from the bytes, so it is known before
//! `rawler` runs: [`Maker::unsupported_mode`] refuses a file before it is
//! decoded. A maker without project-owned reads is [`Maker::Other`], which
//! returns nothing for every field.

use photo_metadata::PhotoDetails;
use photo_metadata::labels;

use crate::details::tiff::Tiff;
use crate::dynamic_range::AsShotDynamicRange;
use crate::lens::EmbeddedLensData;
use crate::metadata::{AspectRatio, ExifOrientation};
use photo_metadata::formats::SupportTier;

const RAF_MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";
const X3F_MAGIC: &[u8] = b"FOVb";
const MAKE: u16 = 0x010f;

/// A camera maker whose files this crate reads more of than `rawler` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    /// CRW: the embedded JPEG preview `rawler` does not expose. CR2 and
    /// CR3 need nothing beyond `rawler`.
    Canon,
    /// RAF: in-camera aspect, FujiIFD lens profiles, dynamic range,
    /// film simulation.
    Fujifilm,
    /// NEF: crop area, the distortion polynomial of validated bodies,
    /// Picture Control, and the High Efficiency and film-scan refusals.
    Nikon,
    /// X3F (Foveon): refused; Sigma's DNGs are [`Maker::Other`] files.
    Sigma,
    /// Every other maker: nothing beyond `rawler`.
    Other,
}

impl Maker {
    /// The maker of a file's bytes (see the module documentation).
    pub(crate) fn of_file(file: &[u8]) -> Self {
        if file.starts_with(RAF_MAGIC) {
            return Self::Fujifilm;
        }
        if file.starts_with(X3F_MAGIC) {
            return Self::Sigma;
        }
        if crate::crw::is_ciff(file) {
            return Self::Canon;
        }
        Tiff::parse(file)
            .and_then(|tiff| tiff.first_ifd()?.entry(MAKE)?.text())
            .map_or(Self::Other, |make| Self::from_make(&make))
    }

    /// The maker a camera make names, as `rawler` or EXIF report it
    /// ("Fujifilm", "NIKON CORPORATION"…), matched case-insensitively.
    pub fn from_make(make: &str) -> Self {
        let make = make.trim().to_ascii_uppercase();
        if make.starts_with("CANON") {
            Self::Canon
        } else if make.starts_with("FUJIFILM") {
            Self::Fujifilm
        } else if make.starts_with("NIKON") {
            Self::Nikon
        } else if make.starts_with("SIGMA") {
            Self::Sigma
        } else {
            Self::Other
        }
    }

    /// The image aspect set in the camera, in stored orientation.
    pub(crate) fn in_camera_aspect(self, file: &[u8]) -> Option<AspectRatio> {
        match self {
            Self::Fujifilm => crate::raf::aspect_ratio(file),
            Self::Nikon => crate::nef::aspect_ratio(file),
            Self::Canon | Self::Sigma | Self::Other => None,
        }
    }

    /// Whether this maker's in-file lens data is applied to every body it
    /// reads, whatever its tier. Fujifilm's FujiIFD profiles were applied to
    /// every RAF before the tiers existed (the XF10's and X-Pro1's
    /// included), so they still are; any other maker's lens data is applied
    /// only to [`SupportTier::Validated`] bodies.
    pub const fn trusts_lens_data_for_all_bodies(self) -> bool {
        matches!(self, Self::Fujifilm)
    }

    /// The in-file lens corrections this crate applies to a body at `tier`:
    /// none unless it is validated or
    /// [`Self::trusts_lens_data_for_all_bodies`].
    pub(crate) fn embedded_lens_data(self, file: &[u8], tier: SupportTier) -> EmbeddedLensData {
        if tier != SupportTier::Validated && !self.trusts_lens_data_for_all_bodies() {
            return EmbeddedLensData::default();
        }
        match self {
            Self::Fujifilm => crate::raf::embedded_lens_data(file),
            Self::Nikon => crate::nef::embedded_lens_data(file),
            Self::Canon | Self::Sigma | Self::Other => EmbeddedLensData::default(),
        }
    }

    /// The RAF's combined exposure bias.
    pub(crate) fn raw_exposure_bias(self, file: &[u8]) -> Option<f32> {
        match self {
            Self::Fujifilm => crate::raf::raw_exposure_bias(file),
            Self::Canon | Self::Nikon | Self::Sigma | Self::Other => None,
        }
    }

    /// The camera's dynamic range setting.
    pub(crate) fn as_shot_dynamic_range(self, file: &[u8]) -> Option<AsShotDynamicRange> {
        match self {
            Self::Fujifilm => crate::raf::as_shot_dynamic_range(file),
            Self::Canon | Self::Nikon | Self::Sigma | Self::Other => None,
        }
    }

    /// The name of the camera's look, as the camera shows it: the Fujifilm
    /// film simulation or the Nikon Picture Control. `None` for other
    /// makers and when the file records none.
    pub fn look_name(self, details: &PhotoDetails) -> Option<String> {
        match self {
            Self::Fujifilm => details.fujifilm.as_ref().and_then(labels::film_simulation),
            Self::Nikon => details
                .nikon
                .as_ref()
                .map(|control| labels::picture_control(&control.name)),
            Self::Canon | Self::Sigma | Self::Other => None,
        }
    }

    /// The embedded JPEG preview this crate reads where `rawler` exposes
    /// none: a Canon CRW's `JpgFromRaw`, or a Sigma X3F's JPEG image
    /// section (#282).
    pub(crate) fn embedded_jpeg(self, file: &[u8]) -> Option<&[u8]> {
        match self {
            Self::Canon => crate::crw::embedded_jpeg(file),
            Self::Sigma => crate::x3f::embedded_jpeg(file),
            Self::Fujifilm | Self::Nikon | Self::Other => None,
        }
    }

    /// The capture time a maker records outside EXIF (a Canon CRW's CIFF
    /// `TimeStamp`), as EXIF writes it; `None` when the file has EXIF or
    /// records none.
    pub(crate) fn capture_time(self, file: &[u8]) -> Option<String> {
        match self {
            Self::Canon => crate::crw::capture_time(file),
            Self::Fujifilm | Self::Nikon | Self::Sigma | Self::Other => None,
        }
    }

    /// The orientation a maker records outside EXIF (a Canon CRW's CIFF
    /// `ImageInfo` rotation); `None` when the file has EXIF or records none.
    pub(crate) fn orientation(self, file: &[u8]) -> Option<ExifOrientation> {
        match self {
            Self::Canon => crate::crw::orientation(file),
            Self::Fujifilm | Self::Nikon | Self::Sigma | Self::Other => None,
        }
    }

    /// The exposure a maker records outside EXIF (a Canon CRW's CIFF
    /// `ShotInfo`); `None` when the file records none there.
    pub(crate) fn exposure(self, file: &[u8]) -> Option<crate::crw::Exposure> {
        match self {
            Self::Canon => crate::crw::exposure(file),
            Self::Fujifilm | Self::Nikon | Self::Sigma | Self::Other => None,
        }
    }

    /// Why the file cannot be decoded, when that is known from its bytes
    /// before `rawler` runs; `None` when it may be.
    pub(crate) fn unsupported_mode(self, file: &[u8]) -> Option<String> {
        match self {
            Self::Nikon => {
                crate::nef::film_scan(file).or_else(|| crate::nef::unsupported_compression(file))
            }
            Self::Sigma if file.starts_with(X3F_MAGIC) => Some(
                "Sigma X3F (Foveon) files are not supported: the sensor has no colour filter \
                 array"
                    .to_owned(),
            ),
            Self::Fujifilm | Self::Canon | Self::Sigma | Self::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::tiff::build::Writer;

    fn tiff_with_make(make: &str) -> Vec<u8> {
        let writer = Writer {
            little_endian: true,
        };
        writer.tiff(vec![writer.field_ascii(MAKE, make)])
    }

    #[test]
    fn the_maker_is_the_make_the_file_records() {
        let mut raf = RAF_MAGIC.to_vec();
        raf.resize(256, 0);
        assert_eq!(Maker::of_file(&raf), Maker::Fujifilm);
        assert_eq!(Maker::of_file(b"FOVb\0\0\0\0"), Maker::Sigma);
        assert_eq!(
            Maker::of_file(&tiff_with_make("NIKON CORPORATION")),
            Maker::Nikon
        );
        assert_eq!(Maker::of_file(&tiff_with_make("Nikon")), Maker::Nikon);
        assert_eq!(Maker::of_file(&tiff_with_make("Canon")), Maker::Canon);
        assert_eq!(Maker::of_file(b"II\x1a\0\0\0HEAPCCDR"), Maker::Canon);
        assert_eq!(Maker::of_file(&tiff_with_make("Pentax")), Maker::Other);
        assert_eq!(Maker::of_file(&tiff_with_make("SIGMA")), Maker::Sigma);
        assert_eq!(Maker::of_file(b"not a raw file"), Maker::Other);
        assert_eq!(Maker::of_file(&[]), Maker::Other);
    }

    #[test]
    fn rawler_makes_name_the_same_makers() {
        assert_eq!(Maker::from_make("Fujifilm"), Maker::Fujifilm);
        assert_eq!(Maker::from_make("FUJIFILM"), Maker::Fujifilm);
        assert_eq!(Maker::from_make("Nikon"), Maker::Nikon);
        assert_eq!(Maker::from_make(" NIKON CORPORATION "), Maker::Nikon);
        assert_eq!(Maker::from_make("Sigma"), Maker::Sigma);
        assert_eq!(Maker::from_make("Canon"), Maker::Canon);
        assert_eq!(Maker::from_make("PENTAX Corporation"), Maker::Other);
        assert_eq!(Maker::from_make(""), Maker::Other);
    }

    #[test]
    fn only_fujifilm_lens_data_reaches_bodies_that_are_not_validated() {
        assert!(Maker::Fujifilm.trusts_lens_data_for_all_bodies());
        for maker in [Maker::Canon, Maker::Nikon, Maker::Sigma, Maker::Other] {
            assert!(!maker.trusts_lens_data_for_all_bodies(), "{maker:?}");
        }
    }

    #[test]
    fn another_maker_returns_nothing() {
        let file = tiff_with_make("Canon");
        let maker = Maker::of_file(&file);
        assert_eq!(maker.in_camera_aspect(&file), None);
        assert_eq!(
            maker.embedded_lens_data(&file, SupportTier::Validated),
            EmbeddedLensData::default()
        );
        assert_eq!(maker.as_shot_dynamic_range(&file), None);
        assert_eq!(maker.unsupported_mode(&file), None);
        let details = PhotoDetails {
            fujifilm: Some(photo_metadata::FujifilmRecipe {
                film_mode: Some(0x600),
                ..Default::default()
            }),
            ..PhotoDetails::default()
        };
        assert_eq!(maker.look_name(&details), None);
        assert_eq!(
            Maker::Fujifilm.look_name(&details).as_deref(),
            Some("Classic Chrome")
        );
    }

    #[test]
    fn only_an_x3f_is_refused_as_sigma() {
        let refusal = Maker::of_file(b"FOVb\0\0\0\0").unsupported_mode(b"FOVb\0\0\0\0");
        assert!(refusal.is_some_and(|message| message.contains("X3F")));
        let dng = tiff_with_make("SIGMA");
        assert_eq!(Maker::of_file(&dng).unsupported_mode(&dng), None);
    }
}
