//! Slint-free edit controller: one photo's [`EditDocument`] plus its catalog
//! persistence. The UI forwards control input here and renders whatever
//! [`EditController::edit_parameters`] reports.

use std::path::{Path, PathBuf};

use catalog_sqlite::{EditCatalog, PhotoId};
use develop_settings::{
    BlackWhiteAdjustments, BlackWhiteFilter, CONTROLS, ControlId, ControlKind, ControlSpec,
    EditDocument, LutAdjustments, LutInput, PerspectiveGuides, ProcessVersion, Section,
    SettingsError, SettingsTransfer, WhiteBalanceAdjustments, WhiteBalanceMode, control,
};
use image_domain::{EditParameters, Geometry, TemperatureTint};

/// A display-ready view of one registry control.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlView {
    pub id: &'static str,
    pub label: &'static str,
    /// The panel heading the control sits under: its section, or a group
    /// within one (Detail's Sharpening).
    pub section: &'static str,
    /// That heading's place in [`panel_headings`], which the panel uses to
    /// look up whether it is collapsed (#106).
    pub heading: usize,
    pub minimum: f32,
    pub maximum: f32,
    pub step: f32,
    pub default: f32,
    pub value: f32,
    pub display: String,
    pub is_default: bool,
    /// Whether the control does anything under the photo's process
    /// (sharpening needs process 6 or later).
    pub enabled: bool,
    /// While disabled, the process the control needs (#140): its heading
    /// offers Update to Current Process. `None` while enabled.
    pub needs_process: Option<u32>,
    /// What Alt/Option-dragging the slider previews: `mask` (Masking's
    /// edge mask), `detail` (the other Detail controls: the detail
    /// Sharpening, Texture and Clarity add, #128), `falloff` (Lens ▸
    /// Vignetting's falloff) or `vignette` (Effects ▸ Vignette's mask; #189)
    /// or "" (none).
    pub preview: &'static str,
    /// Whether any drag of the slider previews, without Alt/Option: the
    /// vignetting shape controls (#189), whose effect is hard to judge on
    /// the photo.
    pub preview_on_drag: bool,
    /// For a sub-control (Texture ▸ Threshold, Clarity ▸ Size; #172): the
    /// place in [`panel_headings`] of the disclosure it shows under, a
    /// compact row beneath the control it refines.
    pub disclosure: Option<usize>,
    /// The panel's label: a sub-control's own name ("Threshold"), shown
    /// beneath the control it refines; [`Self::label`] otherwise.
    pub short_label: &'static str,
    /// For a control under a heading that carries a disclosure (Presence's
    /// Detail, Lens's Vignetting, Effects's Detail): that disclosure's place
    /// in [`panel_headings`].
    pub hosts_disclosure: Option<usize>,
    /// With [`Self::hosts_disclosure`]: the disclosure's id for
    /// `develop.section`, its text on the heading and what it shows.
    pub disclosure_id: &'static str,
    pub disclosure_text: &'static str,
    pub disclosure_description: &'static str,
    /// With [`Self::hosts_disclosure`]: whether a control under it is
    /// changed, so the closed disclosure says so.
    pub disclosure_edited: bool,
    /// A sub-control the panel hides whatever its disclosure: the heading
    /// it sits under does nothing under the photo's process (Presence
    /// before process 6), so the heading carries no disclosure to close.
    pub hidden: bool,
    /// Whether this disabled sub-control's row offers Update to Current
    /// Process (#140): the first such row while no heading does.
    pub offers_update: bool,
}

/// The disclosure on the Presence heading that shows Texture ▸ Threshold
/// and Clarity ▸ Size (#172). It is a heading of its own in
/// [`panel_headings`], collapsed by default, so `develop.section` opens it
/// and the layout remembers it; it has no heading row.
pub const PRESENCE_DETAIL: &str = "presence_detail";
/// The disclosure on the Lens heading that shows Lens ▸ Vignetting (#189).
pub const LENS_VIGNETTING: &str = "lens_vignetting";
/// The disclosure on the Effects heading that shows the vignette's shape.
pub const EFFECTS_DETAIL: &str = "effects_detail";

/// A heading's disclosure: compact rows a heading shows or hides, which
/// cost the panel no row while closed.
#[derive(Debug)]
pub struct Disclosure {
    pub id: &'static str,
    /// The heading that carries it.
    pub host: &'static str,
    pub label: &'static str,
    /// Its text on the heading.
    pub text: &'static str,
    /// What it shows, for its accessible description.
    pub shows: &'static str,
    members: fn(&ControlSpec) -> bool,
}

pub const DISCLOSURES: [Disclosure; 3] = [
    Disclosure {
        id: PRESENCE_DETAIL,
        host: "presence",
        label: "Presence Detail",
        text: "Detail",
        shows: "Texture Threshold and Clarity Size",
        members: |spec| {
            spec.id == ControlId::TEXTURE_THRESHOLD || spec.id == ControlId::CLARITY_SIZE
        },
    },
    Disclosure {
        id: LENS_VIGNETTING,
        host: "lens",
        label: "Lens Vignetting",
        text: "Vignetting",
        shows: "the manual vignetting correction",
        members: ControlSpec::is_lens_vignetting,
    },
    Disclosure {
        id: EFFECTS_DETAIL,
        host: "effects",
        label: "Effects Detail",
        text: "Detail",
        shows: "the vignette's Midpoint, Roundness, Feather and Highlights",
        members: |spec| spec.section == Section::Effects && spec.id != ControlId::VIGNETTE,
    },
];

/// The disclosure `spec` shows under, for a sub-control.
fn disclosure_of(spec: &ControlSpec) -> Option<&'static Disclosure> {
    DISCLOSURES
        .iter()
        .find(|disclosure| (disclosure.members)(spec))
}

/// Why the Lens panel's profile corrections (#92) are unavailable for a
/// photo, `None` when they are available: `has_profile` is whether its file
/// has a usable distortion profile (`None` while it opens), `process` its
/// process version. Shown as the checkbox's hint and returned by
/// `develop.lens.profile`.
pub fn lens_profile_unavailable(
    has_profile: Option<bool>,
    process: ProcessVersion,
) -> Option<&'static str> {
    match has_profile {
        None => Some("The photo is still opening"),
        Some(false) => Some(
            "This photo's file has no lens profile: only Fujifilm RAFs embed one \
             (the manual Distortion slider still applies)",
        ),
        Some(true) if !process.corrects_lens_distortion() => Some(
            "Lens profile corrections need process 7: use Settings ▸ Update to \
             Current Process",
        ),
        Some(true) => None,
    }
}

/// The Light heading's read-only note on the camera's dynamic range
/// setting (#174), for a photo whose file records DR 200 % or 400 %.
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicRangeNote {
    /// The note itself, as "DR 200 %: +1 EV" or "DR Auto 400 %: needs
    /// process 8".
    pub text: String,
    /// What it means: its hover hint and accessible description.
    pub description: String,
    /// Whether the photo's process applies the baseline.
    pub applied: bool,
    /// The baseline the setting implies, in EV.
    pub baseline_ev: f32,
}

