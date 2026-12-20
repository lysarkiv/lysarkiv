//! Each photo's own Lightroom develop settings as its starting point here
//! (#319): "Import develop settings" in the dry run and the import.
//!
//! The settings are `Adobe_imageDevelopSettings.text` (the newest row per
//! image), converted by [`preset_import::convert_photo`]: the preset mapping
//! (#175) plus the crop and straighten, Lightroom's orientation, lens
//! corrections on or off, linear and radial masks with their local
//! adjustments and heal and clone spots, onto this app's own tools. AI
//! masks, AI Denoise and Lens Blur are never carried (no AI); brushes are
//! not carried yet. Noise reduction is carried onto Detail ▸ Noise
//! Reduction (#321), which renders from process 17. Every photo's report
//! says what was carried and what was not.
//!
//! Which photos: those Lightroom records as having develop adjustments
//! (`hasDevelopAdjustmentsEx > 0`). Where it records nothing
//! (older catalogs, `-1`), those whose settings carry a crop, a mask or a
//! spot; the others are at Lightroom's defaults, with nothing to bring.
//! Under [`DevelopPolicy::Unedited`] a photo already edited here keeps its
//! edits; [`DevelopPolicy::Overwrite`] replaces them. Either way the import
//! writes one develop history step per photo, undone with the import.
//!
//! Other columns read: `Adobe_imageDevelopSettings.image`, `fileWidth`
//! and `fileHeight` (the stored frame the crop and masks are normalised
//! to) and `Adobe_images.orientation` (Lightroom's orientation of the
//! image, as two letters).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use develop_settings::Adjustments;
use preset_import::{Conversion, FieldReport, Outcome, PhotoFrame};
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Value, json};

use crate::catalog::{ReadError, not_a_database, open_read_only};
use crate::previews::orientation_from_code;

/// What happens to a photo already edited here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DevelopPolicy {
    /// Bring Lightroom's settings only to photos not edited here yet.
    #[default]
    Unedited,
    /// Replace the edits made here with Lightroom's (one undo step).
    Overwrite,
}

impl DevelopPolicy {
    pub const ALL: [Self; 2] = [Self::Unedited, Self::Overwrite];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Unedited => "unedited",
            Self::Overwrite => "overwrite",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|policy| policy.id() == id)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Unedited => "Only photos not edited here",
            Self::Overwrite => "Also photos edited here (replaces their edits)",
        }
    }

    /// Whether a photo edited here (`developed`) takes Lightroom's.
    pub const fn takes(self, developed: bool) -> bool {
        match self {
            Self::Unedited => !developed,
            Self::Overwrite => true,
        }
    }
}

/// One image's develop settings as Lightroom stores them.
#[derive(Clone, Debug, PartialEq)]
pub struct LightroomDevelop {
    pub image_id: i64,
    pub text: String,
    /// `fileWidth` x `fileHeight`, when recorded.
    pub stored: Option<(f64, f64)>,
    /// Lightroom's orientation of the image as an EXIF code.
    pub orientation: u8,
    /// `hasDevelopAdjustmentsEx`: `Some(true)` when Lightroom records
    /// adjustments, `Some(false)` when it records none, `None` when unknown.
    pub adjusted: Option<bool>,
}

impl LightroomDevelop {
    /// The settings converted for this app, for a file whose own EXIF
    /// orientation is `exif` (`None`: assume Lightroom's).
    pub fn convert(&self, exif: Option<u8>) -> Result<Conversion, String> {
        let settings =
            preset_import::read_develop_text(&self.text).map_err(|error| error.to_string())?;
        let frame = PhotoFrame {
            stored: self.stored,
            lightroom: self.orientation,
            exif,
        };
        Ok(preset_import::convert_photo(
            &format!("Lightroom image {}", self.image_id),
            &settings,
            &frame,
        ))
    }
}

/// Reads images' develop settings from a catalog, read-only.
pub struct DevelopReader {
    connection: Connection,
    select: String,
}

