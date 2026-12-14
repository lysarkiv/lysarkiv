//! Project-owned photo metadata (#191).
//!
//! [`PhotoDetails`] is what `raw-loader` reads from a photo's EXIF, its
//! Fujifilm maker notes, its embedded IPTC-IIM and XMP, and an existing
//! `.xmp` sidecar. The catalog stores it as JSON ([`PhotoDetails::encode`]);
//! a document it cannot decode reads as absent, never as an error. This crate
//! owns no parser: it is the shared vocabulary between `raw-loader`, the
//! catalog and the desktop's Info panel, plus the English labels
//! ([`labels`]) the panel shows.
//!
//! [`formats`] is the one list of RAW formats the app accepts (#275).
//!
//! Values are kept as recorded (EXIF and maker-note codes, raw units), so a
//! later label fix never needs a re-extraction.
//!
//! Phase 2 adds [`DescriptiveEdits`]: the catalog's overrides of the
//! descriptive fields, applied over what the file says and never written
//! into the original.

use serde::{Deserialize, Serialize};

mod edits;
mod export;
pub mod formats;
pub mod labels;

pub use edits::{
    DescriptiveEdits, DescriptiveRecord, EDITS_SCHEMA, EditField, normalize_keywords,
    parse_keywords, same_keyword,
};
pub use export::{ExportKeywords, KeywordExport};

/// The version of the [`PhotoDetails`] JSON document. A document with a
/// newer schema than this build knows decodes as absent.
pub const DETAILS_SCHEMA: u32 = 1;

/// Every metadata field phase 1 reads. Absent values are `None` or empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoDetails {
    pub camera: CameraDetails,
    pub exposure: ExposureDetails,
    pub capture: CaptureDetails,
    /// The Fujifilm maker notes' film-simulation recipe, when present.
    pub fujifilm: Option<FujifilmRecipe>,
    /// The Nikon maker notes' Picture Control, when present (#274).
    pub nikon: Option<NikonPictureControl>,
    /// Descriptive metadata embedded in the file: XMP over IPTC-IIM over
    /// EXIF's `ImageDescription`, `Artist` and `Copyright`.
    pub embedded: Descriptive,
    /// An existing `.xmp` sidecar next to the photo, read-only.
    pub sidecar: Option<Sidecar>,
    pub embedded_gps: Option<GpsPosition>,
    /// Existing candidates, including malformed sidecars (not metadata).
    pub sidecar_stamps: Vec<SidecarStamp>,
}

/// A relative sidecar name and the file version observed before reading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarStamp {
    pub file_name: String,
    pub byte_size: u64,
    pub modified_ns: i64,
}

/// Camera body and lens identification (EXIF IFD0 and Exif IFD).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraDetails {
    /// EXIF `BodySerialNumber` (0xA431).
    pub serial_number: Option<String>,
    /// EXIF `Software` (0x0131); cameras record their firmware here.
    pub firmware: Option<String>,
    /// EXIF `LensMake` (0xA433).
    pub lens_make: Option<String>,
    /// EXIF `LensModel` (0xA434).
    pub lens_model: Option<String>,
    /// EXIF `LensSerialNumber` (0xA435).
    pub lens_serial_number: Option<String>,
    /// EXIF `LensSpecification` (0xA432).
    pub lens_specification: Option<LensSpecification>,
}

/// EXIF `LensSpecification`: focal range and the widest aperture at each
/// end. An unknown aperture (0/0) is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LensSpecification {
    pub focal_min_mm: f64,
    pub focal_max_mm: f64,
    pub aperture_at_min: Option<f64>,
    pub aperture_at_max: Option<f64>,
}

/// How the exposure was made (Exif IFD), as recorded codes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExposureDetails {
    /// `ExposureBiasValue` (0x9204), in EV.
    pub exposure_bias_ev: Option<f64>,
    /// `MeteringMode` (0x9207).
    pub metering_mode: Option<u16>,
    /// `ExposureProgram` (0x8822).
    pub exposure_program: Option<u16>,
    /// `ExposureMode` (0xA402).
    pub exposure_mode: Option<u16>,
    /// `Flash` (0x9209).
    pub flash: Option<u16>,
    /// `WhiteBalance` (0xA403): 0 auto, 1 manual.
    pub white_balance: Option<u16>,
    /// `LightSource` (0x9208).
    pub light_source: Option<u16>,
    /// `FocalLengthIn35mmFilm` (0xA405).
    pub focal_length_35mm: Option<u16>,
}