/// The note for a file recording `dynamic_range` on a photo of `process`,
/// `None` when the setting implies no baseline (DR 100 %, an unknown value
/// or none recorded).
pub fn dynamic_range_note(
    dynamic_range: Option<raw_loader::AsShotDynamicRange>,
    process: ProcessVersion,
) -> Option<DynamicRangeNote> {
    let dynamic_range = dynamic_range?;
    let baseline = raw_loader::DynamicRangeCompensation::AsShot.baseline(Some(&dynamic_range))?;
    let percent = dynamic_range.percent()?;
    let auto = dynamic_range.mode == raw_loader::DynamicRangeMode::Auto;
    let setting = if auto {
        format!("DR Auto {percent} %")
    } else {
        format!("DR {percent} %")
    };
    let stops = baseline.stops();
    let exposed = format!(
        "The camera exposed this RAW {stops} stop{} darker to keep its highlights \
         (dynamic range {percent} %{}).",
        if stops == 1 { "" } else { "s" },
        if auto { ", chosen by DR Auto" } else { "" },
    );
    // The first process that applies it, as Sharpening's heading names
    // process 6 (#140); Update to Current Process may go further.
    let first = ProcessVersion::ALL
        .into_iter()
        .find(|process| process.compensates_dynamic_range())
        .unwrap_or(ProcessVersion::LATEST)
        .number();
    let applied = process.compensates_dynamic_range();
    let (text, description) = if applied {
        (
            format!("{setting}: +{stops} EV"),
            format!(
                "{exposed} The development adds +{stops} EV back with a highlight roll-off, \
                 as the camera's JPEG does; Exposure adjusts from there."
            ),
        )
    } else {
        (
            format!("{setting}: needs process {first}"),
            format!(
                "{exposed} Process {first} adds +{stops} EV back: use Settings ▸ Update to \
                 Current Process."
            ),
        )
    };
    Some(DynamicRangeNote {
        text,
        description,
        applied,
        baseline_ev: baseline.ev(),
    })
}

/// One collapsible heading of the Develop panel (#106): a section, or a
/// named group within one (Detail's Sharpening and Presence, Crop & Rotate's Transform
/// and Lens), in panel order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelHeading {
    /// `histogram`, `white_balance`, `light`, `color`, `black_white`,
    /// `sharpening`, `presence`, `transform`, `lens`: the section's id, or
    /// the group's name in lower case.
    pub id: String,
    pub label: &'static str,
}

fn heading_of(spec: &ControlSpec) -> PanelHeading {
    let id = if spec.group == spec.section.label() {
        spec.section.id().to_owned()
    } else {
        spec.group.to_lowercase().replace([' ', '&'], "_")
    };
    PanelHeading {
        id,
        label: spec.group,
    }
}

/// The Develop panel's headings, in order: the histogram (#144), which has
/// no controls, then the controls' sections and groups.
pub fn panel_headings() -> Vec<PanelHeading> {
    let mut headings = vec![PanelHeading {
        id: "histogram".to_owned(),
        label: "Histogram",
    }];
    for spec in CONTROLS {
        let heading = heading_of(spec);
        if !headings.contains(&heading) {
            headings.push(heading);
        }
    }
    headings.extend(DISCLOSURES.iter().map(|disclosure| PanelHeading {
        id: disclosure.id.to_owned(),
        label: disclosure.label,
    }));
    headings
}

/// The filter a black & white mix matches, or "Custom".
pub fn black_white_filter_label(black_white: &BlackWhiteAdjustments) -> &'static str {
    black_white
        .filter()
        .map_or("Custom", BlackWhiteFilter::label)
}

/// What Alt/Option-dragging `spec`'s slider previews (#127, #189).
pub fn preview_mode(spec: &ControlSpec) -> &'static str {
    match spec.section {
        Section::Detail if spec.id == ControlId::SHARPEN_MASKING => "mask",
        Section::Detail => "detail",
        Section::Lens if spec.is_lens_vignetting() => "falloff",
        Section::Effects if spec.id != ControlId::VIGNETTE_HIGHLIGHTS => "vignette",
        _ => "",
    }
}

/// Whether every drag of `spec`'s slider previews (#189): the vignetting
/// shape controls, but not the amounts.
pub fn previews_on_drag(spec: &ControlSpec) -> bool {
    !preview_mode(spec).is_empty()
        && matches!(spec.section, Section::Lens | Section::Effects)
        && spec.id != ControlId::LENS_VIGNETTING
        && spec.id != ControlId::VIGNETTE
}

/// What an action did to the edit state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing changed; no render or save is needed.
    None,
    /// The live preview changed; render it, nothing is recorded.
    Preview,
    /// A history step was committed, undone, or redone and persisted.
    Committed,
}

impl Change {
    pub const fn needs_render(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// The open photo's own white balances, known once its RAW is open: what
/// the sliders show (and start a drag from) while the mode is As Shot or
/// Auto.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhotoWhiteBalance {
    pub as_shot: TemperatureTint,
    pub auto: Option<TemperatureTint>,
}

pub struct EditController {
    store: Option<(EditCatalog, PhotoId)>,
    document: EditDocument,
    warning: Option<String>,
    photo_white_balance: Option<PhotoWhiteBalance>,
}

impl EditController {
    /// Opens `source`'s persisted edits. A catalog that cannot be opened or
    /// read never blocks viewing: the photo opens neutral, edits stay
    /// in-memory for this session, and [`Self::warning`] says why.
    pub fn open(catalog_path: &Path, source: &Path) -> Self {
        match Self::try_open(catalog_path, source) {
            Ok((catalog, photo, document)) => Self {
                store: Some((catalog, photo)),
                document,
                warning: None,
                photo_white_balance: None,
            },
            Err(error) => Self {
                store: None,
                document: EditDocument::default(),
                warning: Some(format!("edits will not be saved: {error}")),
                photo_white_balance: None,
            },
        }
    }

    /// An editor whose edits live only for this session.
    pub fn unsaved(reason: impl Into<String>) -> Self {
        Self {
            store: None,
            document: EditDocument::default(),
            warning: Some(reason.into()),
            photo_white_balance: None,
        }
    }

    fn try_open(
        catalog_path: &Path,
        source: &Path,
    ) -> Result<(EditCatalog, PhotoId, EditDocument), catalog_sqlite::CatalogError> {
        if let Some(parent) = catalog_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut catalog = EditCatalog::open(catalog_path)?;
        let photo = catalog.photo_for_source(source)?;
        let document = catalog.load(&photo)?;
        Ok((catalog, photo, document))
    }

    pub fn document(&self) -> &EditDocument {
        &self.document
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_persistent(&self) -> bool {
        self.store.is_some()
    }

    /// The catalog id of the photo being edited, when edits are saved.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn photo_id(&self) -> Option<&PhotoId> {
        self.store.as_ref().map(|(_, photo)| photo)
    }

    /// The most recent persistence problem, if any.
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn edit_parameters(&self) -> Result<EditParameters, SettingsError> {
        self.document.live().to_edit_parameters()
    }

