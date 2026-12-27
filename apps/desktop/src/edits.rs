//! Slint-free edit controller: one photo's [`EditDocument`] plus its catalog
//! persistence. The UI forwards control input here and renders whatever
//! [`EditController::edit_parameters`] reports.

use std::path::Path;

use catalog_sqlite::{EditCatalog, PhotoId};
use develop_settings::{
    Adjustments, BlackWhiteAdjustments, BlackWhiteFilter, CONTROLS, ControlId, ControlKind,
    ControlSpec, EditDocument, LutAdjustments, LutInput, PerspectiveGuides, ProcessVersion,
    Section, SettingsError, SettingsTransfer, ToneCurveAdjustments, WhiteBalanceAdjustments,
    WhiteBalanceMode, control,
    presets::{self, NotLatest, Preset, PresetApplication},
};
use image_domain::{EditParameters, Geometry, TemperatureTint, VignetteStyle};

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
    /// What the slider previews while Option/Alt is held during a drag
    /// (#197): `mask` (Masking's edge mask), `detail` (the other Detail
    /// controls: the detail Sharpening, Texture and Clarity add, #128),
    /// `falloff` (Lens ▸ Vignetting's falloff) or `vignette` (Effects ▸
    /// Vignette's mask; #189) or "" (none). Without Option a drag renders
    /// the photo.
    pub preview: &'static str,
    /// For a sub-control (Texture ▸ Threshold, Clarity ▸ Size; #172): the
    /// place in [`panel_headings`] of the disclosure it shows under, a
    /// compact row beneath the control it refines.
    pub disclosure: Option<usize>,
    /// A compact, indented row in the smaller size: a sub-control, or a
    /// row of a group that reads as one beneath its sub-heading, as
    /// Grain's do (Post-Crop Vignette's Amount; #379).
    pub compact: bool,
    /// The panel's label: a sub-control's own name ("Threshold"), shown
    /// beneath the control it refines; [`Self::label`] otherwise.
    pub short_label: &'static str,
    /// For a control under a heading that carries a disclosure (Presence's
    /// Detail, Effects's Detail): that disclosure's place in
    /// [`panel_headings`].
    pub hosts_disclosure: Option<usize>,
    /// With [`Self::hosts_disclosure`]: whether its toggle sits on the
    /// section heading (Presence's Detail) or on the sub-heading of the
    /// group it refines (Effects ▸ Post-Crop Vignette's Detail; #204).
    pub disclosure_on_heading: bool,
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
    /// The first control of a labelled group within its section (#204,
    /// [`GROUPS`]): the group's sub-heading, shown above it, and what the
    /// group does (its hover hint); "" otherwise.
    pub group_title: &'static str,
    pub group_description: &'static str,
    /// With [`Self::group_title`]: the disclosure the sub-heading opens
    /// and closes (Lens ▸ Vignetting Correction), its place in
    /// [`panel_headings`]; `None` for a sub-heading that only names its
    /// group.
    pub group_opens: Option<usize>,
    /// With [`Self::group_opens`]: its id for `develop.section`.
    pub group_opens_id: &'static str,
    /// With [`Self::group_opens`]: what the closed group says on its
    /// sub-heading (its changed amount, or the process it needs), and
    /// whether a control in it is changed.
    pub group_summary: String,
    pub group_edited: bool,
}

/// The disclosure on the Presence heading that shows Texture ▸ Threshold
/// and Clarity ▸ Size (#172). It is a heading of its own in
/// [`panel_headings`], collapsed by default, so `develop.section` opens it
/// and the layout remembers it; it has no heading row.
pub const PRESENCE_DETAIL: &str = "presence_detail";
/// Lens ▸ Vignetting Correction (#189): the disclosure its group's
/// sub-heading opens (#204).
pub const LENS_VIGNETTING: &str = "lens_vignetting";
/// Lens ▸ Defringe (#173): the disclosure its group's sub-heading opens.
pub const LENS_DEFRINGE: &str = "lens_defringe";
/// The disclosure on the Colour heading that shows the Colour Mixer
/// (#249): its swatch row and the band's, or the channel's, sliders.
pub const COLOR_MIXER: &str = "color_mixer";
/// The disclosure on Effects ▸ Post-Crop Vignette's sub-heading that shows
/// the vignette's style and shape.
pub const EFFECTS_DETAIL: &str = "effects_detail";
/// Effects ▸ Grain (#265): the disclosure its group's sub-heading opens.
pub const EFFECTS_GRAIN: &str = "effects_grain";
/// Detail ▸ Noise Reduction's heading (#321), collapsed at first.
pub const NOISE_REDUCTION_HEADING: &str = "noise_reduction";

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

/// A labelled group within a Develop section (#204): a small sub-heading
/// above its first control, so Lens reads as Profile corrections,
/// Distortion and Vignetting Correction, and the lens correction and the
/// creative Post-Crop Vignette are named apart.
#[derive(Debug)]
pub struct PanelGroup {
    pub first: ControlId,
    pub title: &'static str,
    /// What the group does: the sub-heading's hover hint and accessible
    /// description.
    pub description: &'static str,
    /// The disclosure the sub-heading opens and closes, when the whole
    /// group hides behind it; `None` for a sub-heading that only names it.
    pub opens: Option<&'static str>,
}

pub const GROUPS: [PanelGroup; 10] = [
    // Detail ▸ Noise Reduction (#321): its rows read Amount, Detail,
    // Contrast and Amount, Detail, Smoothness beneath these, so they fit
    // beside their sliders.
    PanelGroup {
        first: ControlId::NOISE_LUMINANCE,
        title: "Luminance",
        description: "Smooths grain in brightness, knowing how noisy the photo's ISO is: \
                      Detail keeps more fine detail, Contrast puts back contrast on clear \
                      edges. Process 17",
        opens: None,
    },
    PanelGroup {
        first: ControlId::NOISE_COLOR,
        title: "Colour",
        description: "Removes colour speckle; 25 is the automatic level every photo has. \
                      Detail keeps colour edges sharper, Smoothness evens out larger colour \
                      blotches. Process 17",
        opens: None,
    },
    PanelGroup {
        first: ControlId::LENS_VIGNETTING,
        title: "Vignetting Correction",
        description: "Corrects the lens's own vignetting: brightens (or darkens) the corners of \
                      the whole, uncropped frame in the scene, before exposure, on top of any \
                      profile in the RAW. Process 10",
        opens: Some(LENS_VIGNETTING),
    },
    PanelGroup {
        first: ControlId::DEFRINGE_PURPLE_AMOUNT,
        title: "Defringe",
        description: "Removes the purple and green fringes a fast lens leaves along \
                      high-contrast edges wide open (axial chromatic aberration): pixels of \
                      the fringe hue next to an edge take the neutral colour around them. \
                      Profile corrections already remove the colour shift across the frame. \
                      Process 6",
        opens: Some(LENS_DEFRINGE),
    },
    PanelGroup {
        first: ControlId::VIGNETTE,
        title: "Post-Crop Vignette",
        description: "A creative vignette: darkens or lightens the edges of the cropped picture \
                      and follows the crop",
        opens: None,
    },
    PanelGroup {
        first: ControlId::GRAIN_AMOUNT,
        title: "Grain",
        description: "Film grain on the finished picture, strongest in the mid-tones: Size makes \
                      it coarser, Roughness more irregular. It is fixed to the photo, so 1:1 \
                      shows the export's grain and smaller views a finer, weaker version of it",
        opens: Some(EFFECTS_GRAIN),
    },
    // Calibration's Shadows and primaries (#249), as Lightroom's panel
    // names them.
    PanelGroup {
        first: ControlId::SHADOWS_TINT,
        title: "Shadows",
        description: "Tints the shadows towards magenta (+) or green (-), fading out towards \
                      the highlights: corrects a camera's colour cast in the dark tones",
        opens: None,
    },
    PanelGroup {
        first: ControlId::RED_PRIMARY_HUE,
        title: "Red Primary",
        description: "Turns the camera's red primary towards orange and yellow (+) or magenta \
                      (-), and saturates or desaturates it: every colour with red in it follows",
        opens: None,
    },
    PanelGroup {
        first: ControlId::GREEN_PRIMARY_HUE,
        title: "Green Primary",
        description: "Turns the camera's green primary towards aqua (+) or yellow (-), and \
                      saturates or desaturates it: every colour with green in it follows",
        opens: None,
    },
    PanelGroup {
        first: ControlId::BLUE_PRIMARY_HUE,
        title: "Blue Primary",
        description: "Turns the camera's blue primary towards purple and magenta (+) or aqua \
                      (-), and saturates or desaturates it: every colour with blue in it follows",
        opens: None,
    },
];