impl DevelopReader {
    pub fn open(catalog: &Path) -> Result<Self, ReadError> {
        let connection = open_read_only(catalog).map_err(not_a_database)?;
        let has_table = connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'Adobe_imageDevelopSettings'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !has_table {
            return Err(ReadError::NotLightroom(
                "no Adobe_imageDevelopSettings table".to_owned(),
            ));
        }
        let develop = crate::catalog::columns(&connection, "Adobe_imageDevelopSettings")?;
        let images = crate::catalog::columns(&connection, "Adobe_images")?;
        let column = |table: &str, columns: &[String], name: &str| {
            if columns.iter().any(|column| column == name) {
                format!("{table}.{name}")
            } else {
                "NULL".to_owned()
            }
        };
        let select = format!(
            "SELECT d.image, d.text, {}, {}, {}, {}
             FROM Adobe_imageDevelopSettings d
             LEFT JOIN Adobe_images i ON i.id_local = d.image",
            column("d", &develop, "fileWidth"),
            column("d", &develop, "fileHeight"),
            column("i", &images, "orientation"),
            column("d", &develop, "hasDevelopAdjustmentsEx"),
        );
        Ok(Self { connection, select })
    }

    /// `image`'s settings (its `id_local`), when it has any.
    pub fn get(&self, image: i64) -> Result<Option<LightroomDevelop>, ReadError> {
        let mut statement = self.connection.prepare_cached(&format!(
            "{} WHERE d.image = ?1 ORDER BY d.id_local DESC LIMIT 1",
            self.select
        ))?;
        let develop = statement.query_row([image], develop_row).optional()?;
        Ok(develop.flatten())
    }

    /// Every image's settings (the newest row each), in no set order.
    pub fn each(&self, each: impl FnMut(LightroomDevelop)) -> Result<(), ReadError> {
        self.each_observed(
            each,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    fn each_observed(
        &self,
        mut each: impl FnMut(LightroomDevelop),
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), ReadError> {
        let total = self.connection.query_row(
            "SELECT COUNT(*) FROM (SELECT image FROM Adobe_imageDevelopSettings GROUP BY image)",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        progress.start("Reading develop settings", Some(total as u64))?;
        let mut statement = self.connection.prepare(&format!(
            "{} WHERE d.id_local IN (SELECT MAX(id_local) FROM Adobe_imageDevelopSettings GROUP BY image)",
            self.select
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            progress.check()?;
            if let Some(develop) = develop_row(row)? {
                each(develop);
            }
            progress.advance(None)?;
        }
        Ok(())
    }
}

fn develop_row(row: &Row<'_>) -> rusqlite::Result<Option<LightroomDevelop>> {
    let Some(image_id) = row.get::<_, Option<i64>>(0)? else {
        return Ok(None);
    };
    let text = match row.get_ref(1)? {
        rusqlite::types::ValueRef::Text(bytes) | rusqlite::types::ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => return Ok(None),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let number = |index: usize| -> rusqlite::Result<Option<f64>> {
        Ok(match row.get_ref(index)? {
            rusqlite::types::ValueRef::Integer(value) => Some(value as f64),
            rusqlite::types::ValueRef::Real(value) => Some(value),
            rusqlite::types::ValueRef::Text(text) => std::str::from_utf8(text)
                .ok()
                .and_then(|text| text.trim().parse().ok()),
            _ => None,
        }
        .filter(|value| value.is_finite()))
    };
    let stored = number(2)?
        .zip(number(3)?)
        .filter(|(width, height)| *width > 0.0 && *height > 0.0);
    let orientation: Option<String> = match row.get_ref(4)? {
        rusqlite::types::ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    };
    let adjusted = number(5)?.and_then(|value| {
        if value > 0.0 {
            Some(true)
        } else if value == 0.0 {
            Some(false)
        } else {
            None
        }
    });
    Ok(Some(LightroomDevelop {
        image_id,
        text,
        stored,
        orientation: orientation_from_code(orientation.as_deref()).exif_value() as u8,
        adjusted,
    }))
}

/// What one photo's Lightroom settings carry here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevelopSummary {
    /// Whether there is anything to bring: Lightroom records adjustments
    /// (or, where it records nothing, a crop, mask or spot is carried).
    pub edited: bool,
    pub crop: bool,
    pub straighten: bool,
    /// Turned or flipped.
    pub turned: bool,
    pub lens_off: bool,
    pub white_balance: bool,
    pub masks: u32,
    pub spots: u32,
    /// Other settings carried (mapped or approximated).
    pub other: u32,
    /// What is not carried: [`preset_import::not_carried`]'s lines, once
    /// each, in order.
    pub not_carried: Vec<String>,
}

const WHITE_BALANCE_FIELDS: [&str; 3] = ["WhiteBalance", "Temperature", "Tint"];

impl DevelopSummary {
    /// Summarises a conversion and the adjustments it makes.
    pub fn of(conversion: &Conversion, adjustments: &Adjustments, adjusted: Option<bool>) -> Self {
        let geometry = &adjustments.geometry;
        let mut summary = Self {
            crop: geometry.crop.is_some(),
            straighten: geometry.straighten_degrees != 0.0,
            turned: geometry.quarter_turns != 0 || geometry.flip_horizontal,
            lens_off: !geometry.profile_corrections,
            masks: adjustments.masks.len() as u32,
            spots: adjustments.spots.len() as u32,
            ..Self::default()
        };
        for row in &conversion.fields {
            let carried = matches!(
                row.outcome,
                Outcome::Mapped { .. } | Outcome::Approximated { .. }
            );
            if carried {
                if WHITE_BALANCE_FIELDS.contains(&row.field.as_str()) {
                    summary.white_balance = true;
                } else if !special_row(row) {
                    summary.other += 1;
                }
            }
            if let Some(line) = preset_import::not_carried(row)
                && !summary.not_carried.contains(&line)
            {
                summary.not_carried.push(line);
            }
        }
        summary.edited = match adjusted {
            Some(adjusted) => adjusted,
            None => {
                summary.crop
                    || summary.straighten
                    || summary.masks > 0
                    || summary.spots > 0
                    || !adjustments.disabled_sections.is_empty()
            }
        };
        summary
    }

    /// What is carried, as a list: "crop", "2 masks"…
    pub fn carried(&self) -> Vec<String> {
        let mut items = Vec::new();
        let flags = [
            (self.crop, "crop"),
            (self.straighten, "straighten"),
            (self.turned, "rotation"),
            (self.lens_off, "lens corrections off"),
            (self.white_balance, "white balance"),
        ];
        items.extend(
            flags
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, item)| item.to_owned()),
        );
        for (count, one, many) in [
            (self.masks, "mask", "masks"),
            (self.spots, "spot", "spots"),
            (self.other, "other setting", "other settings"),
        ] {
            match count {
                0 => {}
                1 => items.push(format!("1 {one}")),
                count => items.push(format!("{count} {many}")),
            }
        }
        items
    }
}

/// Rows the summary counts by what they make, not one by one.
fn special_row(row: &FieldReport) -> bool {
    let field = row.field.as_str();
    field.starts_with("Crop")
        || field.ends_with("Corrections")
        || field.contains("Corrections ")
        || field.starts_with("Retouch")
        || field == "LensProfileEnable"
}

/// The report stored with a photo whose develop settings were imported.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoReport {
    pub lightroom_image: i64,
    pub process_version: Option<String>,
    pub carried: Vec<String>,
    pub not_carried: Vec<String>,
    /// Every field carried, approximated or skipped: `(field, value,
    /// outcome kind, detail)`.
    pub rows: Vec<(String, String, String, String)>,
}

impl PhotoReport {
    pub const SCHEMA: u64 = 1;

