//! The Info panel's rows (#191): a photo's read-only metadata in sections,
//! from its catalog row (always) and the details the indexer stored
//! ([`catalog_sqlite::Library::photo_details`], once indexed by extractor
//! 3). Sections with nothing to show are left out. The same rows are
//! `ui.inspect`'s `info`, so a check sees what the panel shows.

use catalog_sqlite::{DevelopReport, IndexState, LibraryPhoto, LightroomLink};
use lightroom_import::PhotoReport;
use photo_metadata::{PhotoDetails, labels};
use serde_json::{Value, json};

use super::reference::{self, Status};
use crate::InfoRow;

/// One section: its title and `(label, value)` rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<(&'static str, String)>,
}

pub const CAMERA: &str = "Camera & Lens";
pub const EXPOSURE: &str = "Exposure";
pub const CAPTURE: &str = "Capture";
pub const RECIPE: &str = "Fujifilm recipe";
pub const PICTURE_CONTROL: &str = "Nikon Picture Control";
pub const IPTC: &str = "IPTC";
pub const FILE: &str = "File";
pub const LIGHTROOM: &str = "Lightroom";

struct Builder {
    title: &'static str,
    rows: Vec<(&'static str, String)>,
}

impl Builder {
    fn new(title: &'static str) -> Self {
        Self {
            title,
            rows: Vec::new(),
        }
    }

    fn row(&mut self, label: &'static str, value: Option<String>) -> &mut Self {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            self.rows.push((label, value));
        }
        self
    }

    fn finish(self, sections: &mut Vec<Section>) {
        if !self.rows.is_empty() {
            sections.push(Section {
                title: self.title,
                rows: self.rows,
            });
        }
    }
}