/// A control's name in the panel. Beneath a group's sub-heading (#204) a
/// control is named for itself ("Amount" for Vignetting Correction,
/// "Centre X" for Vignetting Correction Centre X), and so is a sub-control
/// beneath its heading ("Threshold" for Texture Threshold). Defringe's
/// rows go in pairs under their colour so they fit beside the slider:
/// "Purple", "Hue Min", "Hue Max", then "Green", "Hue Min", "Hue Max".
fn short_label(spec: &ControlSpec) -> &'static str {
    // The parametric curve's amounts (#248) sit beneath the curve.
    if spec.section == Section::ToneCurve {
        return spec.label.strip_prefix("Curve ").unwrap_or(spec.label);
    }
    match spec.id {
        ControlId::DEFRINGE_PURPLE_AMOUNT => return "Purple",
        ControlId::DEFRINGE_GREEN_AMOUNT => return "Green",
        ControlId::DEFRINGE_PURPLE_HUE_MIN | ControlId::DEFRINGE_GREEN_HUE_MIN => {
            return "Hue Min";
        }
        ControlId::DEFRINGE_PURPLE_HUE_MAX | ControlId::DEFRINGE_GREEN_HUE_MAX => {
            return "Hue Max";
        }
        _ => {}
    }
    // Only a group in the control's own section names it: Light's
    // Shadows stays "Shadows" beside Calibration's Shadows group.
    let in_section = |group: &PanelGroup| {
        control(group.first.as_str()).is_some_and(|first| first.section == spec.section)
    };
    for group in GROUPS.iter().filter(|group| in_section(group)) {
        if spec.label == group.title {
            return "Amount";
        }
        if let Some(own) = spec
            .label
            .strip_prefix(group.title)
            .and_then(|rest| rest.strip_prefix(' '))
        {
            return own;
        }
    }
    match disclosure_of(spec) {
        Some(_) => spec
            .label
            .split_once(' ')
            .map_or(spec.label, |(_, own)| own),
        None => spec.label,
    }
}

/// The group `spec` heads, if any.
fn group_headed_by(spec: &ControlSpec) -> Option<&'static PanelGroup> {
    GROUPS.iter().find(|group| group.first == spec.id)
}

/// Whether a disclosure's toggle sits on its section heading rather than
/// on a group's sub-heading.
fn on_heading(disclosure: &Disclosure) -> bool {
    disclosure.id == PRESENCE_DETAIL || disclosure.id == COLOR_MIXER
}

pub const DISCLOSURES: [Disclosure; 6] = [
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
        text: "Vignetting Correction",
        shows: "the lens vignetting correction",
        members: ControlSpec::is_lens_vignetting,
    },
    Disclosure {
        id: LENS_DEFRINGE,
        host: "lens",
        label: "Lens Defringe",
        text: "Defringe",
        shows: "the purple and green fringe amounts and hue ranges",
        members: ControlSpec::is_defringe,
    },
    Disclosure {
        id: EFFECTS_DETAIL,
        host: "effects",
        label: "Effects Detail",
        text: "Detail",
        shows: "the post-crop vignette's Style, Midpoint, Roundness, Feather and Highlights",
        members: |spec| {
            spec.section == Section::Effects && spec.id != ControlId::VIGNETTE && !spec.is_grain()
        },
    },
    Disclosure {
        id: EFFECTS_GRAIN,
        host: "effects",
        label: "Effects Grain",
        text: "Grain",
        shows: "the grain's Amount, Size and Roughness",
        members: ControlSpec::is_grain,
    },
    Disclosure {
        id: COLOR_MIXER,
        host: "color",
        label: "Colour Mixer",
        text: "Mixer",
        shows: "the Colour Mixer: each band's Hue, Saturation and Luminance",
        members: |spec| spec.section == Section::ColorMixer,
    },
];

/// The disclosure `spec` shows under, for a sub-control.
fn disclosure_of(spec: &ControlSpec) -> Option<&'static Disclosure> {
    DISCLOSURES
        .iter()
        .find(|disclosure| (disclosure.members)(spec))
}

/// Which usable lens profiles a photo's file embeds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LensProfiles {
    /// A distortion profile (#92), applied from process 7.
    pub distortion: bool,
    /// A lateral chromatic aberration profile (#167), applied from
    /// process 12.
    pub chromatic: bool,
}

/// Why the Lens panel's profile corrections (#92, #167) are unavailable
/// for a photo, `None` when they are available: `profiles` is which usable
/// profiles its file has (`None` while it opens), `process` its process
/// version. They are available when the process applies at least one of
/// the file's profiles. Shown as the checkbox's hint and returned by
/// `develop.lens.profile`.
pub fn lens_profile_unavailable(
    profiles: Option<LensProfiles>,
    process: ProcessVersion,
) -> Option<&'static str> {
    let Some(profiles) = profiles else {
        return Some("The photo is still opening");
    };
    let distortion = profiles.distortion && process.corrects_lens_distortion();
    let chromatic = profiles.chromatic && process.corrects_lateral_chromatic_aberration();
    if distortion || chromatic {
        None
    } else if profiles.distortion {
        Some(
            "Lens profile corrections need process 7: use Photo ▸ Update to \
             Current Process",
        )
    } else if profiles.chromatic {
        Some(
            "This photo's lens profile corrects colour fringes only, which needs \
             process 12: use Photo ▸ Update to Current Process",
        )
    } else {
        Some(
            "This photo's file has no lens profile: only Fujifilm RAFs embed one \
             (the manual Distortion slider still applies)",
        )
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
                "{exposed} Process {first} adds +{stops} EV back: use Photo ▸ Update to \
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
    // The LUT's strength sits in the LUTs section, with the photo's LUT
    // (#437).
    if spec.section == Section::Lut {
        return PanelHeading {
            id: LUTS_HEADING.to_owned(),
            label: "LUTs",
        };
    }
    // A group named for a section is that section's heading: the Colour
    // Mixer's rows sit under Colour (#249).
    let id = match Section::ALL
        .iter()
        .find(|section| section.label() == spec.group)
    {
        Some(section) => section.id().to_owned(),
        None => spec.group.to_lowercase().replace([' ', '&'], "_"),
    };
    PanelHeading {
        id,
        label: spec.group,
    }
}

/// The Presets section's heading (#188): first in the scrolling content,
/// so second here; ui/adjustments.slint places the section.
pub const PRESETS_HEADING: &str = "presets";
/// The LUTs section's heading (#368), after Presets: the LUT's settings
/// (#81) are its rows (#437), and ui/adjustments.slint adds the list.
pub const LUTS_HEADING: &str = "luts";
pub const FILM_HEADING: &str = "film";
/// The Profile section's heading id (#254), after Calibration.
pub const PROFILE_HEADING: &str = "profile";

/// The Develop panel's headings, in order: the histogram (#144) and the
/// presets (#188), which have no controls, then the controls' sections and
/// groups, then Profile and Film, followed by the nested disclosures.
pub fn panel_headings() -> Vec<PanelHeading> {
    let mut headings = vec![
        PanelHeading {
            id: "histogram".to_owned(),
            label: "Histogram",
        },
        PanelHeading {
            id: PRESETS_HEADING.to_owned(),
            label: "Presets",
        },
        PanelHeading {
            id: LUTS_HEADING.to_owned(),
            label: "LUTs",
        },
    ];
    for spec in CONTROLS {
        let heading = heading_of(spec);
        if !headings.contains(&heading) {
            headings.push(heading);
        }
    }
    headings.extend([
        PanelHeading {
            id: PROFILE_HEADING.to_owned(),
            label: "Profile",
        },
        PanelHeading {
            id: FILM_HEADING.to_owned(),
            label: "Film",
        },
    ]);
    headings.extend(DISCLOSURES.iter().map(|disclosure| PanelHeading {
        id: disclosure.id.to_owned(),
        label: disclosure.label,
    }));
    headings
}