/// When and where.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureDetails {
    /// `DateTimeOriginal` (0x9003), `YYYY:MM:DD HH:MM:SS` local time.
    pub date_time_original: Option<String>,
    /// `OffsetTimeOriginal` (0x9011), e.g. `+01:00`.
    pub offset_time_original: Option<String>,
    /// `SubSecTimeOriginal` (0x9291), digits only.
    pub subsec_time_original: Option<String>,
    /// The GPS IFD's position.
    pub gps: Option<GpsPosition>,
}

/// A WGS 84 position in signed decimal degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpsPosition {
    pub latitude: f64,
    pub longitude: f64,
    /// Metres above (negative: below) sea level.
    pub altitude_m: Option<f64>,
}

/// The Fujifilm maker notes' image settings, as recorded codes. Tag ids
/// and meanings follow ExifTool's published FujiFilm tag table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FujifilmRecipe {
    /// `FilmMode` (0x1401). Monochrome simulations are in `saturation`.
    pub film_mode: Option<u16>,
    /// `Saturation` (0x1003): the Color setting, or B&W/Acros/Sepia.
    pub saturation: Option<u16>,
    /// `GrainEffectRoughness` (0x1047).
    pub grain_roughness: Option<i32>,
    /// `GrainEffectSize` (0x104C).
    pub grain_size: Option<i32>,
    /// `ColorChromeEffect` (0x1048).
    pub color_chrome: Option<i32>,
    /// `ColorChromeFXBlue` (0x104E).
    pub color_chrome_fx_blue: Option<i32>,
    /// `WhiteBalance` (0x1002).
    pub white_balance: Option<u16>,
    /// `ColorTemperature` (0x1005), in kelvin.
    pub color_temperature: Option<u16>,
    /// `WhiteBalanceFineTune` (0x100A): red and blue, in camera units.
    pub white_balance_shift: Option<[i32; 2]>,
    /// `HighlightTone` (0x1041), raw: the setting is `-raw / 16`.
    pub highlight_tone: Option<i32>,
    /// `ShadowTone` (0x1040), raw: the setting is `-raw / 16`.
    pub shadow_tone: Option<i32>,
    /// `Sharpness` (0x1001).
    pub sharpness: Option<u16>,
    /// `NoiseReduction` (0x100E), the High ISO NR setting.
    pub noise_reduction: Option<u16>,
    /// `NoiseReduction` (0x100B) of older cameras.
    pub noise_reduction_basic: Option<u16>,
    /// `Clarity` (0x100F), raw: the setting is `raw / 1000`.
    pub clarity: Option<i32>,
    /// `DynamicRangeSetting` (0x1402): 0 auto, 1 manual.
    pub dynamic_range_setting: Option<u16>,
    /// `DevelopmentDynamicRange` (0x1403), percent.
    pub development_dynamic_range: Option<u16>,
    /// `AutoDynamicRange` (0x140B), percent.
    pub auto_dynamic_range: Option<u16>,
}

impl FujifilmRecipe {
    /// Whether any field was read.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The Nikon maker notes' Picture Control (`PictureControlData`, 0x0023),
/// as recorded: built-in ones in capitals (`AUTO`, `STANDARD`), custom
/// ones as named in the camera. Tag ids follow ExifTool's published Nikon
/// tag table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NikonPictureControl {
    /// `PictureControlName`.
    pub name: String,
    /// `PictureControlBase`: the Picture Control a custom one is based on.
    pub base: Option<String>,
}

/// Descriptive metadata: IPTC Core's common fields plus XMP basics.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Descriptive {
    pub title: Option<String>,
    pub headline: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    /// Lightroom's `lr:hierarchicalSubject`, `|`-separated.
    pub hierarchical_keywords: Vec<String>,
    pub creators: Vec<String>,
    pub copyright: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator_contact: Option<Box<CreatorContact>>,
    pub location: Location,
    /// `xmp:Rating`, −1 (rejected) to 5.
    pub rating: Option<i32>,
    /// `xmp:Label`, e.g. `Red`.
    pub label: Option<String>,
}

/// IPTC Core Creator Contact Info, distinct from where the photo was made.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreatorContact {
    pub address: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub postal_code: Option<String>,
    pub country: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub website: Option<String>,
}