/// The sections for `photo`, with `details` when the catalog has them.
pub fn sections(photo: &LibraryPhoto, details: Option<&PhotoDetails>) -> Vec<Section> {
    let metadata = photo.metadata.as_ref();
    let mut sections = Vec::new();

    let mut camera = Builder::new(CAMERA);
    let body = metadata.map(|metadata| {
        [metadata.make.as_deref(), metadata.model.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    });
    camera.row("Camera", body);
    camera.row("Support", support_note(photo));
    if let Some(details) = details {
        camera
            .row("Serial", details.camera.serial_number.clone())
            .row("Firmware", details.camera.firmware.clone());
    }
    let lens = details
        .and_then(|details| details.camera.lens_model.clone())
        .or_else(|| metadata.and_then(|metadata| metadata.lens.clone()));
    camera.row("Lens", lens);
    if let Some(details) = details {
        camera
            .row("Lens make", details.camera.lens_make.clone())
            .row("Lens serial", details.camera.lens_serial_number.clone())
            .row(
                "Lens range",
                details
                    .camera
                    .lens_specification
                    .as_ref()
                    .map(labels::lens_specification),
            );
    }
    camera.finish(&mut sections);

    let mut exposure = Builder::new(EXPOSURE);
    if let Some(metadata) = metadata {
        exposure
            .row(
                "Shutter",
                metadata.exposure_time.map(|time| {
                    if time.numerator == 1 || time.denominator == 0 {
                        format!("{}/{} s", time.numerator, time.denominator)
                    } else if time.numerator % time.denominator == 0 {
                        format!("{} s", time.numerator / time.denominator)
                    } else {
                        let seconds = f64::from(time.numerator) / f64::from(time.denominator);
                        if seconds >= 0.3 {
                            format!("{seconds:.1} s")
                        } else {
                            format!("1/{:.0} s", 1.0 / seconds)
                        }
                    }
                }),
            )
            .row(
                "Aperture",
                metadata
                    .f_number
                    .map(|f_number| format!("f/{}", trim(f64::from(f_number), 1))),
            )
            .row("ISO", metadata.iso.map(|iso| iso.to_string()));
        let full_frame = details.and_then(|details| details.exposure.focal_length_35mm);
        exposure.row(
            "Focal length",
            metadata.focal_length_mm.map(|focal| {
                let focal = format!("{} mm", trim(f64::from(focal), 1));
                match full_frame {
                    Some(equivalent) if equivalent > 0 => {
                        format!("{focal} ({equivalent} mm in 35 mm)")
                    }
                    _ => focal,
                }
            }),
        );
    }
    if let Some(details) = details {
        let recorded = &details.exposure;
        exposure
            .row(
                "Compensation",
                recorded.exposure_bias_ev.map(labels::exposure_bias),
            )
            .row(
                "Program",
                recorded.exposure_program.map(labels::exposure_program),
            )
            .row("Mode", recorded.exposure_mode.map(labels::exposure_mode))
            .row(
                "Metering",
                recorded.metering_mode.map(labels::metering_mode),
            )
            .row("Flash", recorded.flash.map(labels::flash))
            .row(
                "White balance",
                recorded.white_balance.map(|code| {
                    let mode = labels::exif_white_balance(code);
                    match recorded.light_source.filter(|source| *source != 0) {
                        Some(source) => format!("{mode}, {}", labels::light_source(source)),
                        None => mode,
                    }
                }),
            );
    }
    exposure.finish(&mut sections);

    let mut capture = Builder::new(CAPTURE);
    let recorded = details.map(|details| &details.capture);
    let time = recorded
        .and_then(|capture| capture.date_time_original.as_deref())
        .map(|time| {
            labels::capture_time(
                time,
                recorded.and_then(|capture| capture.offset_time_original.as_deref()),
            )
        })
        .or_else(|| {
            metadata.and_then(|metadata| {
                metadata.capture_time.as_deref().map(|time| {
                    labels::capture_time(
                        &time.replace('T', " "),
                        metadata.capture_utc_offset.as_deref(),
                    )
                })
            })
        });
    capture.row("Captured", time);
    if let Some(gps) = details.and_then(PhotoDetails::gps) {
        capture
            .row("Position", Some(labels::gps_position(&gps)))
            .row("Altitude", gps.altitude_m.map(labels::altitude));
    }
    if let Some(metadata) = metadata {
        capture
            .row(
                "Dimensions",
                metadata
                    .width
                    .zip(metadata.height)
                    .map(|(width, height)| format!("{width} \u{d7} {height}")),
            )
            .row(
                "Aspect",
                metadata
                    .in_camera_aspect
                    .map(|aspect| in_camera_aspect(aspect, metadata.width.zip(metadata.height))),
            );
    }
    capture.finish(&mut sections);

    if let Some(recipe) = details.and_then(|details| details.fujifilm.as_ref()) {
        let mut fuji = Builder::new(RECIPE);
        fuji.row("Film simulation", labels::film_simulation(recipe))
            .row(
                "Grain",
                labels::grain(recipe.grain_roughness, recipe.grain_size),
            )
            .row("Color chrome", recipe.color_chrome.map(labels::effect))
            .row(
                "Chrome FX blue",
                recipe.color_chrome_fx_blue.map(labels::effect),
            )
            .row(
                "White balance",
                recipe
                    .white_balance
                    .map(|code| labels::white_balance(code, recipe.color_temperature)),
            )
            .row(
                "WB shift",
                recipe.white_balance_shift.map(labels::white_balance_shift),
            )
            .row("Highlights", recipe.highlight_tone.map(labels::tone))
            .row("Shadows", recipe.shadow_tone.map(labels::tone))
            .row("Color", recipe.saturation.and_then(labels::color))
            .row("Sharpness", recipe.sharpness.map(labels::sharpness))
            .row(
                "Noise reduction",
                labels::noise_reduction(recipe.noise_reduction, recipe.noise_reduction_basic),
            )
            .row("Clarity", recipe.clarity.map(labels::clarity))
            .row("Dynamic range", labels::dynamic_range(recipe));
        fuji.finish(&mut sections);
    }
    if let Some(control) = details.and_then(|details| details.nikon.as_ref()) {
        let mut nikon = Builder::new(PICTURE_CONTROL);
        nikon
            .row(
                "Picture Control",
                Some(labels::picture_control(&control.name)),
            )
            .row(
                "Based on",
                control
                    .base
                    .as_deref()
                    .filter(|base| !base.eq_ignore_ascii_case(&control.name))
                    .map(labels::picture_control),
            );
        nikon.finish(&mut sections);
    }

    // The catalog's edits over the file's own (#191, phase 2).
    let descriptive = photo
        .effective_descriptive()
        .cloned()
        .or_else(|| details.map(PhotoDetails::descriptive));
    if let Some(descriptive) = descriptive {
        let list = |items: &[String]| (!items.is_empty()).then(|| items.join(", "));
        let mut iptc = Builder::new(IPTC);
        iptc.row("Title", descriptive.title.clone())
            .row("Headline", descriptive.headline.clone())
            .row("Caption", descriptive.caption.clone())
            .row("Keywords", list(&descriptive.keywords))
            .row("Creator", list(&descriptive.creators))
            .row("Copyright", descriptive.copyright.clone())
            .row("Location", descriptive.location.summary())
            .row(
                "XMP rating",
                descriptive.rating.map(|rating| match rating {
                    -1 => "Rejected".to_owned(),
                    rating => rating.to_string(),
                }),
            )
            .row("XMP label", descriptive.label.clone());
        iptc.finish(&mut sections);
    }

    let mut file = Builder::new(FILE);
    file.row("Name", Some(photo.file_name.clone()))
        .row(
            "Folder",
            photo
                .path
                .parent()
                .map(|folder| folder.display().to_string()),
        )
        .row("Format", Some(photo.format.to_uppercase()))
        .row(
            "Size",
            photo
                .identity
                .as_ref()
                .map(|identity| file_size(identity.byte_size)),
        );
    if let Some(details) = details {
        file.row(
            "Sidecar",
            Some(
                details
                    .sidecar
                    .as_ref()
                    .map_or_else(|| "None".to_owned(), |sidecar| sidecar.file_name.clone()),
            ),
        );
        file.row(
            "Sidecar state",
            Some(
                if details.sidecar.is_some() {
                    "Read (archive edits take priority)"
                } else if details.sidecar_stamps.is_empty() {
                    "Absent"
                } else {
                    "Unreadable, malformed or oversized (ignored)"
                }
                .to_owned(),
            ),
        );
    }
    let status = match photo.index_state {
        IndexState::Indexed if details.is_none() => Some("Details not read yet".to_owned()),
        IndexState::Indexed => None,
        IndexState::Pending => Some("Not indexed yet".to_owned()),
        IndexState::Unsupported | IndexState::Failed => Some(
            photo
                .index_message
                .clone()
                .unwrap_or_else(|| "Unreadable".to_owned()),
        ),
    };
    file.row("Status", status);
    file.finish(&mut sections);
    sections
}

/// The quiet "Camera not validated" line of a photo whose camera opens
/// but has no pinned fixture (#275): only for an indexed photo, since an
/// unsupported one says why in Status instead.
fn support_note(photo: &LibraryPhoto) -> Option<String> {
    let metadata = photo.metadata.as_ref()?;
    if photo.index_state != IndexState::Indexed {
        return None;
    }
    let tier = raw_loader::camera_tier(
        metadata.make.as_deref().unwrap_or_default(),
        metadata.model.as_deref().unwrap_or_default(),
        &photo.format,
    );
    tier.note().map(str::to_owned)
}

/// The Lightroom section of a photo imported from a Lightroom catalog
/// (#185): the catalog, the original's path as Lightroom recorded it, and
/// its reference: cached, why there is none, or available (`status` is
/// `None`) to extract on first view.
///
/// With `develop`, what its develop settings import brought (#319): what
/// was carried, what not, and how close it comes to Lightroom's preview
/// (`measuring` while the background measurement runs).
pub fn lightroom(
    link: &LightroomLink,
    status: Option<&Status>,
    develop: Option<&DevelopReport>,
    measuring: bool,
) -> Section {
    let reference = match status {
        Some(Status::Cached(width, height)) => format!("Cached, {width} × {height} (O in Develop)"),
        Some(Status::None(reason)) => format!("None: {reason}"),
        None => "Available (O in Develop)".to_owned(),
    };
    let mut section = Builder::new(LIGHTROOM);
    section
        .row("Catalog", Some(reference::file_name(&link.catalog_path)))
        .row("Path", Some(link.image.lightroom_path.clone()))
        .row("Reference", Some(reference));
    if let Some(develop) = develop {
        let report = PhotoReport::parse(&develop.report_json);
        section
            .row(
                "Develop",
                Some(match &report {
                    Some(report) => format!("From Lightroom: {}", report.carried_text()),
                    None => "From Lightroom".to_owned(),
                }),
            )
            .row(
                "Not carried",
                report
                    .as_ref()
                    .map(|report| match report.not_carried.len() {
                        0 => "Nothing".to_owned(),
                        _ => report.not_carried.join("; "),
                    }),
            )
            .row(
                "ΔE",
                Some(match develop.delta_e {
                    Some(delta_e) => format!("{delta_e:.1} against Lightroom's preview"),
                    None if measuring => "Measuring…".to_owned(),
                    None => "Not measured".to_owned(),
                }),
            );
    }
    Section {
        title: section.title,
        rows: section.rows,
    }
}

/// `value` with at most `decimals` decimals and no trailing zeros.
fn trim(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// A byte count in MB (decimal, as Finder shows it).
fn file_size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1e3).max(1.0))
    }
}