    pub fn controls(&self) -> Vec<ControlView> {
        let adjustments = &self.document.live().adjustments;
        let process = self.document.live().process_version;
        let shown = self.shown_white_balance();
        let as_shot = self.photo_white_balance.map(|photo| photo.as_shot);
        let headings = panel_headings();
        let place = |id: &str| headings.iter().position(|heading| heading.id == id);
        // Before process 6 Presence itself is disabled: its heading offers
        // the update and carries no Detail disclosure, so nothing beneath it
        // shows (the layout's open state is shared by every photo). So for
        // every heading that hosts a disclosure.
        let host_applies = |disclosure: &Disclosure| {
            CONTROLS
                .iter()
                .filter(|spec| {
                    disclosure_of(spec).is_none() && heading_of(spec).id == disclosure.host
                })
                .all(|spec| spec.applies_to(process))
        };
        let edited = |disclosure: &Disclosure| {
            CONTROLS
                .iter()
                .filter(|spec| (disclosure.members)(spec))
                .any(|spec| !spec.is_default(adjustments))
        };
        // A heading that needs a newer process offers the update; without
        // one, the first disabled sub-control does.
        let heading_offers = CONTROLS
            .iter()
            .any(|spec| disclosure_of(spec).is_none() && !spec.applies_to(process));
        let offering = (!heading_offers)
            .then(|| {
                CONTROLS
                    .iter()
                    .find(|spec| disclosure_of(spec).is_some() && !spec.applies_to(process))
                    .map(|spec| spec.id)
            })
            .flatten();
        let mut views: Vec<ControlView> = CONTROLS
            .iter()
            .map(|spec| {
                let (value, default) = match spec.kind {
                    ControlKind::Value | ControlKind::BlackWhite => {
                        (spec.get(adjustments), spec.default)
                    }
                    ControlKind::WhiteBalance => (
                        shown.map_or(spec.get(adjustments), |values| {
                            white_balance_component(spec, values)
                        }),
                        as_shot
                            .map_or(spec.default, |values| white_balance_component(spec, values)),
                    ),
                };
                ControlView {
                    id: spec.id.as_str(),
                    label: spec.label,
                    section: spec.group,
                    heading: headings
                        .iter()
                        .position(|heading| *heading == heading_of(spec))
                        .unwrap_or_default(),
                    minimum: spec.minimum,
                    maximum: spec.maximum,
                    step: spec.step,
                    default,
                    value,
                    display: spec.format(value),
                    is_default: spec.is_default(adjustments),
                    enabled: spec.applies_to(process),
                    needs_process: (!spec.applies_to(process))
                        .then(|| spec.minimum_process().number()),
                    preview: preview_mode(spec),
                    preview_on_drag: previews_on_drag(spec),
                    disclosure: disclosure_of(spec).and_then(|disclosure| place(disclosure.id)),
                    hidden: disclosure_of(spec).is_some_and(|disclosure| !host_applies(disclosure)),
                    // A sub-control is named for itself beneath its heading
                    // ("Threshold" for Texture Threshold, "Centre X" for
                    // Vignetting Centre X).
                    short_label: match disclosure_of(spec) {
                        Some(_) => spec
                            .label
                            .split_once(' ')
                            .map_or(spec.label, |(_, own)| own),
                        None => spec.label,
                    },
                    hosts_disclosure: None,
                    disclosure_id: "",
                    disclosure_text: "",
                    disclosure_description: "",
                    disclosure_edited: false,
                    offers_update: offering == Some(spec.id),
                }
            })
            .collect();
        for disclosure in &DISCLOSURES {
            let hosted = place(disclosure.id).filter(|_| host_applies(disclosure));
            let changed = edited(disclosure);
            for view in &mut views {
                if headings
                    .get(view.heading)
                    .is_some_and(|heading| heading.id == disclosure.host)
                {
                    view.hosts_disclosure = hosted;
                    view.disclosure_id = disclosure.id;
                    view.disclosure_text = disclosure.text;
                    view.disclosure_description = disclosure.shows;
                    view.disclosure_edited = changed;
                }
            }
        }
        views
    }

    /// A short description of the live settings for status text.
    pub fn summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        let white_balance = adjustments.white_balance;
        let mut parts = vec![match white_balance.mode {
            mode if mode.is_per_photo() => format!("WB {}", mode.label()),
            mode => format!(
                "WB {} {:.0} K {:+.0}",
                mode.label(),
                white_balance.temperature_k,
                white_balance.tint
            ),
        }];
        parts.extend(
            CONTROLS
                .iter()
                .filter(|spec| spec.kind == ControlKind::Value)
                // Perspective, distortion and sharpening only once they
                // are changed; the LUT's strength with the LUT, below.
                .filter(|spec| spec.section != Section::Lut)
                .filter(|spec| {
                    !matches!(
                        spec.section,
                        Section::Geometry | Section::Lens | Section::Detail | Section::Effects
                    ) || !spec.is_default(adjustments)
                })
                .map(|spec| format!("{} {}", spec.label, spec.format(spec.get(adjustments)))),
        );
        if !adjustments.spots.is_empty() {
            parts.push(format!("Spots {}", adjustments.spots.len()));
        }
        if !adjustments.geometry.profile_corrections {
            parts.push("Lens profile off".to_owned());
        }
        // Black & white once on, with its filter and any changed mix.
        let black_white = &adjustments.black_white;
        if black_white.enabled {
            parts.push(format!("B&W {}", black_white_filter_label(black_white)));
        }
        if black_white.enabled && black_white.filter().is_none() {
            parts.extend(
                CONTROLS
                    .iter()
                    .filter(|spec| spec.kind == ControlKind::BlackWhite)
                    .filter(|spec| !spec.is_default(adjustments))
                    .map(|spec| {
                        format!("B&W {} {}", spec.label, spec.format(spec.get(adjustments)))
                    }),
            );
        }
        // The LUT (#81), with its input and strength when not the defaults.
        let lut = &adjustments.lut;
        if lut.id.is_some() {
            let mut part = format!("LUT {}", lut.name);
            if lut.input != LutInput::Display {
                part.push_str(&format!(" ({})", lut.input.label()));
            }
            if lut.strength != LutAdjustments::FULL_STRENGTH {
                part.push_str(&format!(" {:.0} %", lut.strength));
            }
            if lut.is_missing() {
                part.push_str(" (missing)");
            }
            parts.push(part);
        }
        parts.join(" | ")
    }

    /// The live photo's LUT (#81).
    pub fn lut(&self) -> &LutAdjustments {
        &self.document.live().adjustments.lut
    }