impl CreatorContact {
    pub fn fields(&self) -> [(&'static str, &Option<String>); 8] {
        [
            ("CiAdrExtadr", &self.address),
            ("CiAdrCity", &self.city),
            ("CiAdrRegion", &self.region),
            ("CiAdrPcode", &self.postal_code),
            ("CiAdrCtry", &self.country),
            ("CiEmailWork", &self.email),
            ("CiTelWork", &self.phone),
            ("CiUrlWork", &self.website),
        ]
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn without_address(self) -> Self {
        Self {
            email: self.email,
            phone: self.phone,
            website: self.website,
            ..Self::default()
        }
    }
}

/// IPTC location fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Location {
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
}

impl Location {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `sublocation, city, state, country`, skipping what is absent.
    pub fn summary(&self) -> Option<String> {
        let parts: Vec<&str> = [&self.sublocation, &self.city, &self.state, &self.country]
            .into_iter()
            .filter_map(|part| part.as_deref())
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

impl Descriptive {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `self` with every absent field taken from `fallback`.
    pub fn or(mut self, fallback: &Self) -> Self {
        fn take(value: &mut Option<String>, fallback: &Option<String>) {
            if value.is_none() {
                value.clone_from(fallback);
            }
        }
        fn take_list(value: &mut Vec<String>, fallback: &[String]) {
            if value.is_empty() {
                *value = fallback.to_vec();
            }
        }
        take(&mut self.title, &fallback.title);
        take(&mut self.headline, &fallback.headline);
        take(&mut self.caption, &fallback.caption);
        take_list(&mut self.keywords, &fallback.keywords);
        take_list(
            &mut self.hierarchical_keywords,
            &fallback.hierarchical_keywords,
        );
        take_list(&mut self.creators, &fallback.creators);
        take(&mut self.copyright, &fallback.copyright);
        if self.creator_contact.is_none() {
            self.creator_contact.clone_from(&fallback.creator_contact);
        }
        take(
            &mut self.location.sublocation,
            &fallback.location.sublocation,
        );
        take(&mut self.location.city, &fallback.location.city);
        take(&mut self.location.state, &fallback.location.state);
        take(&mut self.location.country, &fallback.location.country);
        take(
            &mut self.location.country_code,
            &fallback.location.country_code,
        );
        self.rating = self.rating.or(fallback.rating);
        take(&mut self.label, &fallback.label);
        self
    }

    /// The catalog's JSON document of these fields alone (the
    /// `descriptive_json` column), versioned like [`PhotoDetails::encode`].
    pub fn encode(&self) -> String {
        serde_json::to_string(&DescriptiveDocumentRef {
            schema: DETAILS_SCHEMA,
            descriptive: self,
        })
        .unwrap_or_default()
    }

    /// Decodes [`Self::encode`]'s document; anything else is `None`.
    pub fn decode(json: &str) -> Option<Self> {
        let document: DescriptiveDocument = serde_json::from_str(json).ok()?;
        (document.schema <= DETAILS_SCHEMA).then_some(document.descriptive)
    }
}

#[derive(Deserialize)]
struct DescriptiveDocument {
    schema: u32,
    descriptive: Descriptive,
}

#[derive(Serialize)]
struct DescriptiveDocumentRef<'a> {
    schema: u32,
    descriptive: &'a Descriptive,
}

/// An `.xmp` sidecar found next to the photo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sidecar {
    /// The sidecar's file name (not its path: the folder can move).
    pub file_name: String,
    pub descriptive: Descriptive,
    pub gps: Option<GpsPosition>,
}

#[derive(Serialize, Deserialize)]
struct Document {
    schema: u32,
    details: PhotoDetails,
}

impl PhotoDetails {
    /// Sidecar XMP over embedded XMP over EXIF, without losing the fallback
    /// when a sidecar is removed.
    pub fn gps(&self) -> Option<GpsPosition> {
        self.sidecar
            .as_ref()
            .and_then(|sidecar| sidecar.gps)
            .or(self.embedded_gps)
            .or(self.capture.gps)
    }

    /// Whether nothing at all was read.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The descriptive metadata to show: the sidecar's fields over the
    /// embedded ones (a sidecar is what an editor wrote last).
    pub fn descriptive(&self) -> Descriptive {
        match &self.sidecar {
            Some(sidecar) => sidecar.descriptive.clone().or(&self.embedded),
            None => self.embedded.clone(),
        }
    }