/// The panel's flat rows: each section's heading, then its lines.
pub fn rows(sections: &[Section]) -> Vec<InfoRow> {
    let mut rows = Vec::new();
    for section in sections {
        rows.push(InfoRow {
            heading: true,
            label: section.title.into(),
            value: Default::default(),
        });
        for (label, value) in &section.rows {
            rows.push(InfoRow {
                heading: false,
                label: (*label).into(),
                value: value.as_str().into(),
            });
        }
    }
    rows
}

pub(super) fn show_saved_sidecar(sections: &mut [Section], name: &str) {
    let Some(file) = sections.iter_mut().find(|section| section.title == FILE) else {
        return;
    };
    for (label, text) in [
        ("Sidecar", name),
        ("Sidecar state", "Saved by this archive"),
    ] {
        if let Some((_, value)) = file.rows.iter_mut().find(|(row, _)| *row == label) {
            *value = text.to_owned();
        } else {
            file.rows.push((label, text.to_owned()));
        }
    }
}

/// `ui.inspect`'s `info`: the photo, the sections as shown and the stored
/// details as recorded (codes and raw units).
pub fn report(
    photo: &LibraryPhoto,
    details: Option<&PhotoDetails>,
    sections: &[Section],
    shown: bool,
) -> Value {
    json!({
        "shown": shown,
        "photo": photo.file_name,
        "sections": sections
            .iter()
            .map(|section| json!({
                "title": section.title,
                "rows": section
                    .rows
                    .iter()
                    .map(|(label, value)| json!({ "label": label, "value": value }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "details": details.map(|details| serde_json::to_value(details).unwrap_or(Value::Null)),
    })
}

/// The value of `label` in section `title` (the info overlay's tokens,
/// src/info_overlay.rs, and tests).
pub fn value<'a>(sections: &'a [Section], title: &str, label: &str) -> Option<&'a str> {
    sections
        .iter()
        .find(|section| section.title == title)?
        .rows
        .iter()
        .find(|(row, _)| *row == label)
        .map(|(_, value)| value.as_str())
}

/// The aspect the camera was set to and, when it crops the frame the
/// Dimensions row gives, the size of that crop (#519), so the two rows agree.
fn in_camera_aspect((across, down): (u32, u32), frame: Option<(u32, u32)>) -> String {
    let ratio = format!("{across}:{down}");
    let Some((width, height)) = frame.filter(|_| across > 0 && down > 0) else {
        return ratio;
    };
    let (wide, high) = (u64::from(width), u64::from(height));
    let (across, down) = (u64::from(across), u64::from(down));
    let (crop_width, crop_height) = if wide * down >= high * across {
        (high * across / down, high)
    } else {
        (wide, wide * down / across)
    };
    // Rounding in the camera's numbers is not a crop.
    if crop_width * 100 >= wide * 99 && crop_height * 100 >= high * 99 {
        return ratio;
    }
    format!("{ratio}, cropped in camera to {crop_width} \u{d7} {crop_height}")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use catalog_sqlite::{
        Availability, Culling, ExposureTime, FileIdentity, PhotoId, PhotoMetadata,
    };
    use photo_metadata::{
        CameraDetails, Descriptive, FujifilmRecipe, NikonPictureControl, Sidecar,
    };

    use super::*;

    pub(crate) fn photo(index_state: IndexState) -> LibraryPhoto {
        LibraryPhoto {
            id: PhotoId::from_catalog("a"),
            path: PathBuf::from("/Photos/2024/DSCF0001.RAF"),
            file_name: "DSCF0001.RAF".into(),
            format: "raf".into(),
            volume: catalog_sqlite::VolumeId::from_catalog(1),
            availability: Availability::Online,
            missing_when_scanned: false,
            index_state,
            index_message: None,
            identity: Some(FileIdentity {
                byte_size: 52_400_000,
                modified_ns: 1,
                change_token: String::new(),
            }),
            fingerprint: None,
            metadata: Some(PhotoMetadata {
                capture_time: Some("2024-05-01T10:20:30".into()),
                capture_utc_offset: Some("+02:00".into()),
                make: Some("FUJIFILM".into()),
                model: Some("X-Pro2".into()),
                lens: Some("XF50mmF2 R WR".into()),
                iso: Some(500),
                f_number: Some(2.0),
                exposure_time: Some(ExposureTime {
                    numerator: 1,
                    denominator: 250,
                }),
                focal_length_mm: Some(50.0),
                orientation: 1,
                width: Some(6032),
                height: Some(4032),
                in_camera_aspect: Some((3, 2)),
            }),
            thumbnail: None,
            preview: None,
            culling: Culling::default(),
            has_develop_state: false,
            descriptive: None,
            keywords: Default::default(),
            version_count: 1,
        }
    }

    #[test]
    fn without_details_the_catalog_row_still_shows() {
        let sections = sections(&photo(IndexState::Indexed), None);
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, [CAMERA, EXPOSURE, CAPTURE, FILE]);
        assert_eq!(value(&sections, CAMERA, "Camera"), Some("FUJIFILM X-Pro2"));
        assert_eq!(value(&sections, EXPOSURE, "Shutter"), Some("1/250 s"));
        assert_eq!(value(&sections, EXPOSURE, "Aperture"), Some("f/2"));
        assert_eq!(
            value(&sections, CAPTURE, "Captured"),
            Some("2024-05-01 10:20:30 +02:00")
        );
        assert_eq!(value(&sections, CAPTURE, "Dimensions"), Some("6032 × 4032"));
        assert_eq!(value(&sections, CAPTURE, "Aspect"), Some("3:2"));
        assert_eq!(value(&sections, FILE, "Size"), Some("52.4 MB"));
        assert_eq!(value(&sections, FILE, "Format"), Some("RAF"));
        assert_eq!(
            value(&sections, FILE, "Status"),
            Some("Details not read yet")
        );
        assert_eq!(value(&sections, FILE, "Sidecar"), None);
    }

    #[test]
    fn details_fill_every_section_and_the_sidecar_wins() {
        let details = PhotoDetails {
            camera: CameraDetails {
                serial_number: Some("93050060".into()),
                lens_serial_number: Some("76A10428".into()),
                ..CameraDetails::default()
            },
            exposure: photo_metadata::ExposureDetails {
                exposure_bias_ev: Some(-2.0 / 3.0),
                metering_mode: Some(5),
                exposure_program: Some(3),
                flash: Some(16),
                focal_length_35mm: Some(75),
                ..Default::default()
            },
            fujifilm: Some(FujifilmRecipe {
                film_mode: Some(0x600),
                saturation: Some(0x80),
                grain_roughness: Some(32),
                grain_size: Some(16),
                color_chrome: Some(64),
                white_balance_shift: Some([40, -20]),
                highlight_tone: Some(-16),
                shadow_tone: Some(16),
                clarity: Some(-2000),
                ..FujifilmRecipe::default()
            }),
            embedded: Descriptive {
                creators: vec!["FRANCISCO CRIBARI".into()],
                keywords: vec!["Embedded".into()],
                ..Descriptive::default()
            },
            sidecar: Some(Sidecar {
                file_name: "DSCF0001.xmp".into(),
                descriptive: Descriptive {
                    keywords: vec!["Lisbon".into(), "Street".into()],
                    rating: Some(4),
                    ..Descriptive::default()
                },
                ..Sidecar::default()
            }),
            ..PhotoDetails::default()
        };
        let sections = sections(&photo(IndexState::Indexed), Some(&details));
        let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, [CAMERA, EXPOSURE, CAPTURE, RECIPE, IPTC, FILE]);
        assert_eq!(value(&sections, CAMERA, "Serial"), Some("93050060"));
        assert_eq!(
            value(&sections, EXPOSURE, "Compensation"),
            Some("\u{2212}2/3 EV")
        );
        assert_eq!(
            value(&sections, EXPOSURE, "Focal length"),
            Some("50 mm (75 mm in 35 mm)")
        );
        assert_eq!(
            value(&sections, RECIPE, "Film simulation"),
            Some("Classic Chrome")
        );
        assert_eq!(value(&sections, RECIPE, "Grain"), Some("Weak, small"));
        assert_eq!(value(&sections, RECIPE, "Color chrome"), Some("Strong"));
        assert_eq!(
            value(&sections, RECIPE, "WB shift"),
            Some("R +2, B \u{2212}1")
        );
        assert_eq!(value(&sections, RECIPE, "Highlights"), Some("+1"));
        assert_eq!(value(&sections, RECIPE, "Shadows"), Some("\u{2212}1"));
        assert_eq!(value(&sections, RECIPE, "Color"), Some("+1"));
        assert_eq!(value(&sections, RECIPE, "Clarity"), Some("\u{2212}2"));
        assert_eq!(value(&sections, IPTC, "Keywords"), Some("Lisbon, Street"));
        assert_eq!(value(&sections, IPTC, "Creator"), Some("FRANCISCO CRIBARI"));
        assert_eq!(value(&sections, IPTC, "XMP rating"), Some("4"));
        assert_eq!(value(&sections, FILE, "Sidecar"), Some("DSCF0001.xmp"));
        assert_eq!(value(&sections, FILE, "Status"), None);

        let rows = rows(&sections);
        assert!(rows[0].heading && rows[0].label == CAMERA);
        assert_eq!(
            rows.iter().filter(|row| row.heading).count(),
            sections.len()
        );
        let report = report(&photo(IndexState::Indexed), Some(&details), &sections, true);
        assert_eq!(report["sections"][3]["title"], RECIPE);
        assert_eq!(report["details"]["fujifilm"]["film_mode"], 0x600);
    }

    #[test]
    fn a_nikon_picture_control_takes_the_recipe_s_place() {
        let auto = PhotoDetails {
            nikon: Some(NikonPictureControl {
                name: "AUTO".into(),
                base: Some("AUTO".into()),
            }),
            ..PhotoDetails::default()
        };
        let rows = sections(&photo(IndexState::Indexed), Some(&auto));
        assert!(rows.iter().all(|section| section.title != RECIPE));
        assert_eq!(
            value(&rows, PICTURE_CONTROL, "Picture Control"),
            Some("Auto")
        );
        assert_eq!(value(&rows, PICTURE_CONTROL, "Based on"), None);
        let custom = PhotoDetails {
            nikon: Some(NikonPictureControl {
                name: "MY PC-1".into(),
                base: Some("LANDSCAPE".into()),
            }),
            ..PhotoDetails::default()
        };
        let rows = sections(&photo(IndexState::Indexed), Some(&custom));
        assert_eq!(
            value(&rows, PICTURE_CONTROL, "Picture Control"),
            Some("MY PC-1")
        );
        assert_eq!(value(&rows, PICTURE_CONTROL, "Based on"), Some("Landscape"));
    }

    #[test]
    fn an_unvalidated_camera_has_a_quiet_note() {
        let validated = sections(&photo(IndexState::Indexed), None);
        assert_eq!(value(&validated, CAMERA, "Support"), None);
        let mut canon = photo(IndexState::Indexed);
        let metadata = canon.metadata.as_mut().expect("metadata");
        metadata.make = Some("Canon".into());
        metadata.model = Some("EOS 10D".into());
        let opens = sections(&canon, None);
        assert_eq!(
            value(&opens, CAMERA, "Support"),
            Some("Camera not validated")
        );
        let report = report(&canon, None, &opens, true);
        assert_eq!(report["sections"][0]["rows"][1]["label"], "Support");
        canon.index_state = IndexState::Unsupported;
        assert_eq!(value(&sections(&canon, None), CAMERA, "Support"), None);
    }

    #[test]
    fn an_in_camera_crop_says_its_size() {
        // A GFX 50R set to 65:24 (#519).
        assert_eq!(
            in_camera_aspect((65, 24), Some((8256, 6192))),
            "65:24, cropped in camera to 8256 \u{d7} 3048"
        );
        assert_eq!(
            in_camera_aspect((1, 1), Some((8256, 6192))),
            "1:1, cropped in camera to 6192 \u{d7} 6192"
        );
        assert_eq!(in_camera_aspect((4, 3), Some((8256, 6192))), "4:3");
        assert_eq!(in_camera_aspect((65, 24), None), "65:24");
    }

    #[test]
    fn unreadable_photos_say_why() {
        let mut failed = photo(IndexState::Failed);
        failed.index_message = Some("file truncated".into());
        failed.metadata = None;
        let sections = sections(&failed, None);
        assert_eq!(sections.len(), 1);
        assert_eq!(value(&sections, FILE, "Status"), Some("file truncated"));
    }
}