/// What Lens ▸ Defringe (#173) does, as "Purple 5, Green 2": its non-zero
/// amounts, with "(hue)" after one whose hue range is changed; "" while
/// both are off.
pub fn defringe_summary(adjustments: &Adjustments) -> String {
    let lens = &adjustments.lens;
    let off = image_domain::DefringeControls::OFF;
    [
        (
            "Purple",
            lens.defringe_purple_amount,
            (lens.defringe_purple_hue_min, lens.defringe_purple_hue_max)
                != (off.purple_hue_min, off.purple_hue_max),
        ),
        (
            "Green",
            lens.defringe_green_amount,
            (lens.defringe_green_hue_min, lens.defringe_green_hue_max)
                != (off.green_hue_min, off.green_hue_max),
        ),
    ]
    .into_iter()
    .filter(|(_, amount, _)| *amount > 0.0)
    .map(|(name, amount, hue)| format!("{name} {amount:.0}{}", if hue { " (hue)" } else { "" }))
    .collect::<Vec<_>>()
    .join(", ")
}

/// The filter a black & white mix matches, or "Custom".
pub fn black_white_filter_label(black_white: &BlackWhiteAdjustments) -> &'static str {
    black_white
        .filter()
        .map_or("Custom", BlackWhiteFilter::label)
}

/// A slider's track (sliders B, #264; `DevelopSlider.track`): coloured
/// where the colour is what the slider changes. Temp runs cool to warm,
/// Tint green to magenta (Calibration's Shadows tint too), a mixer band's
/// or a primary's Hue from its neighbour through it to the other, and a
/// hue that turns all the way round (Colour Grading's, a colour range
/// mask's) shows every hue. Every other slider is plain ("").
pub fn slider_track(id: &str) -> &'static str {
    const BANDS: [(&str, &str); 8] = [
        ("red", "hue-red"),
        ("orange", "hue-orange"),
        ("yellow", "hue-yellow"),
        ("green", "hue-green"),
        ("aqua", "hue-aqua"),
        ("purple", "hue-purple"),
        ("blue", "hue-blue"),
        ("magenta", "hue-magenta"),
    ];
    match id {
        "white_balance.temperature" | "mask.temperature" => "temp",
        "white_balance.tint" | "mask.tint" | "calibration.shadows_tint" => "tint",
        "mask.hue" => "hue",
        _ if crate::colour_grading::is_hue(id) => "hue",
        _ => id
            .strip_prefix("color_mixer.")
            .or_else(|| id.strip_prefix("calibration."))
            .and_then(|rest| rest.strip_suffix("_hue"))
            .and_then(|band| BANDS.iter().find(|(name, _)| *name == band))
            .map_or("", |(_, track)| track),
    }
}