    /// The catalog's JSON document.
    pub fn encode(&self) -> String {
        serde_json::to_string(&DocumentRef {
            schema: DETAILS_SCHEMA,
            details: self,
        })
        .unwrap_or_default()
    }

    /// Decodes [`Self::encode`]'s document; anything else, including a newer
    /// schema, is `None`.
    pub fn decode(json: &str) -> Option<Self> {
        let document: Document = serde_json::from_str(json).ok()?;
        (document.schema <= DETAILS_SCHEMA).then_some(document.details)
    }
}

#[derive(Serialize)]
struct DocumentRef<'a> {
    schema: u32,
    details: &'a PhotoDetails,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PhotoDetails {
        PhotoDetails {
            camera: CameraDetails {
                serial_number: Some("93050060".into()),
                firmware: Some("Digital Camera GFX 50R Ver3.11".into()),
                lens_specification: Some(LensSpecification {
                    focal_min_mm: 45.0,
                    focal_max_mm: 45.0,
                    aperture_at_min: Some(2.8),
                    aperture_at_max: None,
                }),
                ..CameraDetails::default()
            },
            exposure: ExposureDetails {
                exposure_bias_ev: Some(-2.0 / 3.0),
                metering_mode: Some(5),
                ..ExposureDetails::default()
            },
            capture: CaptureDetails {
                gps: Some(GpsPosition {
                    latitude: 55.676,
                    longitude: -12.568,
                    altitude_m: Some(-3.5),
                }),
                ..CaptureDetails::default()
            },
            fujifilm: Some(FujifilmRecipe {
                film_mode: Some(0x600),
                white_balance_shift: Some([-40, 60]),
                ..FujifilmRecipe::default()
            }),
            nikon: Some(NikonPictureControl {
                name: "AUTO".into(),
                base: Some("AUTO".into()),
            }),
            embedded: Descriptive {
                title: Some("Æble – øl".into()),
                keywords: vec!["a".into(), "b".into()],
                ..Descriptive::default()
            },
            sidecar: Some(Sidecar {
                file_name: "DSCF0001.xmp".into(),
                descriptive: Descriptive {
                    caption: Some("from the sidecar".into()),
                    rating: Some(2),
                    ..Descriptive::default()
                },
                ..Sidecar::default()
            }),
            ..PhotoDetails::default()
        }
    }

    #[test]
    fn round_trips_through_the_catalog_document() {
        let details = sample();
        assert_eq!(PhotoDetails::decode(&details.encode()), Some(details));
        let empty = PhotoDetails::default();
        assert!(empty.is_empty());
        assert_eq!(PhotoDetails::decode(&empty.encode()), Some(empty));
    }

    #[test]
    fn malformed_or_newer_documents_are_absent() {
        for json in [
            "",
            "null",
            "{",
            "[]",
            r#"{"schema":2,"details":{}}"#,
            r#"{"schema":1,"details":{"camera":7}}"#,
            r#"{"details":{}}"#,
        ] {
            assert_eq!(PhotoDetails::decode(json), None, "{json}");
        }
        // Unknown fields from a later minor addition are ignored.
        assert_eq!(
            PhotoDetails::decode(r#"{"schema":1,"details":{"future":true}}"#),
            Some(PhotoDetails::default())
        );
    }

    #[test]
    fn descriptive_documents_round_trip() {
        let descriptive = sample().descriptive();
        assert_eq!(
            Descriptive::decode(&descriptive.encode()),
            Some(descriptive)
        );
        assert_eq!(
            Descriptive::decode(r#"{"schema":9,"descriptive":{}}"#),
            None
        );
    }

    #[test]
    fn the_sidecar_wins_field_by_field() {
        let details = sample();
        let merged = details.descriptive();
        assert_eq!(merged.title.as_deref(), Some("Æble – øl"));
        assert_eq!(merged.caption.as_deref(), Some("from the sidecar"));
        assert_eq!(merged.keywords, ["a", "b"]);
        assert_eq!(merged.rating, Some(2));
    }

    #[test]
    fn a_location_summary_skips_absent_parts() {
        let location = Location {
            city: Some("New York".into()),
            country: Some("USA".into()),
            ..Location::default()
        };
        assert_eq!(location.summary().as_deref(), Some("New York, USA"));
        assert_eq!(Location::default().summary(), None);
    }
}