    /// Replaces the LUT as one step labelled `label`: a LUT chosen (or
    /// none), its input or its strength.
    pub fn set_lut(&mut self, lut: LutAdjustments, label: &str) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_lut(lut, label)
        })
    }

    /// Records the open photo's own white balances (or forgets them while
    /// no photo is open).
    /// The open photo's decoded white balances, if known.
    pub fn photo_white_balance(&self) -> Option<PhotoWhiteBalance> {
        self.photo_white_balance
    }

    pub fn set_photo_white_balance(&mut self, photo: Option<PhotoWhiteBalance>) {
        self.photo_white_balance = photo;
    }

    pub fn white_balance_mode(&self) -> WhiteBalanceMode {
        self.document.live().adjustments.white_balance.mode
    }

    /// The temperature and tint the photo develops with now: the stored
    /// values, or the photo's own while the mode is As Shot or Auto (when
    /// known).
    fn shown_white_balance(&self) -> Option<TemperatureTint> {
        let white_balance = self.document.live().adjustments.white_balance;
        match white_balance.mode {
            WhiteBalanceMode::AsShot => self.photo_white_balance.map(|photo| photo.as_shot),
            WhiteBalanceMode::Auto => self.photo_white_balance.and_then(|photo| photo.auto),
            _ => Some(TemperatureTint::new(
                white_balance.temperature_k,
                white_balance.tint,
            )),
        }
    }

    /// Chooses a white balance mode from the menu as one step. Custom keeps
    /// the values shown now.
    pub fn set_white_balance_mode(&mut self, mode: WhiteBalanceMode) -> Change {
        let current = self.document.live().adjustments.white_balance;
        let white_balance = match (mode, self.shown_white_balance()) {
            (WhiteBalanceMode::Custom, Some(shown)) if current.mode.is_per_photo() => {
                WhiteBalanceAdjustments::custom(shown)
            }
            _ => current.with_mode(mode),
        };
        let label = format!("White Balance: {}", mode.label());
        self.record(|document| {
            document.cancel_preview();
            document.set_white_balance(white_balance, label)
        })
    }

    /// Sets a custom white balance (the eyedropper) as one step.
    pub fn set_white_balance(&mut self, values: TemperatureTint, label: &str) -> Change {
        let white_balance = WhiteBalanceAdjustments::custom(values);
        self.record(|document| {
            document.cancel_preview();
            document.set_white_balance(white_balance, label)
        })
    }

    /// Whether the live photo's lens profile corrections are on (#92).
    pub fn profile_corrections(&self) -> bool {
        self.document
            .live()
            .adjustments
            .geometry
            .profile_corrections
    }

    /// Turns the lens profile's corrections on or off as one step.
    pub fn set_profile_corrections(&mut self, enabled: bool) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_profile_corrections(enabled)
        })
    }

    /// Whether the live photo is black and white (#130).
    pub fn black_white_enabled(&self) -> bool {
        self.document.live().adjustments.black_white.enabled
    }

    /// The filter preset the live mix matches, `None` for a custom mix.
    pub fn black_white_filter(&self) -> Option<BlackWhiteFilter> {
        self.document.live().adjustments.black_white.filter()
    }

    /// Turns black & white on or off as one step, keeping the mix.
    pub fn set_black_white_enabled(&mut self, enabled: bool) -> Change {
        let black_white = BlackWhiteAdjustments {
            enabled,
            ..self.document.committed().adjustments.black_white.clone()
        };
        self.record(|document| {
            document.cancel_preview();
            document.set_black_white(black_white, "Black & White")
        })
    }

    /// Chooses a filter preset as one step: it sets the mix and turns
    /// black & white on.
    pub fn set_black_white_filter(&mut self, filter: BlackWhiteFilter) -> Change {
        let black_white = BlackWhiteAdjustments::with_filter(filter);
        let label = format!("Black & White: {}", filter.label());
        self.record(|document| {
            document.cancel_preview();
            document.set_black_white(black_white, label)
        })
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.document.history().undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.document.history().redo_label()
    }

    /// Live, unrecorded input from a control that is still being dragged.
    pub fn preview(&mut self, id: &str, value: f32) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        let before = self.document.live().clone();
        if spec.kind == ControlKind::WhiteBalance {
            // A drag from As Shot, Auto or a preset continues from the
            // values shown, so the other slider keeps its value.
            let current = before.adjustments.white_balance;
            if current.mode != WhiteBalanceMode::Custom
                && let Some(shown) = self.shown_white_balance()
            {
                self.document
                    .preview_white_balance(WhiteBalanceAdjustments::custom(shown));
            }
        }
        self.document.preview(spec, value)?;
        Ok(if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// The interaction on `id` ended (pointer or key released): commit it as
    /// exactly one history step.
    pub fn release(&mut self, id: &str) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        Ok(self.record(|document| document.commit_control(spec)))
    }

    /// Resets `id` to its registry default as one step.
    pub fn reset(&mut self, id: &str) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        Ok(self.record(|document| {
            // A reset during a drag abandons that drag rather than recording it.
            document.cancel_preview();
            document.reset_control(spec)
        }))
    }

    /// The live framing (crop, straighten, quarter turns and flip).
    pub fn geometry(&self) -> Geometry {
        self.document.live().adjustments.geometry
    }

    /// Live, unrecorded framing from the crop tool.
    pub fn preview_geometry(&mut self, geometry: Geometry) -> Result<Change, SettingsError> {
        let before = self.geometry();
        let stored = self.document.preview_geometry(geometry)?;
        Ok(if stored == before {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// The photo's healed and cloned spots (#131), live.
    pub fn spots(&self) -> &[image_domain::Spot] {
        &self.document.live().adjustments.spots
    }

    /// Live, unrecorded spots from the spot tool.
    pub fn preview_spots(&mut self, spots: &[image_domain::Spot]) -> Result<Change, SettingsError> {
        let before = self.spots().to_vec();
        self.document.preview_spots(spots)?;
        Ok(if self.spots() == before.as_slice() {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// Removes every spot as one step (the spot tool's Reset).
    pub fn reset_spots(&mut self) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.reset_section(Section::Spots)
        })
    }

    /// The step undo would revert, to undo back to it.
    pub fn undo_seq(&self) -> Option<u64> {
        self.document.history().undo_seq()
    }

    /// The photo's guided-perspective guides (#136), live.
    pub fn guides(&self) -> &PerspectiveGuides {
        &self.document.live().guides
    }

    /// The crop tool's guides, unrecorded until the next commit. They do
    /// not render, so nothing needs to.
    pub fn preview_guides(&mut self, guides: PerspectiveGuides) {
        self.document.preview_guides(guides);
    }

    /// Commits the live preview (the crop tool's result) as one step.
    pub fn commit(&mut self, label: &str) -> Change {
        self.record(|document| document.commit(label))
    }

    /// Drops the live preview, back to the committed settings.
    pub fn cancel_preview(&mut self) -> Change {
        if !self.document.has_uncommitted_preview() {
            return Change::None;
        }
        self.document.cancel_preview();
        Change::Preview
    }

    /// Turns the photo a quarter turn as one step.
    pub fn rotate(&mut self, clockwise: bool) -> Change {
        self.record(|document| document.rotate(clockwise))
    }

    /// Mirrors the photo left to right as one step.
    pub fn flip_horizontal(&mut self) -> Change {
        self.record(EditDocument::flip_horizontal)
    }

    pub fn undo(&mut self) -> Change {
        self.record(EditDocument::undo)
    }

    /// Pastes copied settings onto this photo as one step (#58).
    pub fn paste(&mut self, transfer: &SettingsTransfer, label: &str) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.paste(transfer, label)
        })
    }

    /// Resets every develop setting to a never-edited photo's as one step
    /// (#118), keeping the history.
    pub fn reset_all(&mut self) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.reset_all()
        })
    }

    /// Reset Geometry (#169): the framing back to as shot, keeping the
    /// quarter turns, flip and every other section, as one step.
    pub fn reset_geometry(&mut self) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.reset_geometry()
        })
    }

    /// Update to Current Process (#140): the photo moves to the latest
    /// process as one step, keeping every adjustment.
    pub fn update_process(&mut self) -> Change {
        self.record(EditDocument::update_to_latest_process)
    }

    /// The process the photo's committed settings develop under.
    pub fn process_version(&self) -> ProcessVersion {
        self.document.committed().process_version
    }

    /// The as-shot "before" look: neutral settings under this photo's
    /// process, with its framing.
    pub fn before_parameters(&self) -> Result<EditParameters, SettingsError> {
        self.document.before().to_edit_parameters()
    }

    pub fn redo(&mut self) -> Change {
        self.record(EditDocument::redo)
    }

    fn record(&mut self, action: impl FnOnce(&mut EditDocument) -> bool) -> Change {
        let had_preview = self.document.has_uncommitted_preview();
        if !action(&mut self.document) {
            return if had_preview && !self.document.has_uncommitted_preview() {
                Change::Preview
            } else {
                Change::None
            };
        }
        if let Some((catalog, photo)) = self.store.as_mut() {
            match catalog.save(photo, &self.document) {
                Ok(()) => self.warning = None,
                Err(error) => {
                    self.warning = Some(format!("edit not saved: {error}"));
                }
            }
        }
        Change::Committed
    }
}