    pub fn of(
        develop: &LightroomDevelop,
        conversion: &Conversion,
        summary: &DevelopSummary,
    ) -> Self {
        Self {
            lightroom_image: develop.image_id,
            process_version: conversion
                .fields
                .iter()
                .find(|row| row.field == "ProcessVersion")
                .map(|row| row.value.trim_matches(['"', '“', '”']).to_owned()),
            carried: summary.carried(),
            not_carried: summary.not_carried.clone(),
            rows: conversion
                .fields
                .iter()
                .filter(|row| {
                    matches!(
                        row.outcome,
                        Outcome::Mapped { .. } | Outcome::Approximated { .. } | Outcome::Skipped(_)
                    )
                })
                .map(|row| {
                    (
                        row.field.clone(),
                        row.value.clone(),
                        row.outcome.kind().to_owned(),
                        row.outcome.detail(),
                    )
                })
                .collect(),
        }
    }

    pub fn to_json(&self) -> String {
        json!({
            "schema": Self::SCHEMA,
            "lightroom_image": self.lightroom_image,
            "process_version": self.process_version,
            "carried": self.carried,
            "not_carried": self.not_carried,
            "rows": self.rows.iter().map(|(field, value, outcome, detail)| json!({
                "field": field,
                "value": value,
                "outcome": outcome,
                "detail": detail,
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// Reads [`Self::to_json`]'s text; `None` when it is not one.
    pub fn parse(json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(json).ok()?;
        let strings = |key: &str| -> Vec<String> {
            value[key]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let text = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
        Some(Self {
            lightroom_image: value["lightroom_image"].as_i64()?,
            process_version: value["process_version"].as_str().map(str::to_owned),
            carried: strings("carried"),
            not_carried: strings("not_carried"),
            rows: value["rows"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            (
                                text(row, "field"),
                                text(row, "value"),
                                text(row, "outcome"),
                                text(row, "detail"),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// One line on what was carried: "Crop, 2 masks and 14 other settings".
    pub fn carried_text(&self) -> String {
        sentence(&self.carried).unwrap_or_else(|| "Nothing".to_owned())
    }
}

/// `items` as "a, b and c", the first capitalised.
pub fn sentence(items: &[String]) -> Option<String> {
    let (last, rest) = items.split_last()?;
    let mut text = if rest.is_empty() {
        last.clone()
    } else {
        format!("{} and {last}", rest.join(", "))
    };
    if let Some(first) = text.get(..1) {
        let upper = first.to_uppercase();
        text.replace_range(..1, &upper);
    }
    Some(text)
}

/// The dry run's scan of every importable image's develop settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevelopScan {
    /// By index into [`crate::Catalog::images`].
    pub images: HashMap<usize, ScannedDevelop>,
    /// The not-carried lines the images refer to.
    pub lines: Vec<String>,
    /// The Lightroom fields the images have, and the outcome profiles the
    /// images share: each a sorted list of (index into `fields`, outcome).
    pub fields: Vec<String>,
    pub profiles: Vec<Vec<(u32, FieldOutcome)>>,
    /// Images whose settings could not be read.
    pub unreadable: u64,
}

/// What became of a Lightroom field, for the dry run's counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldOutcome {
    Mapped,
    Approximated,
    Skipped,
}

impl FieldOutcome {
    fn of(outcome: &Outcome) -> Option<Self> {
        match outcome {
            Outcome::Mapped { .. } => Some(Self::Mapped),
            Outcome::Approximated { .. } => Some(Self::Approximated),
            Outcome::Skipped(_) => Some(Self::Skipped),
            Outcome::Neutral | Outcome::Ignored(_) => None,
        }
    }
}

/// A report row's field without its index and name:
/// "MaskGroupBasedCorrections 2 “Sky”" counts as "MaskGroupBasedCorrections".
fn field_name(field: &str) -> &str {
    match field.split_once(' ') {
        Some((name, rest))
            if rest
                .split(' ')
                .next()
                .is_some_and(|index| index.bytes().all(|byte| byte.is_ascii_digit())) =>
        {
            name
        }
        _ => field,
    }
}

/// One image's [`DevelopSummary`], compactly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScannedDevelop {
    pub edited: bool,
    pub crop: bool,
    pub straighten: bool,
    pub masks: u32,
    pub spots: u32,
    /// Indices into [`DevelopScan::lines`].
    pub not_carried: Vec<u32>,
    /// Index into [`DevelopScan::profiles`].
    pub profile: u32,
}

impl DevelopScan {
    /// Reads and converts the settings of `images` (indices into
    /// `catalog.images`) from `catalog`.
    pub fn read(catalog: &crate::Catalog, images: &[usize]) -> Result<Self, ReadError> {
        Self::read_observed(
            catalog,
            images,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn read_observed(
        catalog: &crate::Catalog,
        images: &[usize],
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, ReadError> {
        progress.start("Opening Lightroom's develop settings", None)?;
        let reader = DevelopReader::open(&catalog.path)?;
        let wanted: HashMap<i64, usize> = images
            .iter()
            .filter_map(|&index| catalog.images.get(index).map(|image| (image.id, index)))
            .collect();
        let mut scan = Self::default();
        let mut line_index: HashMap<String, u32> = HashMap::new();
        let mut field_index: HashMap<String, u32> = HashMap::new();
        let mut profile_index: HashMap<Vec<(u32, FieldOutcome)>, u32> = HashMap::new();
        reader.each_observed(
            |develop| {
                let Some(&index) = wanted.get(&develop.image_id) else {
                    return;
                };
                let Ok(conversion) = develop.convert(None) else {
                    scan.unreadable += 1;
                    return;
                };
                let adjustments = conversion.photo_adjustments();
                let summary = DevelopSummary::of(&conversion, &adjustments, develop.adjusted);
                let not_carried = summary
                    .not_carried
                    .iter()
                    .map(|line| {
                        *line_index.entry(line.clone()).or_insert_with(|| {
                            scan.lines.push(line.clone());
                            (scan.lines.len() - 1) as u32
                        })
                    })
                    .collect();
                let mut profile: Vec<(u32, FieldOutcome)> = conversion
                    .fields
                    .iter()
                    .filter_map(|row| {
                        let outcome = FieldOutcome::of(&row.outcome)?;
                        let name = field_name(&row.field);
                        let field = match field_index.get(name) {
                            Some(&field) => field,
                            None => {
                                scan.fields.push(name.to_owned());
                                let field = (scan.fields.len() - 1) as u32;
                                field_index.insert(name.to_owned(), field);
                                field
                            }
                        };
                        Some((field, outcome))
                    })
                    .collect();
                profile.sort_unstable();
                profile.dedup();
                let profile = *profile_index.entry(profile).or_insert_with_key(|profile| {
                    scan.profiles.push(profile.clone());
                    (scan.profiles.len() - 1) as u32
                });
                scan.images.insert(
                    index,
                    ScannedDevelop {
                        edited: summary.edited,
                        crop: summary.crop || summary.straighten,
                        straighten: summary.straighten,
                        masks: summary.masks,
                        spots: summary.spots,
                        not_carried,
                        profile,
                    },
                );
            },
            progress,
        )?;
        Ok(scan)
    }
}

/// The dry run's section on develop settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevelopSection {
    pub policy: DevelopPolicy,
    /// Whether the scan is done; until then the counts are zero.
    pub scanned: bool,
    /// Matched photos with Lightroom develop settings to bring.
    pub with_settings: u64,
    /// ...that would take them.
    pub will_import: u64,
    /// ...edited here and kept ([`DevelopPolicy::Unedited`]).
    pub kept_edited: u64,
    /// ...edited here and replaced ([`DevelopPolicy::Overwrite`]).
    pub overwritten: u64,
    /// Matched photos at Lightroom's defaults: nothing to bring.
    pub at_defaults: u64,
    /// Of [`Self::will_import`]: with a crop or straighten, masks, spots.
    pub crops: u64,
    pub with_masks: u64,
    pub masks: u64,
    pub with_spots: u64,
    pub spots: u64,
    /// Not carried, and in how many of the photos that would import: most
    /// first.
    pub not_carried: Vec<(String, u64)>,
    /// Per Lightroom field, in how many of the photos that would import it
    /// is mapped, approximated or skipped: most photos first.
    pub fields: Vec<DevelopFieldCount>,
    pub unreadable: u64,
}

/// One Lightroom field's outcomes across the photos that would import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevelopFieldCount {
    pub field: String,
    pub mapped: u64,
    pub approximated: u64,
    pub skipped: u64,
}

impl DevelopFieldCount {
    pub fn photos(&self) -> u64 {
        self.mapped + self.approximated + self.skipped
    }
}

impl DevelopSection {
    /// The section for `matched` photos: `(index into the catalog's
    /// images, edited here)`.
    pub fn of(
        policy: DevelopPolicy,
        scan: Option<&DevelopScan>,
        matched: impl Iterator<Item = (usize, bool)>,
    ) -> Self {
        let mut section = Self {
            policy,
            ..Self::default()
        };
        let Some(scan) = scan else {
            return section;
        };
        section.scanned = true;
        section.unreadable = scan.unreadable;
        let mut lines: BTreeMap<u32, u64> = BTreeMap::new();
        let mut profiles: BTreeMap<u32, u64> = BTreeMap::new();
        for (image, developed) in matched {
            let Some(found) = scan.images.get(&image) else {
                continue;
            };
            if !found.edited {
                section.at_defaults += 1;
                continue;
            }
            section.with_settings += 1;
            if !policy.takes(developed) {
                section.kept_edited += 1;
                continue;
            }
            section.overwritten += u64::from(developed);
            section.will_import += 1;
            section.crops += u64::from(found.crop);
            section.with_masks += u64::from(found.masks > 0);
            section.masks += u64::from(found.masks);
            section.with_spots += u64::from(found.spots > 0);
            section.spots += u64::from(found.spots);
            for line in &found.not_carried {
                *lines.entry(*line).or_insert(0) += 1;
            }
            *profiles.entry(found.profile).or_insert(0) += 1;
        }
        let mut fields: BTreeMap<u32, DevelopFieldCount> = BTreeMap::new();
        for (profile, photos) in profiles {
            for &(field, outcome) in scan.profiles.get(profile as usize).into_iter().flatten() {
                let count = fields.entry(field).or_default();
                match outcome {
                    FieldOutcome::Mapped => count.mapped += photos,
                    FieldOutcome::Approximated => count.approximated += photos,
                    FieldOutcome::Skipped => count.skipped += photos,
                }
            }
        }
        section.fields = fields
            .into_iter()
            .map(|(field, mut count)| {
                count.field = scan.fields.get(field as usize).cloned().unwrap_or_default();
                count
            })
            .collect();
        section.fields.sort_by(|a, b| {
            b.photos()
                .cmp(&a.photos())
                .then_with(|| a.field.cmp(&b.field))
        });
        section.not_carried = lines
            .into_iter()
            .filter_map(|(line, photos)| scan.lines.get(line as usize).map(|l| (l.clone(), photos)))
            .collect();
        section
            .not_carried
            .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        section
    }

    pub fn summary_json(&self) -> Value {
        json!({
            "policy": self.policy.id(),
            "with_settings": self.with_settings,
            "imported": self.will_import,
            "kept_edited": self.kept_edited,
            "overwritten": self.overwritten,
            "at_defaults": self.at_defaults,
            "crops": self.crops,
            "photos_with_masks": self.with_masks,
            "masks": self.masks,
            "photos_with_spots": self.with_spots,
            "spots": self.spots,
            "not_carried": self.not_carried.iter().map(|(line, photos)| json!({"what": line, "photos": photos})).collect::<Vec<_>>(),
            "fields": self.fields.iter().map(|count| json!({
                "field": count.field,
                "mapped": count.mapped,
                "approximated": count.approximated,
                "skipped": count.skipped,
            })).collect::<Vec<_>>(),
            "unreadable": self.unreadable,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies_round_trip_and_decide() {
        for policy in DevelopPolicy::ALL {
            assert_eq!(DevelopPolicy::from_id(policy.id()), Some(policy));
        }
        assert!(DevelopPolicy::Unedited.takes(false));
        assert!(!DevelopPolicy::Unedited.takes(true));
        assert!(DevelopPolicy::Overwrite.takes(true));
    }

    #[test]
    fn sentences_join_and_capitalise() {
        let items = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(sentence(&[]), None);
        assert_eq!(sentence(&items(&["crop"])).as_deref(), Some("Crop"));
        assert_eq!(
            sentence(&items(&["crop", "2 masks", "3 spots"])).as_deref(),
            Some("Crop, 2 masks and 3 spots")
        );
    }

    #[test]
    fn a_photo_report_round_trips() {
        let develop = LightroomDevelop {
            image_id: 7,
            text: "s = { ProcessVersion = \"11.0\", Exposure2012 = 0.5, HasCrop = true, \
                   CropLeft = 0.1, CropTop = 0.1, CropRight = 0.9, CropBottom = 0.9, \
                   LuminanceSmoothing = 20 }"
                .to_owned(),
            stored: Some((6000.0, 4000.0)),
            orientation: 1,
            adjusted: None,
        };
        let conversion = develop.convert(None).expect("converts");
        let adjustments = conversion.photo_adjustments();
        let summary = DevelopSummary::of(&conversion, &adjustments, develop.adjusted);
        assert!(
            summary.edited,
            "a crop counts as an edit when Lightroom records none"
        );
        assert_eq!(summary.carried(), ["crop", "2 other settings"]);
        assert!(summary.not_carried.is_empty(), "{:?}", summary.not_carried);
        let report = PhotoReport::of(&develop, &conversion, &summary);
        assert_eq!(report.process_version.as_deref(), Some("11.0"));
        assert_eq!(PhotoReport::parse(&report.to_json()), Some(report.clone()));
        assert_eq!(report.carried_text(), "Crop and 2 other settings");
    }

    #[test]
    fn lightroom_s_record_decides_what_is_edited() {
        let develop = |adjusted| LightroomDevelop {
            image_id: 1,
            text: "s = { Exposure2012 = 0, Sharpness = 25 }".to_owned(),
            stored: None,
            orientation: 1,
            adjusted,
        };
        for (adjusted, edited) in [(None, false), (Some(false), false), (Some(true), true)] {
            let develop = develop(adjusted);
            let conversion = develop.convert(None).expect("converts");
            let adjustments = conversion.photo_adjustments();
            assert_eq!(
                DevelopSummary::of(&conversion, &adjustments, develop.adjusted).edited,
                edited,
                "{adjusted:?}"
            );
        }
    }
}