/// What `spec`'s slider previews while Option/Alt is held during a drag
/// (#127, #189, #197, #321).
pub fn preview_mode(spec: &ControlSpec) -> &'static str {
    match spec.section {
        Section::Detail if spec.id == ControlId::SHARPEN_MASKING => "mask",
        // Luminance's sliders show what it smooths (#321); Colour has no
        // grey view.
        Section::Detail if spec.is_noise_reduction() => {
            if spec.id.as_str().starts_with("detail.noise_luminance") {
                "noise"
            } else {
                ""
            }
        }
        Section::Detail => "detail",
        Section::Lens if spec.is_lens_vignetting() => "falloff",
        Section::Effects if spec.id != ControlId::VIGNETTE_HIGHLIGHTS && !spec.is_grain() => {
            "vignette"
        }
        _ => "",
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LookPreview {
    Preset,
    Lut,
    Film,
}

pub struct EditController {
    store: Option<(EditCatalog, catalog_sqlite::Version)>,
    document: EditDocument,
    warning: Option<String>,
    catalog_writing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    write_refused: bool,
    photo_white_balance: Option<PhotoWhiteBalance>,
    /// A Film, LUT or preset preview (including a preset Amount drag).
    /// Other edits drop it first so they never commit the preview.
    look_preview: Option<LookPreview>,
    /// The live preview is the white balance under the pointer while
    /// Option is held with the eyedropper (#381): like a preset's, never
    /// committed by another edit.
    white_balance_preview: bool,
}

impl EditController {
    /// Opens `source`'s persisted edits. A catalog that cannot be opened or
    /// read never blocks viewing: the photo opens neutral, edits stay
    /// in-memory for this session, and [`Self::warning`] says why.
    pub fn open(catalog_path: &Path, source: &Path) -> Self {
        match Self::try_open(catalog_path, source) {
            Ok((catalog, version, document)) => Self {
                store: Some((catalog, version)),
                document,
                warning: None,
                catalog_writing: Default::default(),
                write_refused: false,
                photo_white_balance: None,
                look_preview: None,
                white_balance_preview: false,
            },
            Err(error) => Self {
                store: None,
                document: EditDocument::default(),
                warning: Some(format!("edits will not be saved: {error}")),
                catalog_writing: Default::default(),
                write_refused: false,
                photo_white_balance: None,
                look_preview: None,
                white_balance_preview: false,
            },
        }
    }

    /// An editor whose edits live only for this session.
    pub fn unsaved(reason: impl Into<String>) -> Self {
        Self {
            store: None,
            document: EditDocument::default(),
            warning: Some(reason.into()),
            catalog_writing: Default::default(),
            write_refused: false,
            photo_white_balance: None,
            look_preview: None,
            white_balance_preview: false,
        }
    }

    /// Opens a catalogued photo's edits by its id, without touching its
    /// file: an offline original cannot be resolved (#227, step 3).
    pub fn open_catalogued(
        catalog_path: &Path,
        photo: &PhotoId,
        version: Option<&catalog_sqlite::VersionId>,
    ) -> Self {
        let opened = EditCatalog::open(catalog_path).and_then(|catalog| {
            let version = match version {
                Some(id) => catalog.version(id)?,
                None => catalog.current_version(photo)?,
            };
            if &version.photo != photo {
                return Err(catalog_sqlite::CatalogError::InvalidVersion(
                    "that version belongs to a different photo",
                ));
            }
            let document = catalog.load_version(&version.id)?;
            Ok((catalog, version, document))
        });
        match opened {
            Ok((catalog, version, document)) => Self {
                store: Some((catalog, version)),
                document,
                warning: None,
                catalog_writing: Default::default(),
                write_refused: false,
                photo_white_balance: None,
                look_preview: None,
                white_balance_preview: false,
            },
            Err(error) => Self::unsaved(format!("edits will not be saved: {error}")),
        }
    }

    fn try_open(
        catalog_path: &Path,
        source: &Path,
    ) -> Result<(EditCatalog, catalog_sqlite::Version, EditDocument), catalog_sqlite::CatalogError>
    {
        if let Some(parent) = catalog_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut catalog = EditCatalog::open(catalog_path)?;
        let photo = catalog.photo_for_source(source)?;
        let version = catalog.current_version(&photo)?;
        let document = catalog.load_version(&version.id)?;
        Ok((catalog, version, document))
    }

    pub fn document(&self) -> &EditDocument {
        &self.document
    }

    pub fn set_catalog_writing(&mut self, writing: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.catalog_writing = writing;
    }

    fn edits_paused(&self) -> bool {
        self.catalog_writing
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn refuse_if_paused(&mut self) -> Option<Change> {
        self.edits_paused().then(|| self.refuse_import_edit())
    }

    pub(crate) fn take_write_refused(&mut self) -> bool {
        std::mem::take(&mut self.write_refused)
    }

    fn refuse_import_edit(&mut self) -> Change {
        self.cancel_preview();
        self.write_refused = true;
        self.warning = Some(format!(
            "{}; this change was not applied",
            catalog_sqlite::LONG_WRITE_BUSY
        ));
        Change::Preview
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_persistent(&self) -> bool {
        self.store.is_some()
    }

    /// The catalog id of the photo being edited, when edits are saved.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn photo_id(&self) -> Option<&PhotoId> {
        self.version().map(|version| &version.photo)
    }

    pub fn version(&self) -> Option<&catalog_sqlite::Version> {
        self.store.as_ref().map(|(_, version)| version)
    }

    pub(crate) fn update_version(&mut self, version: catalog_sqlite::Version) {
        if let Some((_, open)) = &mut self.store
            && open.id == version.id
        {
            *open = version;
        }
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
        // The vignette's style (#197) heads Effects's Detail.
        let edited = |disclosure: &Disclosure| {
            CONTROLS
                .iter()
                .filter(|spec| (disclosure.members)(spec))
                .any(|spec| !spec.is_default(adjustments))
                || (disclosure.id == EFFECTS_DETAIL
                    && adjustments.effects.vignette_style != VignetteStyle::default())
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
                    // A black & white photo has no colours to mix (#249).
                    enabled: spec.applies_to(process)
                        && !(spec.section == Section::ColorMixer
                            && adjustments.black_white.enabled),
                    needs_process: (!spec.applies_to(process))
                        .then(|| spec.minimum_process().number()),
                    preview: preview_mode(spec),
                    disclosure: disclosure_of(spec).and_then(|disclosure| place(disclosure.id)),
                    compact: disclosure_of(spec).is_some() || spec.id == ControlId::VIGNETTE,
                    hidden: disclosure_of(spec).is_some_and(|disclosure| !host_applies(disclosure)),
                    short_label: short_label(spec),
                    hosts_disclosure: None,
                    disclosure_on_heading: false,
                    disclosure_id: "",
                    disclosure_text: "",
                    disclosure_description: "",
                    disclosure_edited: false,
                    offers_update: offering == Some(spec.id),
                    group_title: group_headed_by(spec).map_or("", |group| group.title),
                    group_description: group_headed_by(spec).map_or("", |group| group.description),
                    group_opens: group_headed_by(spec)
                        .and_then(|group| group.opens)
                        .and_then(place),
                    group_opens_id: group_headed_by(spec)
                        .and_then(|group| group.opens)
                        .unwrap_or_default(),
                    group_summary: String::new(),
                    group_edited: false,
                }
            })
            .collect();
        for disclosure in &DISCLOSURES {
            let changed = edited(disclosure);
            // A group whose sub-heading is the disclosure (#204) says,
            // while closed, what its first control is set to.
            if let Some(view) = views
                .iter_mut()
                .find(|view| view.group_opens.is_some() && view.group_opens == place(disclosure.id))
            {
                view.group_edited = changed;
                view.group_summary = match view.needs_process {
                    Some(process) => format!("Needs process {process}"),
                    None if disclosure.id == LENS_DEFRINGE => defringe_summary(adjustments),
                    None if !view.is_default => view.display.clone(),
                    None => String::new(),
                };
                continue;
            }
            let hosted = place(disclosure.id).filter(|_| host_applies(disclosure));
            for view in &mut views {
                if headings
                    .get(view.heading)
                    .is_some_and(|heading| heading.id == disclosure.host)
                {
                    view.hosts_disclosure = hosted;
                    view.disclosure_on_heading = on_heading(disclosure);
                    view.disclosure_id = disclosure.id;
                    view.disclosure_text = disclosure.text;
                    view.disclosure_description = disclosure.shows;
                    view.disclosure_edited = changed;
                }
            }
        }
        views
    }

    /// Lens ▸ Defringe's summary (#173): see [`defringe_summary`].
    pub fn defringe_summary(&self) -> String {
        defringe_summary(&self.document.live().adjustments)
    }

    /// What a collapsed Lens heading says (#204): what is changed in it,
    /// as "Profile off · Distortion -12 · Vignetting +60"; "" at its
    /// defaults.
    pub fn lens_summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        let mut parts = Vec::new();
        if !adjustments.geometry.profile_corrections {
            parts.push("Profile off".to_owned());
        }
        for (id, name) in [
            (ControlId::DISTORTION, "Distortion"),
            (ControlId::LENS_VIGNETTING, "Vignetting"),
        ] {
            if let Some(spec) = control(id.as_str())
                && !spec.is_default(adjustments)
            {
                parts.push(format!("{name} {}", spec.format(spec.get(adjustments))));
            }
        }
        let defringe = defringe_summary(adjustments);
        if !defringe.is_empty() {
            parts.push(format!("Defringe {defringe}"));
        }
        parts.join(" · ")
    }

    /// What a collapsed Noise Reduction heading says (#321): the controls
    /// away from their defaults, as "Luminance 40 · Colour 60"; "" at the
    /// defaults.
    pub fn noise_reduction_summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        CONTROLS
            .iter()
            .filter(|spec| spec.is_noise_reduction() && !spec.is_default(adjustments))
            .map(|spec| format!("{} {}", spec.label, spec.format(spec.get(adjustments))))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// What a collapsed Effects heading says (#189, #265): what is changed
    /// in it, as "Post-Crop Vignette -30 (Paint) · Grain 25"; "" at its
    /// defaults. Grain counts once it has an Amount.
    pub fn effects_summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        let mut parts = Vec::new();
        for id in [ControlId::VIGNETTE, ControlId::GRAIN_AMOUNT] {
            if let Some(spec) = control(id.as_str())
                && !spec.is_default(adjustments)
            {
                let mut part = format!(
                    "{} {}",
                    group_headed_by(spec).map_or(spec.label, |group| group.title),
                    spec.format(spec.get(adjustments))
                );
                if id == ControlId::VIGNETTE
                    && adjustments.effects.vignette_style != VignetteStyle::default()
                {
                    part.push_str(&format!(
                        " ({})",
                        adjustments.effects.vignette_style.label()
                    ));
                }
                parts.push(part);
            }
        }
        parts.join(" · ")
    }

    /// A short description of the live settings that differ from a
    /// never-edited photo's, for the Develop status chip; empty when
    /// nothing is changed, which hides the chip (#314).
    pub fn summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        let white_balance = adjustments.white_balance;
        let mut parts = Vec::new();
        match white_balance.mode {
            WhiteBalanceMode::AsShot => {}
            mode if mode.is_per_photo() => parts.push(format!("WB {}", mode.label())),
            mode => parts.push(format!(
                "WB {} {:.0} K {:+.0}",
                mode.label(),
                white_balance.temperature_k,
                white_balance.tint
            )),
        }
        parts.extend(
            CONTROLS
                .iter()
                .filter(|spec| spec.kind == ControlKind::Value)
                // The LUT's strength with the LUT, below.
                .filter(|spec| spec.section != Section::Lut)
                .filter(|spec| !spec.is_default(adjustments))
                .map(|spec| format!("{} {}", spec.label, spec.format(spec.get(adjustments)))),
        );
        // The Tone Curve's shape (#248): moved splits and edited point
        // curves.
        let curve = &adjustments.tone_curve;
        if curve.splits() != image_domain::ParametricCurve::DEFAULT_SPLITS {
            let [shadows, midtones, highlights] = curve.splits();
            parts.push(format!(
                "Curve Splits {shadows:.0}/{midtones:.0}/{highlights:.0}"
            ));
        }
        for channel in image_domain::CurveChannel::ALL {
            if !curve.points(channel).is_empty() && !curve.is_channel_identity(channel) {
                parts.push(format!("Curve {}", channel.label()));
            }
        }
        if !adjustments.spots.is_empty() {
            parts.push(format!("Spots {}", adjustments.spots.len()));
        }
        if !adjustments.masks.is_empty() {
            parts.push(format!("Masks {}", adjustments.masks.len()));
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
        // A painted vignette (#197).
        if adjustments.effects.vignette_style != VignetteStyle::default() {
            parts.push(format!(
                "Post-Crop Vignette Style {}",
                adjustments.effects.vignette_style.label()
            ));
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

    /// The committed photo's LUT, without a preview.
    pub fn committed_lut(&self) -> &LutAdjustments {
        &self.document.committed().adjustments.lut
    }

    /// Browsing LUTs changes the photo, not the controls above the list.
    pub fn lut_for_controls(&self) -> &LutAdjustments {
        if self.look_preview == Some(LookPreview::Lut) {
            self.committed_lut()
        } else {
            self.lut()
        }
    }

    /// Shows `lut` on the photo as the live preview, recording nothing (a
    /// LUT under the pointer in the LUTs panel, #368). Like a preset's
    /// preview, any other edit drops it first.
    pub fn preview_lut(&mut self, lut: LutAdjustments) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.document.live().clone();
        let mut adjustments = self.document.committed().adjustments.clone();
        adjustments.lut = lut;
        self.document.preview_adjustments(adjustments);
        self.white_balance_preview = false;
        self.look_preview = self
            .document
            .has_uncommitted_preview()
            .then_some(LookPreview::Lut);
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    /// Gives the open photo's LUT the name `names` picks (the LUT was
    /// renamed or moved in the store, #368), without a step; the catalog
    /// is updated separately. Whether it changed.
    pub fn rename_lut(&mut self, names: impl Fn(&str, &str) -> Option<String>) -> bool {
        let lut = &self.document.committed().adjustments.lut;
        let Some(id) = lut.id.clone() else {
            return false;
        };
        match names(&id, &lut.name) {
            Some(name) => self.document.rename_lut(&id, &name),
            None => false,
        }
    }

    /// Replaces the LUT as one step labelled `label`: a LUT chosen (or
    /// none), its input or its strength.
    pub fn set_lut(&mut self, lut: LutAdjustments, label: &str) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_lut(lut, label)
        })
    }

    pub(crate) fn set_film(
        &mut self,
        film: Option<develop_settings::film::FilmLook>,
        label: &str,
    ) -> Change {
        self.record(|document| document.set_film(film, label))
    }

    /// Live, unrecorded film recipe from a Film slider still being
    /// dragged; [`Self::set_film`] records the value it ends on.
    pub(crate) fn preview_film(
        &mut self,
        film: Option<develop_settings::film::FilmLook>,
    ) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.document.live().clone();
        self.drop_preset_preview();
        self.document.preview_film(film);
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    pub(crate) fn preview_film_stock(&mut self, film: develop_settings::film::FilmLook) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.document.live().clone();
        self.document.cancel_preview();
        self.document.preview_film(Some(film));
        self.white_balance_preview = false;
        self.look_preview = self
            .document
            .has_uncommitted_preview()
            .then_some(LookPreview::Film);
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    pub(crate) fn previewing_film_stock(&self) -> bool {
        self.look_preview == Some(LookPreview::Film)
    }

    pub(crate) fn end_film_stock_preview(&mut self) -> Change {
        if self.previewing_film_stock() && self.drop_preset_preview() {
            Change::Preview
        } else {
            Change::None
        }
    }

    pub(crate) fn panel_film(&self) -> Option<&develop_settings::film::FilmLook> {
        let settings = if self.previewing_film_stock() {
            self.document.committed()
        } else {
            self.document.live()
        };
        settings.adjustments.film.as_ref()
    }

    /// The camera profile (#254); default for none.
    pub fn profile(&self) -> &develop_settings::ProfileAdjustments {
        &self.document.live().adjustments.profile
    }

    /// Chooses the camera profile, or none, as one step labelled `label`.
    pub fn set_profile(
        &mut self,
        profile: develop_settings::ProfileAdjustments,
        label: &str,
    ) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_profile(profile, label)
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

    /// Shows `values` as a custom white balance without recording it: the
    /// eyedropper's spot under the pointer while Option is held (#381). It
    /// starts from the committed settings, and any other edit drops it;
    /// [`Self::end_white_balance_preview`] ends it.
    pub fn preview_white_balance(&mut self, values: TemperatureTint) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.document.live().clone();
        self.drop_preset_preview();
        self.document.cancel_preview();
        self.document
            .preview_white_balance(WhiteBalanceAdjustments::custom(values));
        self.white_balance_preview = self.document.has_uncommitted_preview();
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    /// Ends a held white balance preview, back to the committed settings.
    pub fn end_white_balance_preview(&mut self) -> Change {
        if !std::mem::take(&mut self.white_balance_preview)
            || !self.document.has_uncommitted_preview()
        {
            return Change::None;
        }
        self.document.cancel_preview();
        Change::Preview
    }

    /// Whether the live preview is a held white balance (#381).
    pub const fn previewing_white_balance(&self) -> bool {
        self.white_balance_preview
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

    /// The live post-crop vignette's style (#197).
    pub fn vignette_style(&self) -> VignetteStyle {
        self.document.live().adjustments.effects.vignette_style
    }

    /// Sets the post-crop vignette's style as one step (#197).
    pub fn set_vignette_style(&mut self, style: VignetteStyle) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_vignette_style(style)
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

    /// The photo's Tone Curve (#248), live.
    pub fn tone_curve(&self) -> &ToneCurveAdjustments {
        &self.document.live().adjustments.tone_curve
    }

    /// Live, unrecorded Tone Curve from a drag on the curve (a point or a
    /// split), committed by [`Self::commit`].
    pub fn preview_tone_curve(
        &mut self,
        curve: ToneCurveAdjustments,
    ) -> Result<Change, SettingsError> {
        if self.edits_paused() {
            return Ok(self.refuse_import_edit());
        }
        let before = self.tone_curve().clone();
        let dropped = self.drop_preset_preview();
        self.document.preview_tone_curve(curve)?;
        Ok(if *self.tone_curve() == before && !dropped {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// Replaces the Tone Curve as one step labelled `label` (a point
    /// removed, a channel reset, a command).
    pub fn set_tone_curve(
        &mut self,
        curve: ToneCurveAdjustments,
        label: &str,
    ) -> Result<Change, SettingsError> {
        let mut result = Ok(false);
        let change = self.record(|document| {
            result = document.set_tone_curve(curve, label);
            matches!(result, Ok(true))
        });
        result.map(|_| change)
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.document.history().undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.document.history().redo_label()
    }

    /// Live, unrecorded input from a control that is still being dragged.
    pub fn preview(&mut self, id: &str, value: f32) -> Result<Change, SettingsError> {
        if self.edits_paused() {
            return Ok(self.refuse_import_edit());
        }
        let spec = lookup(id)?;
        let before = self.document.live().clone();
        self.drop_preset_preview();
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

    /// Live, unrecorded input to several controls at once: the Colour
    /// Mixer's target adjustment tool (#249) moving the bands under the
    /// pointer together. [`Self::commit`] records it as one step.
    pub fn preview_controls(&mut self, values: &[(&str, f32)]) -> Result<Change, SettingsError> {
        if self.edits_paused() {
            return Ok(self.refuse_import_edit());
        }
        let before = self.document.live().clone();
        self.drop_preset_preview();
        for (id, value) in values {
            self.document.preview(lookup(id)?, *value)?;
        }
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
        if self.edits_paused() {
            return Ok(self.refuse_import_edit());
        }
        let before = self.geometry();
        let dropped = self.drop_preset_preview();
        let stored = self.document.preview_geometry(geometry)?;
        Ok(if stored == before && !dropped {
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
        if self.edits_paused() {
            return Ok(self.refuse_import_edit());
        }
        let before = self.spots().to_vec();
        let dropped = self.drop_preset_preview();
        self.document.preview_spots(spots)?;
        Ok(if self.spots() == before.as_slice() && !dropped {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// The photo's masked local adjustments (#198), live.
    pub fn masks(&self) -> &[develop_settings::Mask] {
        &self.document.live().adjustments.masks
    }

    /// Live, unrecorded masks from the Masks tool (a drag or a slider),
    /// committed by [`Self::commit`].
    pub fn preview_masks(&mut self, masks: &[develop_settings::Mask]) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.masks().to_vec();
        let dropped = self.drop_preset_preview();
        self.document.preview_masks(masks);
        if self.masks() == before.as_slice() && !dropped {
            Change::None
        } else {
            Change::Preview
        }
    }

    /// Replaces the masks as one step labelled `label` (#198): a mask
    /// added, edited, reshaped or removed.
    pub fn set_masks(&mut self, masks: &[develop_settings::Mask], label: &str) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.set_masks(masks, label)
        })
    }

    /// Removes every mask as one step ("Reset Masks", #198).
    pub fn reset_masks(&mut self) -> Change {
        self.record(|document| {
            document.cancel_preview();
            document.reset_section(Section::Masks)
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
        if self.edits_paused() {
            self.refuse_import_edit();
            return;
        }
        self.drop_preset_preview();
        self.document.preview_guides(guides);
    }

    /// Commits the live preview (the crop tool's result) as one step.
    pub fn commit(&mut self, label: &str) -> Change {
        self.record(|document| document.commit(label))
    }

    /// Drops the live preview, back to the committed settings.
    pub fn cancel_preview(&mut self) -> Change {
        self.look_preview = None;
        self.white_balance_preview = false;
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

    /// Applies `preset` at `amount` percent (#188) as one step. Returns the
    /// application, whose Amount can change while it is the latest step,
    /// or `None` when the preset would not change the photo.
    pub fn apply_preset(
        &mut self,
        preset: &Preset,
        amount: f32,
    ) -> (Change, Option<PresetApplication>) {
        let resolve = self.white_balance_resolver();
        let mut application = None;
        let change = self.record(|document| {
            application = PresetApplication::apply(document, preset, amount, &resolve);
            application
                .as_ref()
                .is_some_and(|application| application.step().is_some())
        });
        (
            change,
            if self.write_refused {
                None
            } else {
                application
            },
        )
    }

    /// Shows `preset` applied in full as the live preview, recording
    /// nothing (#188): a preset under the pointer or the keys. Any other
    /// edit drops it; [`Self::end_preset_preview`] ends it.
    pub fn preview_preset(&mut self, preset: &Preset) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let before = self.document.live().clone();
        let adjustments = preset.apply_to(&self.document.committed().adjustments);
        self.document.preview_adjustments(adjustments);
        self.white_balance_preview = false;
        self.look_preview = self
            .document
            .has_uncommitted_preview()
            .then_some(LookPreview::Preset);
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    /// Shows `application` at `amount` percent as the live preview (an
    /// Amount drag, #188); `develop.preset.amount` commits it.
    pub fn preview_preset_amount(
        &mut self,
        application: &PresetApplication,
        amount: f32,
    ) -> Change {
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        let resolve = self.white_balance_resolver();
        let before = self.document.live().clone();
        if !application.preview_amount(&mut self.document, amount, &resolve) {
            return Change::None;
        }
        self.white_balance_preview = false;
        self.look_preview = self
            .document
            .has_uncommitted_preview()
            .then_some(LookPreview::Preset);
        if *self.document.live() == before {
            Change::None
        } else {
            Change::Preview
        }
    }

    /// Whether the live preview is a preset's (#188) or a LUT's (#368).
    pub const fn previewing_preset(&self) -> bool {
        matches!(
            self.look_preview,
            Some(LookPreview::Preset | LookPreview::Lut)
        )
    }

    /// Ends a preset's preview, back to the committed settings; any other
    /// preview stays.
    pub fn end_preset_preview(&mut self) -> Change {
        if !self.previewing_film_stock() && self.drop_preset_preview() {
            Change::Preview
        } else {
            Change::None
        }
    }

    /// Drops a look preview, or a held white balance preview (#381),
    /// before another edit, so that edit never commits it; whether there
    /// was one.
    fn drop_preset_preview(&mut self) -> bool {
        let preset = self.look_preview.take().is_some();
        let white_balance = std::mem::take(&mut self.white_balance_preview);
        if !preset && !white_balance {
            return false;
        }
        let had = self.document.has_uncommitted_preview();
        self.document.cancel_preview();
        had
    }

    /// Sets the Amount of `application`, the open photo's latest step,
    /// by rescaling that step (#188).
    pub fn set_preset_amount(
        &mut self,
        application: &mut PresetApplication,
        amount: f32,
    ) -> Result<Change, NotLatest> {
        let before = application.clone();
        let resolve = self.white_balance_resolver();
        let mut result = Ok(false);
        let change = self.record(|document| {
            result = application.set_amount(document, amount, &resolve);
            result == Ok(true)
        });
        if self.write_refused {
            *application = before;
        }
        result.map(|_| change)
    }

    /// Resolves a white balance on the open photo, for a preset's Amount:
    /// As Shot and Auto are the photo's own, once its RAW is open.
    fn white_balance_resolver(
        &self,
    ) -> impl Fn(&WhiteBalanceAdjustments) -> Option<TemperatureTint> + use<> {
        let photo = self.photo_white_balance;
        move |white_balance| {
            presets::resolve_white_balance(
                white_balance,
                photo.map(|photo| photo.as_shot),
                photo.and_then(|photo| photo.auto),
            )
        }
    }

    pub fn toggle_section(&mut self, switch: develop_settings::SectionSwitch) -> Change {
        self.record(|document| document.toggle_section(switch))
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
        self.write_refused = false;
        if self.edits_paused() {
            return self.refuse_import_edit();
        }
        // The worker can take the write lock between the gate check and
        // save. A refused save must not leave a committed-looking edit.
        let before = self.document.clone();
        let had_preview = self.document.has_uncommitted_preview();
        self.drop_preset_preview();
        if !action(&mut self.document) {
            return if had_preview && !self.document.has_uncommitted_preview() {
                Change::Preview
            } else {
                Change::None
            };
        }
        if let Some((catalog, version)) = self.store.as_mut() {
            match catalog.save_version(&version.id, &self.document) {
                Ok(()) => {
                    self.warning = None;
                }
                Err(error) if error.is_write_busy() => {
                    self.document = before;
                    let change = self.refuse_import_edit();
                    self.warning = Some(format!("This change was not applied: {error}"));
                    return change;
                }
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

pub(crate) fn sync_process_and_history(app: &crate::AppWindow, edits: &EditController) {
    app.set_process_version(process_number(edits.process_version()));
    crate::info_overlay::set_process(app, edits.photo_id(), edits.process_version().number());
    app.set_latest_process(process_number(develop_settings::ProcessVersion::LATEST));
    let history = edits.document().history();
    app.set_can_undo(history.can_undo());
    app.set_can_redo(history.can_redo());
    app.set_undo_label(menu_label("Undo", edits.undo_label()).into());
    app.set_redo_label(menu_label("Redo", edits.redo_label()).into());
    app.set_edit_warning(edits.warning().unwrap_or_default().into());
}

fn process_number(process: develop_settings::ProcessVersion) -> i32 {
    i32::try_from(process.number()).unwrap_or(i32::MAX)
}

fn menu_label(verb: &str, step: Option<&str>) -> String {
    match step {
        Some(step) => format!("{verb} {step}"),
        None => verb.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::{ControlId, DevelopSettings};
    use raw_loader::{AsShotDynamicRange, DynamicRangeMode};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    const EXPOSURE: &str = ControlId::EXPOSURE.as_str();
    const TEMPERATURE: &str = ControlId::TEMPERATURE.as_str();
    const TINT: &str = ControlId::TINT.as_str();

    fn view<'a>(views: &'a [ControlView], id: &str) -> &'a ControlView {
        views.iter().find(|view| view.id == id).expect("control")
    }

    /// Profile corrections are available when the photo's process applies
    /// one of its file's profiles: distortion from process 7, lateral
    /// chromatic aberration from process 12 (#167).
    #[test]
    fn lens_profile_corrections_follow_the_profiles_and_the_process() {
        let profiles = |distortion, chromatic| {
            Some(LensProfiles {
                distortion,
                chromatic,
            })
        };
        let reason = |profiles, process| lens_profile_unavailable(profiles, process);
        assert!(reason(None, ProcessVersion::LATEST).is_some_and(|text| text.contains("opening")));
        for process in ProcessVersion::ALL {
            let number = process.number();
            assert!(
                reason(profiles(false, false), process)
                    .is_some_and(|text| text.contains("no lens profile"))
            );
            assert_eq!(
                reason(profiles(true, false), process).is_none(),
                number >= 7,
                "{process:?}"
            );
            assert_eq!(
                reason(profiles(true, true), process).is_none(),
                number >= 7,
                "{process:?}"
            );
            let only_chromatic = reason(profiles(false, true), process);
            assert_eq!(only_chromatic.is_none(), number >= 12, "{process:?}");
            assert!(only_chromatic.is_none_or(|text| text.contains("process 12")));
        }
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
                ("presets", "Presets"),
                ("luts", "LUTs"),
                ("white_balance", "White Balance"),
                ("light", "Light"),
                ("color", "Colour"),
                ("black_white", "Black & White"),
                ("sharpening", "Sharpening"),
                ("presence", "Presence"),
                ("noise_reduction", "Noise Reduction"),
                ("transform", "Transform"),
                ("lens", "Lens"),
                ("effects", "Effects"),
                ("tone_curve", "Tone Curve"),
                ("color_grading", "Colour Grading"),
                ("calibration", "Calibration"),
                ("profile", "Profile"),
                ("film", "Film"),
                // The disclosures (#172, #189): no heading rows.
                ("presence_detail", "Presence Detail"),
                ("lens_vignetting", "Lens Vignetting"),
                ("lens_defringe", "Lens Defringe"),
                ("effects_detail", "Effects Detail"),
                ("effects_grain", "Effects Grain"),
                ("color_mixer", "Colour Mixer"),
            ]
        );
        let views = Workspace::new().open().controls();
        // The LUT's strength sits in the LUTs section, near the top (#437).
        let strength = view(&views, ControlId::LUT_STRENGTH.as_str());
        assert_eq!(headings[strength.heading].id, LUTS_HEADING);
        let views: Vec<_> = views
            .iter()
            .filter(|view| view.id != ControlId::LUT_STRENGTH.as_str())
            .collect();
        let indexes: Vec<usize> = views.iter().map(|view| view.heading).collect();
        assert!(indexes.is_sorted(), "{indexes:?}");
        for view in &views {
            assert_eq!(headings[view.heading].label, view.section, "{}", view.id);
        }
        assert_eq!(
            headings[views
                .iter()
                .find(|view| view.id == EXPOSURE)
                .expect("exposure")
                .heading]
                .id,
            "light"
        );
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
        // Calibration's Shadows group does not rename Light's Shadows.
        assert_eq!(view(&views, "light.shadows").short_label, "Shadows");
        assert_eq!(view(&views, "calibration.shadows_tint").short_label, "Tint");
        assert!(!texture.disclosure_edited);
        assert!(views.iter().all(|view| !view.hidden));
        assert_eq!(view(&views, EXPOSURE).hosts_disclosure, None);
        controller
            .document
            .preview(develop_settings::control(SIZE).expect("size"), 80.0)
            .expect("preview");
        assert!(view(&controller.controls(), TEXTURE).disclosure_edited);

        // Before process 17 the Noise Reduction heading (#321) needs a
        // newer process, so it offers the update rather than a sub-control.
        for (process, offered) in [
            (ProcessVersion::V8, None::<&str>),
            (ProcessVersion::V7, None),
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

    /// Lens ▸ Vignetting Correction's six controls sit under its group's
    /// sub-heading, which opens them (#204), and the post-crop vignette's
    /// shape under the Detail on its group's sub-heading (#189), named for
    /// themselves; the closed Vignetting Correction says what it is set
    /// to. Before process 10 the lens rows are disabled and the first
    /// offers the update, while the vignette, like the LUT, applies to
    /// every process.
    #[test]
    fn vignetting_controls_sit_under_their_disclosures() {
        let headings = panel_headings();
        let place = |id: &str| headings.iter().position(|heading| heading.id == id);
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let views = controller.controls();
        for (id, disclosure, short, preview) in [
            ("lens.vignetting", LENS_VIGNETTING, "Amount", "falloff"),
            (
                "lens.vignetting_midpoint",
                LENS_VIGNETTING,
                "Midpoint",
                "falloff",
            ),
            (
                "lens.vignetting_hardness",
                LENS_VIGNETTING,
                "Hardness",
                "falloff",
            ),
            (
                "lens.vignetting_roundness",
                LENS_VIGNETTING,
                "Roundness",
                "falloff",
            ),
            ("lens.vignetting_x", LENS_VIGNETTING, "Centre X", "falloff"),
            ("lens.vignetting_y", LENS_VIGNETTING, "Centre Y", "falloff"),
            (
                "effects.vignette_midpoint",
                EFFECTS_DETAIL,
                "Midpoint",
                "vignette",
            ),
            (
                "effects.vignette_roundness",
                EFFECTS_DETAIL,
                "Roundness",
                "vignette",
            ),
            (
                "effects.vignette_feather",
                EFFECTS_DETAIL,
                "Feather",
                "vignette",
            ),
            (
                "effects.vignette_highlights",
                EFFECTS_DETAIL,
                "Highlights",
                "",
            ),
        ] {
            let sub = view(&views, id);
            assert_eq!(
                (sub.disclosure, sub.short_label, sub.preview),
                (place(disclosure), short, preview),
                "{id}"
            );
            assert!(sub.enabled && !sub.hidden, "{id}");
            assert!(sub.compact, "{id}");
        }
        // Post-Crop Vignette's Amount reads beneath its sub-heading in the
        // smaller size, as Grain's rows do (#379); a section's own row
        // does not.
        for (id, compact) in [
            (ControlId::VIGNETTE, true),
            (ControlId::GRAIN_AMOUNT, true),
            (ControlId::DISTORTION, false),
        ] {
            assert_eq!(view(&views, id.as_str()).compact, compact, "{id:?}");
        }
        // No control sits in the Lens heading's row (#204).
        let distortion = view(&views, ControlId::DISTORTION.as_str());
        assert_eq!(
            (
                distortion.hosts_disclosure,
                distortion.group_title,
                distortion.short_label
            ),
            (None, "", "Distortion")
        );
        let correction = view(&views, ControlId::LENS_VIGNETTING.as_str());
        assert_eq!(
            (
                correction.group_title,
                correction.group_opens,
                correction.group_opens_id,
                correction.hosts_disclosure
            ),
            (
                "Vignetting Correction",
                place(LENS_VIGNETTING),
                LENS_VIGNETTING,
                None
            )
        );
        assert!(correction.group_description.contains("uncropped"));
        assert_eq!(
            (correction.group_summary.as_str(), correction.group_edited),
            ("", false)
        );
        let vignette = view(&views, ControlId::VIGNETTE.as_str());
        assert_eq!(
            (
                vignette.disclosure,
                vignette.hosts_disclosure,
                vignette.disclosure_on_heading,
                vignette.short_label
            ),
            (None, place(EFFECTS_DETAIL), false, "Amount")
        );
        assert_eq!(
            (vignette.group_title, vignette.group_opens, vignette.label),
            ("Post-Crop Vignette", None, "Post-Crop Vignette")
        );
        assert!(vignette.group_description.contains("crop"));
        assert_eq!(vignette.preview, "vignette");
        assert_eq!(headings[vignette.heading].id, "effects");
        assert_eq!(controller.lens_summary(), "");
        controller
            .document
            .preview(control("lens.vignetting_x").expect("x"), 20.0)
            .expect("preview");
        let correction = view(&controller.controls(), ControlId::LENS_VIGNETTING.as_str()).clone();
        assert_eq!(
            (correction.group_summary.as_str(), correction.group_edited),
            ("", true),
            "a changed centre lights the closed group without a value"
        );
        controller
            .document
            .preview(control("lens.vignetting").expect("amount"), 150.0)
            .expect("preview");
        controller
            .document
            .preview(control("geometry.distortion").expect("distortion"), -12.0)
            .expect("preview");
        let correction = view(&controller.controls(), ControlId::LENS_VIGNETTING.as_str()).clone();
        assert_eq!(correction.group_summary, correction.display);
        assert_eq!(
            controller.lens_summary(),
            format!(
                "Distortion {} · Vignetting {}",
                view(&controller.controls(), ControlId::DISTORTION.as_str()).display,
                correction.display
            )
        );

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
            // The Noise Reduction heading (process 17, #321) offers it.
            assert!(!view.offers_update, "{}", view.id);
        }
        assert_eq!(
            view(&views, ControlId::LENS_VIGNETTING.as_str()).group_summary,
            "Needs process 10"
        );
        assert!(
            views
                .iter()
                .filter(|view| view.id.starts_with("effects."))
                .all(|view| view.enabled)
        );
    }

    /// Effects ▸ Grain's three controls (#265) sit under its group's
    /// sub-heading, which opens them, named for themselves and previewing
    /// nothing with Option; closed, the group says its Amount, and the
    /// collapsed Effects heading names the grain beside the vignette.
    #[test]
    fn grain_controls_sit_under_their_group() {
        let headings = panel_headings();
        let place = |id: &str| headings.iter().position(|heading| heading.id == id);
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let views = controller.controls();
        for (id, short) in [
            ("effects.grain_amount", "Amount"),
            ("effects.grain_size", "Size"),
            ("effects.grain_roughness", "Roughness"),
        ] {
            let sub = view(&views, id);
            assert_eq!(
                (sub.disclosure, sub.short_label, sub.preview),
                (place(EFFECTS_GRAIN), short, ""),
                "{id}"
            );
            assert!(sub.enabled && !sub.hidden, "{id}");
            assert_eq!(headings[sub.heading].id, "effects", "{id}");
        }
        let group = view(&views, ControlId::GRAIN_AMOUNT.as_str());
        assert_eq!(
            (group.group_title, group.group_opens, group.group_opens_id),
            ("Grain", place(EFFECTS_GRAIN), EFFECTS_GRAIN)
        );
        assert!(group.group_description.contains("Roughness"));
        assert_eq!(
            (group.group_summary.as_str(), group.group_edited),
            ("", false)
        );
        assert!(crate::layout::COLLAPSED_BY_DEFAULT.contains(&EFFECTS_GRAIN));
        assert_eq!(controller.effects_summary(), "");

        let set = |controller: &mut EditController, id: &str, value: f32| {
            controller
                .document
                .preview(control(id).expect(id), value)
                .expect("preview");
        };
        set(&mut controller, "effects.grain_size", 60.0);
        let group = view(&controller.controls(), ControlId::GRAIN_AMOUNT.as_str()).clone();
        assert_eq!(
            (group.group_summary.as_str(), group.group_edited),
            ("", true),
            "a changed size lights the closed group without a value"
        );
        assert_eq!(
            controller.effects_summary(),
            "",
            "no grain without an amount"
        );
        set(&mut controller, "effects.grain_amount", 35.0);
        set(&mut controller, "effects.vignette", -30.0);
        let group = view(&controller.controls(), ControlId::GRAIN_AMOUNT.as_str()).clone();
        assert_eq!(group.group_summary, "35");
        assert_eq!(
            controller.effects_summary(),
            "Post-Crop Vignette -30 · Grain 35"
        );
        // The vignette's Detail stays the vignette's.
        let vignette = view(&controller.controls(), ControlId::VIGNETTE.as_str()).clone();
        assert!(!vignette.disclosure_edited);
        assert!(controller.summary().contains("Grain Amount 35"));
    }

    /// Lens ▸ Defringe's six controls (#173) sit under its group's
    /// sub-heading, which opens them, named for themselves; closed, the
    /// group names its non-zero amounts, and so does the collapsed Lens
    /// heading. Before process 6 they are disabled and the group says so.
    #[test]
    fn defringe_controls_sit_under_their_group() {
        let headings = panel_headings();
        let place = |id: &str| headings.iter().position(|heading| heading.id == id);
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let views = controller.controls();
        for (id, short) in [
            ("lens.defringe_purple_amount", "Purple"),
            ("lens.defringe_purple_hue_min", "Hue Min"),
            ("lens.defringe_purple_hue_max", "Hue Max"),
            ("lens.defringe_green_amount", "Green"),
            ("lens.defringe_green_hue_min", "Hue Min"),
            ("lens.defringe_green_hue_max", "Hue Max"),
        ] {
            let sub = view(&views, id);
            assert_eq!(
                (sub.disclosure, sub.short_label, sub.preview),
                (place(LENS_DEFRINGE), short, ""),
                "{id}"
            );
            assert!(sub.enabled && !sub.hidden, "{id}");
            assert_eq!(headings[sub.heading].id, "lens", "{id}");
        }
        let group = view(&views, ControlId::DEFRINGE_PURPLE_AMOUNT.as_str());
        assert_eq!(
            (group.group_title, group.group_opens, group.group_opens_id),
            ("Defringe", place(LENS_DEFRINGE), LENS_DEFRINGE)
        );
        assert!(group.group_description.contains("axial"));
        assert_eq!(
            (group.group_summary.as_str(), group.group_edited),
            ("", false)
        );
        assert_eq!(controller.lens_summary(), "");

        let set = |controller: &mut EditController, id: &str, value: f32| {
            controller
                .document
                .preview(control(id).expect(id), value)
                .expect("preview");
        };
        set(&mut controller, "lens.defringe_green_hue_max", 170.0);
        let group = view(
            &controller.controls(),
            ControlId::DEFRINGE_PURPLE_AMOUNT.as_str(),
        )
        .clone();
        assert_eq!(
            (group.group_summary.as_str(), group.group_edited),
            ("", true),
            "a changed range lights the closed group, with no amount to name"
        );
        set(&mut controller, "lens.defringe_purple_amount", 5.0);
        set(&mut controller, "lens.defringe_green_amount", 2.0);
        let group = view(
            &controller.controls(),
            ControlId::DEFRINGE_PURPLE_AMOUNT.as_str(),
        )
        .clone();
        assert_eq!(group.group_summary, "Purple 5, Green 2 (hue)");
        assert_eq!(
            controller.lens_summary(),
            "Defringe Purple 5, Green 2 (hue)"
        );
        assert!(
            controller
                .edit_parameters()
                .expect("parameters")
                .defringe
                .is_active()
        );

        controller.document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V5,
                ..DevelopSettings::default()
            },
            develop_settings::EditHistory::default(),
        );
        let views = controller.controls();
        for view in views
            .iter()
            .filter(|view| view.id.starts_with("lens.defringe"))
        {
            assert!(!view.enabled, "{}", view.id);
            assert_eq!(view.needs_process, Some(6), "{}", view.id);
        }
        assert_eq!(
            view(&views, ControlId::DEFRINGE_PURPLE_AMOUNT.as_str()).group_summary,
            "Needs process 6"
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
    fn direct_develop_edits_during_import_are_noops_and_keep_accepted_edits() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        controller.set_catalog_writing(std::sync::Arc::clone(&gate));
        controller.preview(EXPOSURE, 0.5).unwrap();
        controller.release(EXPOSURE).unwrap();
        let accepted = controller.document().clone();
        // A drag begins before the worker takes the lock, but has not
        // been accepted (released and saved) yet.
        controller.preview(EXPOSURE, 1.0).unwrap();
        let path = workspace.0.join("nested/catalog.sqlite3");
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut library = catalog_sqlite::Library::open(&path).unwrap();
            let mut checkpoints = 0;
            library
                .import_lightroom_observed(
                    &catalog_sqlite::LightroomImport {
                        catalog_path: path.with_extension("lrcat"),
                        policy: "fill-empty".into(),
                        summary_json: "{}".into(),
                        ..Default::default()
                    },
                    &catalog_sqlite::LightroomTree::default(),
                    &[],
                    |_, _| unreachable!(),
                    |_| {
                        checkpoints += 1;
                        if checkpoints == 2 {
                            entered.send(()).unwrap();
                            released
                                .recv_timeout(std::time::Duration::from_secs(30))
                                .unwrap();
                        }
                        Ok(())
                    },
                )
                .unwrap();
        });
        waiting
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        gate.store(true, Ordering::Release);
        catalog_sqlite::fail_fast_during_long_writes(&workspace.0.join("nested/catalog.sqlite3"));
        // Opening an existing photo in Develop must still load its settings.
        assert!(workspace.open().is_persistent());
        let started = std::time::Instant::now();
        controller.release(EXPOSURE).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(
            controller.document(),
            &accepted,
            "crossing drag is not accepted"
        );
        controller.preview(EXPOSURE, 2.0).unwrap();
        controller.rotate(true);
        assert_eq!(controller.document(), &accepted, "direct edits are no-ops");
        assert!(
            controller
                .warning()
                .unwrap()
                .contains(catalog_sqlite::LONG_WRITE_BUSY)
        );
        drop(controller);
        let mut controller = workspace.open();
        assert_eq!(
            controller.document(),
            &accepted,
            "navigation/reopen loses no accepted edit"
        );
        // Simulate the race where a direct callback passed its gate check
        // just before the worker acquired the lock: SQLite still refuses
        // the save and the controller must restore its document/history.
        controller.preview(EXPOSURE, 3.0).unwrap();
        controller.release(EXPOSURE).unwrap();
        assert_eq!(
            controller.document(),
            &accepted,
            "busy save rolls back in memory"
        );
        assert!(
            controller
                .warning()
                .unwrap()
                .contains(catalog_sqlite::LONG_WRITE_BUSY)
        );
        release.send(()).unwrap();
        thread.join().unwrap();
        assert_eq!(workspace.open().document(), &accepted);
        controller.preview(EXPOSURE, 2.0).unwrap();
        controller.release(EXPOSURE).unwrap();
        assert!(controller.warning().is_none());
        let saved = workspace.open();
        assert_eq!(exposure(&saved), 2.0);
        assert_eq!(
            saved.document().history().len(),
            2,
            "only accepted edits persisted"
        );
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

    /// A held eyedropper preview (#381) shows without a step, ends back on
    /// the edit, and is never committed by another control's edit.
    #[test]
    fn a_held_white_balance_preview_records_nothing_and_no_other_edit_keeps_it() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let committed = controller.document().committed().adjustments.white_balance;
        let values = TemperatureTint::new(3200.0, 12.0);
        assert_eq!(controller.preview_white_balance(values), Change::Preview);
        assert!(controller.previewing_white_balance());
        let live = controller.document().live().adjustments.white_balance;
        assert_eq!(live, WhiteBalanceAdjustments::custom(values));
        assert_eq!(controller.end_white_balance_preview(), Change::Preview);
        assert!(!controller.previewing_white_balance());
        assert_eq!(
            controller.document().live().adjustments.white_balance,
            committed
        );
        assert!(controller.document().history().is_empty());

        controller.preview_white_balance(values);
        controller.preview(EXPOSURE, 1.0).expect("preview");
        controller.release(EXPOSURE).expect("release");
        assert!(!controller.previewing_white_balance());
        let adjustments = &controller.document().committed().adjustments;
        assert_eq!(adjustments.white_balance, committed, "only the exposure");
        assert_eq!(adjustments.light.exposure_ev, 1.0);
        assert_eq!(controller.document().history().len(), 1);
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
        assert_eq!(controller.summary(), "", "an unedited photo has no summary");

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