fn white_balance_component(spec: &ControlSpec, values: TemperatureTint) -> f32 {
    if spec.id == ControlId::TINT {
        values.tint
    } else {
        values.temperature_k
    }
}

fn lookup(id: &str) -> Result<&'static ControlSpec, SettingsError> {
    control(id).ok_or_else(|| SettingsError::UnknownControl(id.to_owned()))
}

/// The default catalog location for this platform.
pub fn default_catalog_path() -> Option<PathBuf> {
    const FILE: &str = "catalog.sqlite3";
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(target_os = "macos") {
        env("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library/Application Support/Photo Workflow Lab")
                .join(FILE)
        })
    } else if cfg!(windows) {
        env("APPDATA").map(|data| PathBuf::from(data).join("Photo Workflow Lab").join(FILE))
    } else {
        env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .map(|data| data.join("photo-workflow-lab").join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::{ControlId, DevelopSettings};
    use raw_loader::{AsShotDynamicRange, DynamicRangeMode};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    const EXPOSURE: &str = ControlId::EXPOSURE.as_str();
    const TEMPERATURE: &str = ControlId::TEMPERATURE.as_str();
    const TINT: &str = ControlId::TINT.as_str();

    fn view<'a>(views: &'a [ControlView], id: &str) -> &'a ControlView {
        views.iter().find(|view| view.id == id).expect("control")
    }

    /// The panel's collapsible headings (#106) keep stable ids, and every
    /// control points at its own, in panel order.
    #[test]
    fn controls_sit_under_their_panel_headings_in_order() {
        let headings = panel_headings();
        assert_eq!(
            headings
                .iter()
                .map(|heading| (heading.id.as_str(), heading.label))
                .collect::<Vec<_>>(),
            [
                ("histogram", "Histogram"),
                ("white_balance", "White Balance"),
                ("light", "Light"),
                ("color", "Colour"),
                ("black_white", "Black & White"),
                ("lut", "LUT"),
                ("sharpening", "Sharpening"),
                ("presence", "Presence"),
                ("transform", "Transform"),
                ("lens", "Lens"),
                ("effects", "Effects"),
                // The disclosures (#172, #189): no heading rows.
                ("presence_detail", "Presence Detail"),
                ("lens_vignetting", "Lens Vignetting"),
                ("effects_detail", "Effects Detail"),
            ]
        );
        let views = Workspace::new().open().controls();
        let indexes: Vec<usize> = views.iter().map(|view| view.heading).collect();
        assert!(indexes.is_sorted(), "{indexes:?}");
        for view in &views {
            assert_eq!(headings[view.heading].label, view.section, "{}", view.id);
        }
        assert_eq!(headings[view(&views, EXPOSURE).heading].id, "light");
    }

    /// The Light heading's note (#174) names the setting and the baseline,
    /// or the process that applies it, and is absent at DR 100 %.
    #[test]
    fn the_dynamic_range_note_names_the_setting_and_its_baseline() {
        let dr = |mode, development, auto| {
            Some(AsShotDynamicRange {
                mode,
                development,
                auto,
            })
        };
        let manual_200 = dr(DynamicRangeMode::Manual, Some(200), None);
        let note = dynamic_range_note(manual_200, ProcessVersion::V8).expect("a note");
        assert_eq!(note.text, "DR 200 %: +1 EV");
        assert!(note.applied);
        assert_eq!(note.baseline_ev, 1.0);
        assert!(note.description.contains("1 stop darker"), "{note:?}");
        let auto_400 = dr(DynamicRangeMode::Auto, Some(100), Some(400));
        let note = dynamic_range_note(auto_400, ProcessVersion::LATEST).expect("a note");
        assert_eq!(note.text, "DR Auto 400 %: +2 EV");
        assert!(note.description.contains("2 stops darker"), "{note:?}");
        assert!(note.description.contains("chosen by DR Auto"), "{note:?}");
        let older = dynamic_range_note(manual_200, ProcessVersion::V7).expect("a note");
        assert_eq!(older.text, "DR 200 %: needs process 8");
        assert!(!older.applied);
        assert!(
            older.description.contains("Update to Current Process"),
            "{older:?}"
        );
        for none in [
            None,
            dr(DynamicRangeMode::Manual, Some(100), None),
            dr(DynamicRangeMode::Auto, Some(200), Some(100)),
            dr(DynamicRangeMode::Manual, Some(800), None),
            dr(DynamicRangeMode::Other(3), Some(200), Some(200)),
        ] {
            assert_eq!(
                dynamic_range_note(none, ProcessVersion::LATEST),
                None,
                "{none:?}"
            );
        }
    }

    /// Texture ▸ Threshold and Clarity ▸ Size (#172) are sub-controls
    /// under Presence's Detail disclosure, named for themselves beneath
    /// the control they refine; the Presence controls host it and say when
    /// it hides a change. Before process 9 they are disabled, and the
    /// first offers the update while no heading does.
    #[test]
    fn presence_detail_controls_sit_under_their_disclosure() {
        const THRESHOLD: &str = ControlId::TEXTURE_THRESHOLD.as_str();
        const SIZE: &str = ControlId::CLARITY_SIZE.as_str();
        const TEXTURE: &str = ControlId::TEXTURE.as_str();
        let headings = panel_headings();
        let detail = headings
            .iter()
            .position(|heading| heading.id == PRESENCE_DETAIL);
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let views = controller.controls();
        for (id, short) in [(THRESHOLD, "Threshold"), (SIZE, "Size")] {
            let sub = view(&views, id);
            assert_eq!((sub.disclosure, sub.short_label), (detail, short), "{id}");
            assert!(sub.enabled && !sub.offers_update, "{id}");
            assert_eq!(headings[sub.heading].id, "presence");
        }
        let texture = view(&views, TEXTURE);
        assert_eq!(
            (texture.disclosure, texture.hosts_disclosure),
            (None, detail)
        );
        assert_eq!(texture.short_label, "Texture");
        assert!(!texture.disclosure_edited);
        assert!(views.iter().all(|view| !view.hidden));
        assert_eq!(view(&views, EXPOSURE).hosts_disclosure, None);
        controller
            .document
            .preview(develop_settings::control(SIZE).expect("size"), 80.0)
            .expect("preview");
        assert!(view(&controller.controls(), TEXTURE).disclosure_edited);

        for (process, offered) in [
            (ProcessVersion::V8, Some(THRESHOLD)),
            (ProcessVersion::V7, Some(THRESHOLD)),
            (ProcessVersion::V2, None),
        ] {
            let document = EditDocument::new(
                DevelopSettings {
                    process_version: process,
                    ..DevelopSettings::default()
                },
                develop_settings::EditHistory::default(),
            );
            controller.document = document;
            let views = controller.controls();
            for id in [THRESHOLD, SIZE] {
                let sub = view(&views, id);
                assert!(!sub.enabled, "{process:?} {id}");
                assert_eq!(sub.needs_process, Some(9), "{process:?} {id}");
                assert_eq!(sub.offers_update, offered == Some(id), "{process:?} {id}");
                // Presence is disabled before process 6: no disclosure to
                // close, so its rows hide even if another photo opened it.
                assert_eq!(sub.hidden, process < ProcessVersion::V6, "{process:?} {id}");
            }
            let hosts = view(&views, TEXTURE).hosts_disclosure;
            assert_eq!(
                hosts,
                detail.filter(|_| process >= ProcessVersion::V6),
                "{process:?}"
            );
        }
    }

    /// Lens ▸ Vignetting's six controls sit under the Lens heading's
    /// Vignetting disclosure and the vignette's shape under Effects's Detail
    /// (#189), named for themselves; before process 10 the lens rows are
    /// disabled and the first offers the update, while the vignette, like
    /// the LUT, applies to every process.
    #[test]
    fn vignetting_controls_sit_under_their_disclosures() {
        let headings = panel_headings();
        let place = |id: &str| headings.iter().position(|heading| heading.id == id);
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let views = controller.controls();
        for (id, disclosure, short, preview, on_drag) in [
            (
                "lens.vignetting",
                LENS_VIGNETTING,
                "Amount",
                "falloff",
                false,
            ),
            (
                "lens.vignetting_midpoint",
                LENS_VIGNETTING,
                "Midpoint",
                "falloff",
                true,
            ),
            (
                "lens.vignetting_hardness",
                LENS_VIGNETTING,
                "Hardness",
                "falloff",
                true,
            ),
            (
                "lens.vignetting_roundness",
                LENS_VIGNETTING,
                "Roundness",
                "falloff",
                true,
            ),
            (
                "lens.vignetting_x",
                LENS_VIGNETTING,
                "Centre X",
                "falloff",
                true,
            ),
            (
                "lens.vignetting_y",
                LENS_VIGNETTING,
                "Centre Y",
                "falloff",
                true,
            ),
            (
                "effects.vignette_midpoint",
                EFFECTS_DETAIL,
                "Midpoint",
                "vignette",
                true,
            ),
            (
                "effects.vignette_roundness",
                EFFECTS_DETAIL,
                "Roundness",
                "vignette",
                true,
            ),
            (
                "effects.vignette_feather",
                EFFECTS_DETAIL,
                "Feather",
                "vignette",
                true,
            ),
            (
                "effects.vignette_highlights",
                EFFECTS_DETAIL,
                "Highlights",
                "",
                false,
            ),
        ] {
            let sub = view(&views, id);
            assert_eq!(
                (
                    sub.disclosure,
                    sub.short_label,
                    sub.preview,
                    sub.preview_on_drag
                ),
                (place(disclosure), short, preview, on_drag),
                "{id}"
            );
            assert!(sub.enabled && !sub.hidden, "{id}");
        }
        let distortion = view(&views, ControlId::DISTORTION.as_str());
        assert_eq!(
            (distortion.hosts_disclosure, distortion.disclosure_id),
            (place(LENS_VIGNETTING), LENS_VIGNETTING)
        );
        assert_eq!(distortion.disclosure_text, "Vignetting");
        let vignette = view(&views, ControlId::VIGNETTE.as_str());
        assert_eq!(
            (
                vignette.disclosure,
                vignette.hosts_disclosure,
                vignette.short_label
            ),
            (None, place(EFFECTS_DETAIL), "Vignette")
        );
        assert_eq!(
            (vignette.preview, vignette.preview_on_drag),
            ("vignette", false)
        );
        assert_eq!(headings[vignette.heading].id, "effects");
        assert!(!distortion.disclosure_edited);
        controller
            .document
            .preview(control("lens.vignetting_x").expect("x"), 20.0)
            .expect("preview");
        assert!(view(&controller.controls(), ControlId::DISTORTION.as_str()).disclosure_edited);

        controller.document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V9,
                ..DevelopSettings::default()
            },
            develop_settings::EditHistory::default(),
        );
        let views = controller.controls();
        for view in views
            .iter()
            .filter(|view| view.id.starts_with("lens.vignetting"))
        {
            assert!(!view.enabled && !view.hidden, "{}", view.id);
            assert_eq!(view.needs_process, Some(10), "{}", view.id);
            assert_eq!(
                view.offers_update,
                view.id == "lens.vignetting",
                "{}",
                view.id
            );
        }
        assert!(
            views
                .iter()
                .filter(|view| view.id.starts_with("effects."))
                .all(|view| view.enabled)
        );
    }

    struct Workspace(PathBuf);

    impl Workspace {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "desktop-edits-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("workspace");
            fs::write(path.join("photo.pef"), b"raw").expect("source");
            Self(path)
        }

        fn open(&self) -> EditController {
            EditController::open(
                &self.0.join("nested/catalog.sqlite3"),
                &self.0.join("photo.pef"),
            )
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn exposure(controller: &EditController) -> f32 {
        controller.document().live().adjustments.light.exposure_ev
    }

    #[test]
    fn a_drag_previews_live_and_commits_one_persisted_step_on_release() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert!(controller.is_persistent(), "{:?}", controller.warning());
        for value in [0.2, 0.7, 1.333] {
            assert_eq!(
                controller.preview(EXPOSURE, value).expect("preview"),
                Change::Preview
            );
        }
        assert_eq!(
            controller.preview(EXPOSURE, 1.333).expect("same"),
            Change::None
        );
        assert_eq!(controller.document().history().len(), 0);
        assert_eq!(
            controller
                .edit_parameters()
                .expect("params")
                .exposure
                .stops(),
            1.33
        );
        assert_eq!(
            controller.release(EXPOSURE).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.document().history().len(), 1);
        assert_eq!(controller.undo_label(), Some("Exposure"));
        assert_eq!(view(&controller.controls(), EXPOSURE).display, "+1.33 EV");

        let reopened = workspace.open();
        assert_eq!(exposure(&reopened), 1.33);
        assert_eq!(reopened.document().history().len(), 1);
    }

    #[test]
    fn a_click_without_movement_records_nothing() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert_eq!(controller.release(EXPOSURE).expect("release"), Change::None);
        assert!(controller.document().history().is_empty());
    }

    #[test]
    fn reset_is_one_step_and_undo_redo_survive_a_restart() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        controller.preview(EXPOSURE, 2.0).expect("preview");
        controller.release(EXPOSURE).expect("release");
        assert_eq!(
            controller.reset(EXPOSURE).expect("reset"),
            Change::Committed
        );
        assert_eq!(controller.document().history().len(), 2);
        assert!(view(&controller.controls(), EXPOSURE).is_default);
        assert_eq!(controller.reset(EXPOSURE).expect("noop"), Change::None);

        assert_eq!(controller.undo(), Change::Committed);
        assert_eq!(exposure(&controller), 2.0);
        drop(controller);

        let mut reopened = workspace.open();
        assert_eq!(exposure(&reopened), 2.0);
        assert_eq!(reopened.redo_label(), Some("Reset Exposure"));
        assert_eq!(reopened.redo(), Change::Committed);
        assert_eq!(reopened.document().live(), &DevelopSettings::default());
        assert_eq!(reopened.undo(), Change::Committed);
        assert_eq!(reopened.undo(), Change::Committed);
        assert_eq!(reopened.document().live(), &DevelopSettings::default());
        assert_eq!(reopened.undo(), Change::None);
    }

    /// A photo edited under process 2 (#140): sharpening is disabled and
    /// says what it needs; Update moves it to the current process as one
    /// saved step, keeping the edit, and undo takes it back.
    #[test]
    fn update_process_enables_sharpening_and_keeps_the_edit() {
        let workspace = Workspace::new();
        let catalog_path = workspace.0.join("nested/catalog.sqlite3");
        fs::create_dir_all(catalog_path.parent().expect("parent")).expect("dir");
        let old = DevelopSettings {
            process_version: ProcessVersion::V2,
            ..DevelopSettings::default()
        };
        let mut document = EditDocument::new(old, develop_settings::EditHistory::default());
        document
            .preview(control(EXPOSURE).expect("exposure"), 0.7)
            .expect("preview");
        assert!(document.commit("Exposure"));
        let mut catalog = EditCatalog::open(&catalog_path).expect("catalog");
        let photo = catalog
            .photo_for_source(&workspace.0.join("photo.pef"))
            .expect("photo");
        catalog.save(&photo, &document).expect("save");
        drop(catalog);

        const AMOUNT: &str = ControlId::SHARPEN_AMOUNT.as_str();
        let mut controller = workspace.open();
        assert_eq!(controller.process_version(), ProcessVersion::V2);
        let sharpening = view(&controller.controls(), AMOUNT).clone();
        assert!(!sharpening.enabled);
        assert_eq!(sharpening.needs_process, Some(6));
        assert_eq!(view(&controller.controls(), EXPOSURE).needs_process, None);

        let edited = controller.document().committed().adjustments.clone();
        assert_eq!(controller.update_process(), Change::Committed);
        assert_eq!(controller.process_version(), ProcessVersion::LATEST);
        assert_eq!(controller.document().committed().adjustments, edited);
        assert_eq!(controller.undo_label(), Some("Update Process"));
        let sharpening = view(&controller.controls(), AMOUNT).clone();
        assert!(sharpening.enabled);
        assert_eq!(sharpening.needs_process, None);
        assert_eq!(controller.update_process(), Change::None, "already current");

        let mut reopened = workspace.open();
        assert_eq!(reopened.process_version(), ProcessVersion::LATEST);
        assert_eq!(reopened.document().committed().adjustments, edited);
        assert_eq!(reopened.undo(), Change::Committed);
        assert_eq!(reopened.process_version(), ProcessVersion::V2);
        assert_eq!(reopened.document().committed().adjustments, edited);
        assert!(!view(&reopened.controls(), AMOUNT).enabled);
    }

    #[test]
    fn a_reset_during_a_drag_abandons_the_drag() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        controller.preview(EXPOSURE, 3.0).expect("preview");
        assert_eq!(controller.reset(EXPOSURE).expect("reset"), Change::Preview);
        assert!(controller.document().history().is_empty());
        assert_eq!(exposure(&controller), 0.0);
    }

    #[test]
    fn an_unusable_catalog_keeps_editing_in_memory_with_a_warning() {
        let workspace = Workspace::new();
        let blocked = workspace.0.join("not-a-directory");
        fs::write(&blocked, b"file").expect("blocker");
        let mut controller = EditController::open(
            &blocked.join("catalog.sqlite3"),
            &workspace.0.join("photo.pef"),
        );
        assert!(!controller.is_persistent());
        assert!(controller.warning().is_some());
        controller.preview(EXPOSURE, 1.0).expect("preview");
        assert_eq!(
            controller.release(EXPOSURE).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.undo(), Change::Committed);
    }

    #[test]
    fn unknown_control_ids_are_rejected() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert!(controller.preview("light.nope", 1.0).is_err());
        assert!(controller.release("light.nope").is_err());
        assert!(controller.reset("light.nope").is_err());
    }

    #[test]
    fn white_balance_shows_the_photo_values_and_drags_from_them() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let photo = PhotoWhiteBalance {
            as_shot: TemperatureTint::new(4402.4, 15.8),
            auto: Some(TemperatureTint::new(3388.0, -34.7)),
        };
        controller.set_photo_white_balance(Some(photo));
        let views = controller.controls();
        assert_eq!(view(&views, TEMPERATURE).display, "4402 K");
        assert_eq!(view(&views, TINT).display, "+16");
        assert!(view(&views, TEMPERATURE).is_default);
        assert_eq!(view(&views, TEMPERATURE).default, 4402.4);
        assert!(controller.summary().starts_with("WB As Shot | Exposure"));

        // A temperature drag keeps the as-shot tint and is one step.
        for value in [4500.0, 4800.0, 5000.0] {
            assert_eq!(
                controller.preview(TEMPERATURE, value).expect("preview"),
                Change::Preview
            );
        }
        assert_eq!(
            controller.release(TEMPERATURE).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.document().history().len(), 1);
        let white_balance = controller.document().live().adjustments.white_balance;
        assert_eq!(white_balance.mode, WhiteBalanceMode::Custom);
        assert_eq!(
            (white_balance.temperature_k, white_balance.tint),
            (5000.0, 16.0)
        );
        assert!(controller.edit_parameters().unwrap().white_balance.eq(
            &image_domain::WhiteBalance::Custom(TemperatureTint::new(5000.0, 16.0))
        ));

        // Auto shows the photo's estimate; Custom from the menu keeps it.
        assert_eq!(
            controller.set_white_balance_mode(WhiteBalanceMode::Auto),
            Change::Committed
        );
        assert_eq!(view(&controller.controls(), TEMPERATURE).display, "3388 K");
        assert_eq!(
            controller.set_white_balance_mode(WhiteBalanceMode::Custom),
            Change::Committed
        );
        let white_balance = controller.document().live().adjustments.white_balance;
        assert_eq!(
            (white_balance.temperature_k, white_balance.tint),
            (3388.0, -35.0)
        );
        assert_eq!(
            controller.set_white_balance(TemperatureTint::new(6100.0, 3.0), "White Balance Picker"),
            Change::Committed
        );
        assert_eq!(controller.undo_label(), Some("White Balance Picker"));
        assert_eq!(controller.reset(TINT).expect("reset"), Change::Committed);
        assert_eq!(controller.white_balance_mode(), WhiteBalanceMode::AsShot);
        assert_eq!(controller.document().history().len(), 5);

        let reopened = workspace.open();
        assert_eq!(reopened.white_balance_mode(), WhiteBalanceMode::AsShot);
        assert_eq!(reopened.document().history().len(), 5);
    }

    #[test]
    fn every_registry_control_is_exposed_to_the_ui() {
        let workspace = Workspace::new();
        let controller = workspace.open();
        let views = controller.controls();
        assert_eq!(views.len(), CONTROLS.len());
        for (view, spec) in views.iter().zip(CONTROLS) {
            assert_eq!(view.id, spec.id.as_str());
            assert_eq!(view.value, spec.default);
            assert!(view.is_default);
        }
    }

    #[test]
    fn perspective_sliders_preview_commit_one_step_and_keep_the_stored_crop() {
        use image_domain::CropRect;
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let cropped = Geometry {
            crop: Some(CropRect::new(0.1, 0.2, 0.5, 0.6)),
            ..Geometry::default()
        };
        controller.preview_geometry(cropped).expect("preview");
        controller.commit("Crop");
        let vertical = ControlId::PERSPECTIVE_VERTICAL.as_str();
        for value in [-10.0, -25.0, -40.0] {
            assert_eq!(
                controller.preview(vertical, value).expect("drag"),
                Change::Preview
            );
        }
        assert_eq!(controller.document().history().len(), 1, "nothing recorded");
        assert_eq!(
            controller.release(vertical).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.undo_label(), Some("Vertical"));
        assert_eq!(
            controller.document().history().len(),
            2,
            "one step per drag"
        );
        let geometry = controller.geometry();
        assert_eq!(geometry.perspective_vertical, -40.0);
        assert_eq!(geometry.crop, cropped.crop, "the stored crop is kept");
        assert!(controller.summary().ends_with("Vertical -40"));
        let view = controller
            .controls()
            .into_iter()
            .find(|view| view.id == vertical)
            .expect("view");
        assert_eq!((view.section, view.display.as_str()), ("Transform", "-40"));

        controller
            .preview(ControlId::DISTORTION.as_str(), 30.0)
            .expect("drag");
        controller
            .release(ControlId::DISTORTION.as_str())
            .expect("release");
        assert_eq!(
            controller.reset(vertical).expect("reset"),
            Change::Committed
        );
        assert_eq!(controller.undo_label(), Some("Reset Vertical"));
        assert_eq!(controller.geometry().warp_sliders(), [0.0, 0.0, 30.0]);
        assert_eq!(controller.undo(), Change::Committed);
        assert_eq!(controller.geometry().perspective_vertical, -40.0);
        assert_eq!(
            workspace.open().geometry().warp_sliders(),
            [-40.0, 0.0, 30.0],
            "persisted"
        );
    }

    /// The sharpening sliders (#127): one step per drag, into the edit
    /// parameters' spatial stage, in the summary only once changed, and
    /// Alt/Option-drag previews the mask (Masking) or the detail.
    #[test]
    fn sharpening_drags_are_steps_that_reach_the_edit_parameters() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let amount = ControlId::SHARPEN_AMOUNT.as_str();
        let masking = ControlId::SHARPEN_MASKING.as_str();
        let summary = controller.summary();
        assert!(!summary.contains("Amount"), "{summary}");
        let views = controller.controls();
        for id in [
            amount,
            ControlId::SHARPEN_RADIUS.as_str(),
            ControlId::SHARPEN_DETAIL.as_str(),
            masking,
        ] {
            let view = view(&views, id);
            assert_eq!(view.section, "Sharpening");
            assert!(view.is_default && view.enabled, "{id}");
            let preview = if id == masking { "mask" } else { "detail" };
            assert_eq!(view.preview, preview, "{id}");
        }
        assert_eq!(view(&views, EXPOSURE).preview, "");
        assert_eq!(
            view(&views, ControlId::SHARPEN_RADIUS.as_str()).display,
            "1.0 px"
        );

        for value in [60.0, 90.0, 120.0] {
            controller.preview(amount, value).expect("drag");
        }
        controller.release(amount).expect("release");
        controller.preview(masking, 35.0).expect("drag");
        controller.release(masking).expect("release");
        assert_eq!(
            controller.document().history().len(),
            2,
            "one step per drag"
        );
        assert_eq!(controller.undo_label(), Some("Masking"));
        let sharpening = controller.edit_parameters().expect("params").sharpening;
        assert_eq!((sharpening.amount, sharpening.masking), (120.0, 35.0));
        assert!(
            controller.summary().ends_with("Amount 120 | Masking 35"),
            "{}",
            controller.summary()
        );
        assert_eq!(controller.reset(amount).expect("reset"), Change::Committed);
        assert_eq!(controller.undo_label(), Some("Reset Amount"));
        assert_eq!(
            workspace
                .open()
                .edit_parameters()
                .expect("params")
                .sharpening
                .masking,
            35.0,
            "persisted"
        );
    }

    #[test]
    fn black_white_toggles_and_filters_are_steps_that_keep_the_mix() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let red = ControlId::BW_RED.as_str();
        assert!(!controller.black_white_enabled());
        assert_eq!(
            controller.black_white_filter(),
            Some(BlackWhiteFilter::Neutral)
        );
        assert!(!controller.summary().contains("B&W"));
        let views = controller.controls();
        let mix: Vec<_> = views
            .iter()
            .filter(|view| view.section == "Black & White")
            .collect();
        assert_eq!(mix.len(), 8);
        assert!(mix.iter().all(|view| view.is_default && view.enabled));

        assert_eq!(controller.set_black_white_enabled(true), Change::Committed);
        assert_eq!(controller.undo_label(), Some("Black & White"));
        assert!(
            controller.summary().ends_with("B&W Neutral"),
            "{}",
            controller.summary()
        );
        assert_eq!(
            controller.set_black_white_filter(BlackWhiteFilter::Orange),
            Change::Committed
        );
        assert_eq!(
            controller.undo_label(),
            Some("Black & White: Orange Filter")
        );
        assert!(controller.summary().ends_with("B&W Orange Filter"));

        // A drag is one step that leaves the preset for a custom mix.
        for value in [10.0, 25.0, 40.0] {
            controller.preview(red, value).expect("drag");
        }
        controller.release(red).expect("release");
        assert_eq!(controller.black_white_filter(), None);
        assert!(
            controller.summary().contains("B&W Custom | B&W Red +40"),
            "{}",
            controller.summary()
        );
        assert_eq!(controller.document().history().len(), 3);

        // Off keeps the mix and says nothing; on again restores it.
        assert_eq!(controller.set_black_white_enabled(false), Change::Committed);
        assert!(
            !controller.summary().contains("B&W"),
            "{}",
            controller.summary()
        );
        assert_eq!(
            controller.document().live().adjustments.black_white.red,
            40.0
        );
        assert_eq!(controller.set_black_white_enabled(false), Change::None);
        assert_eq!(controller.undo(), Change::Committed);
        assert!(controller.black_white_enabled());
        let reopened = workspace.open();
        assert_eq!(reopened.document().history().len(), 4, "persisted");
        assert_eq!(reopened.document().live().adjustments.black_white.red, 40.0);
        assert!(reopened.black_white_enabled());
    }

    #[test]
    fn a_crop_session_commits_one_persisted_step_and_cancel_drops_it() {
        use image_domain::CropRect;
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let cropped = Geometry {
            crop: Some(CropRect::new(0.1, 0.2, 0.5, 0.6)),
            straighten_degrees: -3.5,
            ..Geometry::default()
        };
        assert_eq!(
            controller.preview_geometry(cropped).expect("preview"),
            Change::Preview
        );
        assert_eq!(controller.cancel_preview(), Change::Preview);
        assert_eq!(controller.geometry(), Geometry::default());
        assert_eq!(controller.cancel_preview(), Change::None);

        controller.preview_geometry(cropped).expect("preview");
        assert_eq!(controller.commit("Crop"), Change::Committed);
        assert_eq!(controller.undo_label(), Some("Crop"));
        assert_eq!(controller.rotate(true), Change::Committed);
        assert_eq!(controller.flip_horizontal(), Change::Committed);
        let committed = controller.geometry();
        assert_eq!(committed.quarter_turns, 1);
        assert!(committed.flip_horizontal);
        assert_eq!(committed.straighten_degrees, 3.5);
        drop(controller);

        let mut reopened = workspace.open();
        assert_eq!(reopened.geometry(), committed);
        assert_eq!(reopened.document().history().len(), 3);
        reopened.undo();
        reopened.undo();
        assert_eq!(reopened.geometry(), cropped);
        assert_eq!(
            reopened.edit_parameters().expect("parameters").geometry,
            cropped
        );
    }
}
