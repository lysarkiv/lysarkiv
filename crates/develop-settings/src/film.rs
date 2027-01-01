//! A film look (#478, part of #336): the edit model of film simulation.
//!
//! A [`FilmLook`] names the film data it renders with by content: the
//! stock, the paper (or none, for a scanned negative or slide), the
//! spectral table and the stock's presets, each by the SHA-256 the film
//! store gives it, with a name to show. It also records the film model it
//! was made with ([`FilmModel`]) and every Film setting. Nothing in it
//! refers to a pack, a version of a pack or a file path, so a newer pack
//! or a newer build never changes how an existing photo looks: the photo
//! keeps rendering with the data it names, or, when that data is gone,
//! renders without the film stage and says what is missing.
//!
//! This crate does not render film and does not depend on `film-model`
//! (GPL-3.0-only, behind the app's `film` feature). A build that can
//! render film installs a [`FilmStage`] ([`install_stage`]); without one,
//! every film look is [`FilmStatus::NotAvailable`]. Either way the
//! settings are kept untouched.
//!
//! Lightroom has no film simulation, so a film look has no Lightroom or
//! XMP form: anything that writes develop settings for Lightroom leaves
//! it out and says so. Image exports bake it in.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::SettingsError;

/// One file (or set of files) of film data, pinned by content.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FilmData {
    /// Lower-case hex SHA-256, as the film store (#481) gives it.
    pub sha256: String,
    /// The name shown for it, such as "Kodak Portra 400". Kept so a photo
    /// can say what it needs when the data is not installed.
    pub name: String,
}

impl FilmData {
    /// The longest name kept.
    pub const MAX_NAME_CHARS: usize = 256;

    pub fn new(sha256: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            sha256: sha256.into(),
            name: name.into(),
        }
    }

    fn sanitized(mut self, field: &str) -> Result<Self, SettingsError> {
        self.sha256.make_ascii_lowercase();
        if !crate::luts::is_valid_id(&self.sha256) {
            return Err(SettingsError::Malformed(format!(
                "adjustments.film.{field}.sha256 must be a 64-digit hex SHA-256"
            )));
        }
        if self.name.chars().count() > Self::MAX_NAME_CHARS {
            self.name = self.name.chars().take(Self::MAX_NAME_CHARS).collect();
        }
        Ok(self)
    }

    fn shown_name(&self) -> String {
        if self.name.trim().is_empty() {
            format!("film data {}", &self.sha256[..12])
        } else {
            self.name.clone()
        }
    }
}

/// The film model a look was made with: the spektrafilm commit our port
/// matches and the `film-model` crate's version. A build renders a look
/// only with the model it names ([`FilmStage::renders`]).
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct FilmModel {
    pub spektrafilm: String,
    pub version: String,
}

impl FilmModel {
    /// The model of `crates/film-model` today. When the port's output
    /// changes, the crate's version changes and this with it; older looks
    /// keep naming the model they were made with.
    pub const CURRENT_SPEKTRAFILM: &str = "28bf883";
    pub const CURRENT_VERSION: &str = "0.1.0";
    /// The longest commit or version kept.
    const MAX_CHARS: usize = 64;

    pub fn current() -> Self {
        Self {
            spektrafilm: Self::CURRENT_SPEKTRAFILM.to_owned(),
            version: Self::CURRENT_VERSION.to_owned(),
        }
    }

    fn sanitized(self) -> Result<Self, SettingsError> {
        let fine = |text: &str| {
            !text.is_empty()
                && text.len() <= Self::MAX_CHARS
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-+_".contains(&byte))
        };
        if fine(&self.spektrafilm) && fine(&self.version) {
            Ok(self)
        } else {
            Err(SettingsError::Malformed(
                "adjustments.film.model needs a spektrafilm commit and a version".to_owned(),
            ))
        }
    }
}

impl std::fmt::Display for FilmModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "spektrafilm {}, film-model {}",
            self.spektrafilm, self.version
        )
    }
}

/// Measured grades for Ilford Multigrade FB Classic under the TH-KG3 enlarger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrintGrade {
    #[serde(rename = "00")]
    DoubleZero,
    #[serde(rename = "0")]
    Zero,
    #[serde(rename = "1")]
    One,
    #[serde(rename = "2")]
    Two,
    #[serde(rename = "3")]
    Three,
    #[serde(rename = "4")]
    Four,
    #[serde(rename = "5")]
    Five,
}

impl PrintGrade {
    pub const ALL: [Self; 7] = [
        Self::DoubleZero,
        Self::Zero,
        Self::One,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::DoubleZero => "00",
            Self::Zero => "0",
            Self::One => "1",
            Self::Two => "2",
            Self::Three => "3",
            Self::Four => "4",
            Self::Five => "5",
        }
    }

    /// Absolute cyan, magenta and yellow enlarger filters, not shifts.
    pub const fn filters(self) -> [f32; 3] {
        match self {
            Self::DoubleZero => [0.0, 0.0, 110.0],
            Self::Zero => [0.0, 0.0, 68.0],
            Self::One => [0.0, 0.0, 25.0],
            Self::Two => [0.0, 11.0, 0.0],
            Self::Three => [0.0, 40.0, 0.0],
            Self::Four => [0.0, 114.0, 0.0],
            Self::Five => [0.0, 229.0, 0.0],
        }
    }

    /// Print exposure, in stops, that keeps mid grey at its grade 2 density.
    /// It is applied with the grade's filters and never added to the Print
    /// exposure setting, so that setting stays put when the grade changes.
    pub const fn print_exposure_offset_ev(self) -> f32 {
        match self {
            Self::DoubleZero => -1.05,
            Self::Zero => -0.61,
            Self::One => -0.21,
            Self::Two => 0.0,
            Self::Three => 0.13,
            Self::Four => 0.17,
            Self::Five => 0.17,
        }
    }
}

/// A film look: which film data, which model and every Film setting.
///
/// The settings are in the units the Film panel (#481) shows. Each is
/// clamped to its range on load ([`Self::RANGES`]); the defaults are the
/// stock as its data describes it. Defaults are not written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilmLook {
    /// Bypass the look without forgetting its settings. Existing looks are on.
    #[serde(default = "enabled", skip_serializing_if = "enabled_ref")]
    pub enabled: bool,
    pub model: FilmModel,
    /// The film stock's profile.
    pub stock: FilmData,
    /// The paper (or print film) the negative is printed on; `None` for
    /// the film itself scanned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<FilmData>,
    /// The spectral table that turns the photo's colours into spectra, by
    /// the SHA-256 of its `.npy` file.
    pub table: FilmData,
    /// The stock's presets from its pack (couplers, grain, neutral print
    /// filters and the enlarger's curves), as one set; `None` for
    /// spektrafilm's defaults (a profile added from a file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets: Option<FilmData>,
    /// The enlarger's neutral C, M, Y filters (Kodak CC units) the look
    /// prints with, as the film store found or solved them for this
    /// stock, paper and table. `None` with no paper, or until the store
    /// fills them in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neutral_filters: Option<[f32; 3]>,
    /// Overrides neutral filters and manual shifts on the calibrated paper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_grade: Option<PrintGrade>,
    /// Camera exposure, stops.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub exposure_ev: f32,
    /// Print exposure, stops from the stock's usual print exposure.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub print_exposure_ev: f32,
    /// The enlarger's yellow filter, Kodak CC units from neutral.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub filtration_y: f32,
    /// The enlarger's magenta filter, Kodak CC units from neutral.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub filtration_m: f32,
    /// DIR couplers, percent of the stock's own.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub couplers: f32,
    /// Halation, percent of the stock's own.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub halation: f32,
    /// Camera diffusion filter strength, `0` (off) to `100` (grade 1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub diffusion: f32,
    /// Grain, percent of the stock's own; 0 is no grain.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub grain_amount: f32,
    /// Grain size, percent of the stock's own.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub grain_size: f32,
    /// Development time in the stock profile's own units (minutes in
    /// spektrafilm's data); `None` for the stock's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development_time: Option<f32>,
    /// A scanned slide is brightened as a slide scanner does
    /// (`film_model::Scanner::SLIDE_VIEW_GAIN`), so its highlights keep
    /// their colour. New looks have it on; looks saved before it existed
    /// load with it off and render as they did. Negatives and prints
    /// ignore it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub slide_view_gain: bool,
    /// A colour slide film develops with grey-referenced couplers
    /// (`film_model::Look::develop_grey_referenced`): each layer holds back
    /// the others by how far their exposures differ, so greys stay on the
    /// published curves, with a strength that follows the film's dyes. New
    /// looks have it on; looks saved before it existed load with it off and
    /// render as they did. Negatives, black and white and colour infrared
    /// films ignore it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub grey_referenced_couplers: bool,
}

fn hundred() -> f32 {
    100.0
}

fn enabled() -> bool {
    true
}

fn enabled_ref(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_hundred(value: &f32) -> bool {
    *value == 100.0
}

/// A Film setting's range: `(name, minimum, maximum)`.
type Range = (&'static str, f32, f32);

impl FilmLook {
    /// Every numeric setting's range. Widening one later needs a schema
    /// step (older builds would clamp the new values), so they are wide.
    pub const RANGES: [Range; 9] = [
        ("exposure_ev", -5.0, 5.0),
        ("print_exposure_ev", -3.0, 3.0),
        ("filtration_y", -100.0, 100.0),
        ("filtration_m", -100.0, 100.0),
        ("couplers", 0.0, 200.0),
        ("halation", 0.0, 200.0),
        ("diffusion", 0.0, 100.0),
        ("grain_amount", 0.0, 200.0),
        ("grain_size", 25.0, 400.0),
    ];
    /// The longest development time kept, in the profile's units.
    pub const MAX_DEVELOPMENT_TIME: f32 = 1000.0;
    /// The most a neutral filter can be, Kodak CC units.
    pub const MAX_NEUTRAL_FILTER: f32 = 400.0;

    /// `stock` printed on `paper` (or scanned) through `table`, at the
    /// stock's own settings, with the current model.
    pub fn new(stock: FilmData, paper: Option<FilmData>, table: FilmData) -> Self {
        Self {
            enabled: true,
            model: FilmModel::current(),
            stock,
            paper,
            table,
            presets: None,
            neutral_filters: None,
            print_grade: None,
            exposure_ev: 0.0,
            print_exposure_ev: 0.0,
            filtration_y: 0.0,
            filtration_m: 0.0,
            couplers: 100.0,
            halation: 100.0,
            diffusion: 0.0,
            grain_amount: 100.0,
            grain_size: 100.0,
            development_time: None,
            slide_view_gain: true,
            grey_referenced_couplers: true,
        }
    }

    /// The film data the look needs, in the order a message names them.
    pub fn data(&self) -> impl Iterator<Item = &FilmData> {
        std::iter::once(&self.stock)
            .chain(&self.paper)
            .chain(std::iter::once(&self.table))
            .chain(&self.presets)
    }

    fn values_mut(&mut self) -> [&mut f32; 9] {
        [
            &mut self.exposure_ev,
            &mut self.print_exposure_ev,
            &mut self.filtration_y,
            &mut self.filtration_m,
            &mut self.couplers,
            &mut self.halation,
            &mut self.diffusion,
            &mut self.grain_amount,
            &mut self.grain_size,
        ]
    }

    /// Checks a loaded look: hashes are SHA-256 (lower-cased), names
    /// bounded, the model named, the settings finite and clamped into
    /// range. A broken reference fails the document rather than being
    /// dropped, like a LUT's.
    pub fn sanitized(mut self) -> Result<Self, SettingsError> {
        self.model = self.model.sanitized()?;
        self.stock = self.stock.sanitized("stock")?;
        self.paper = self
            .paper
            .map(|paper| paper.sanitized("paper"))
            .transpose()?;
        self.table = self.table.sanitized("table")?;
        self.presets = self
            .presets
            .map(|presets| presets.sanitized("presets"))
            .transpose()?;
        if self.paper.is_none() {
            self.neutral_filters = None;
            self.print_grade = None;
        }
        let non_finite = || SettingsError::NonFiniteValue { control: "film" };
        if let Some(filters) = &mut self.neutral_filters {
            for value in filters {
                if !value.is_finite() {
                    return Err(non_finite());
                }
                *value = value.clamp(0.0, Self::MAX_NEUTRAL_FILTER);
            }
        }
        for (value, (_, minimum, maximum)) in self.values_mut().into_iter().zip(Self::RANGES) {
            if !value.is_finite() {
                return Err(non_finite());
            }
            *value = value.clamp(minimum, maximum);
        }
        if let Some(time) = self.development_time {
            if !time.is_finite() {
                return Err(non_finite());
            }
            self.development_time = (time > 0.0).then(|| time.min(Self::MAX_DEVELOPMENT_TIME));
        }
        Ok(self)
    }

    /// Whether this build can render the look now, using the installed
    /// [`FilmStage`].
    pub fn status(&self) -> FilmStatus {
        self.status_with(stage().as_deref())
    }

    /// [`Self::status`] with `stage` as the build's film stage.
    pub fn status_with(&self, stage: Option<&dyn FilmStage>) -> FilmStatus {
        if !self.enabled {
            return FilmStatus::Off;
        }
        let Some(stage) = stage else {
            return FilmStatus::NotAvailable;
        };
        if !stage.renders(&self.model) {
            return FilmStatus::OtherModel(self.model.clone());
        }
        let missing: Vec<FilmData> = self
            .data()
            .filter(|data| !stage.has(&data.sha256))
            .cloned()
            .collect();
        if missing.is_empty() {
            FilmStatus::Ready
        } else {
            FilmStatus::Missing(missing)
        }
    }
}

/// What a build can do with a film look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilmStatus {
    /// The photo keeps the recipe but bypasses the film stage.
    Off,
    /// It renders with the film stage.
    Ready,
    /// The build has no film stage (built without the `film` feature).
    NotAvailable,
    /// The look was made with a film model this build does not have.
    OtherModel(FilmModel),
    /// This film data is not installed.
    Missing(Vec<FilmData>),
}

impl FilmStatus {
    pub fn renders(&self) -> bool {
        *self == Self::Ready
    }

    /// A stable word for the render key while the look does not render.
    pub(crate) const fn key(&self) -> Option<&'static str> {
        match self {
            Self::Ready | Self::Off => None,
            Self::NotAvailable => Some("not_available"),
            Self::OtherModel(_) => Some("other_model"),
            Self::Missing(_) => Some("missing"),
        }
    }

    /// What to tell the user while the look does not render; `None` when
    /// it does. The settings are always kept.
    pub fn message(&self) -> Option<String> {
        let why = match self {
            Self::Ready | Self::Off => return None,
            Self::NotAvailable => "Film simulation is not available in this build.".to_owned(),
            Self::OtherModel(model) => {
                format!("This film look was made with another film model ({model}).")
            }
            Self::Missing(missing) => {
                let names: Vec<String> = missing.iter().map(FilmData::shown_name).collect();
                let verb = if names.len() == 1 { "is" } else { "are" };
                format!("{} {verb} not installed.", join_names(&names))
            }
        };
        Some(format!(
            "{why} The photo shows without its film look; the film settings are kept."
        ))
    }
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A build's film stage, as the film adapter (#479) and film store (#481)
/// provide it.
pub trait FilmStage: Send + Sync {
    /// Whether the stage renders looks made with `model`.
    fn renders(&self, model: &FilmModel) -> bool;
    /// Whether the film data with this SHA-256 is installed.
    fn has(&self, sha256: &str) -> bool;
}

type Stage = Option<Arc<dyn FilmStage>>;

#[cfg(not(test))]
static STAGE: std::sync::RwLock<Stage> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    // Unit tests must not see each other's stage.
    static STAGE: std::cell::RefCell<Stage> = const { std::cell::RefCell::new(None) };
}

/// Installs (or, with `None`, removes) the build's film stage.
pub fn install_stage(stage: Option<Arc<dyn FilmStage>>) {
    #[cfg(not(test))]
    {
        *STAGE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = stage;
    }
    #[cfg(test)]
    STAGE.with(|slot| *slot.borrow_mut() = stage);
}

fn stage() -> Stage {
    #[cfg(not(test))]
    {
        STAGE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    #[cfg(test)]
    {
        STAGE.with(|slot| slot.borrow().clone())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Portra 400 on Endura through Arctic, with presets and some settings
    /// off their defaults.
    pub(crate) fn look() -> FilmLook {
        FilmLook {
            presets: Some(FilmData::new("44".repeat(32), "Negs stocks presets")),
            neutral_filters: Some([0.0, 62.5, 51.0]),
            exposure_ev: 0.5,
            filtration_m: -4.0,
            grain_amount: 60.0,
            development_time: Some(6.5),
            ..FilmLook::new(
                FilmData::new("11".repeat(32), "Kodak Portra 400"),
                Some(FilmData::new("22".repeat(32), "Kodak Portra Endura")),
                FilmData::new("33".repeat(32), "Arctic 2026"),
            )
        }
    }

    #[test]
    fn choosing_print_grade_preserves_the_legacy_recipe_for_undo() {
        let old = look();
        let saved = serde_json::to_value(&old).unwrap();
        assert!(saved.get("print_grade").is_none());
        assert_eq!(serde_json::from_value::<FilmLook>(saved).unwrap(), old);

        let mut document = crate::EditDocument::new(
            crate::DevelopSettings::default(),
            crate::EditHistory::default(),
        );
        assert!(document.set_film(Some(old.clone()), "Choose paper"));
        let mut graded = old.clone();
        graded.print_grade = Some(PrintGrade::Five);
        let graded = graded.sanitized().unwrap();
        assert_ne!(crate::film_key(&old), crate::film_key(&graded));
        assert_eq!(serde_json::to_value(&graded).unwrap()["print_grade"], "5");
        assert!(document.set_film(Some(graded.clone()), "Choose print grade"));
        assert!(document.undo());
        assert_eq!(document.committed().adjustments.film.as_ref(), Some(&old));
        assert!(document.redo());
        assert_eq!(
            document.committed().adjustments.film.as_ref(),
            Some(&graded)
        );
    }

    #[test]
    fn turning_film_off_keeps_the_recipe_but_not_in_the_render_key() {
        let mut settings = crate::DevelopSettings::default();
        let neutral_key = settings.render_key();
        settings.adjustments.film = Some(FilmLook {
            enabled: false,
            ..look()
        });
        let decoded = crate::DevelopSettings::decode(&settings.encode()).unwrap();
        assert_eq!(decoded, settings);
        assert_eq!(decoded.film_status(), Some(FilmStatus::Off));
        assert_eq!(decoded.render_key(), neutral_key);
    }

    struct Fake {
        installed: Vec<String>,
    }

    impl FilmStage for Fake {
        fn renders(&self, model: &FilmModel) -> bool {
            *model == FilmModel::current()
        }
        fn has(&self, sha256: &str) -> bool {
            self.installed.iter().any(|have| have == sha256)
        }
    }

    pub(crate) fn install_everything() {
        let look = look();
        install_stage(Some(Arc::new(Fake {
            installed: look.data().map(|data| data.sha256.clone()).collect(),
        })));
    }

    #[test]
    fn without_a_stage_a_look_is_not_available_and_says_so() {
        install_stage(None);
        let status = look().status();
        assert_eq!(status, FilmStatus::NotAvailable);
        assert_eq!(
            status.message().as_deref(),
            Some(
                "Film simulation is not available in this build. The photo shows \
                 without its film look; the film settings are kept."
            )
        );
    }

    #[test]
    fn missing_data_is_named() {
        let stage = Fake {
            installed: vec!["33".repeat(32)],
        };
        let status = look().status_with(Some(&stage));
        assert!(!status.renders());
        assert_eq!(
            status.message().as_deref(),
            Some(
                "Kodak Portra 400, Kodak Portra Endura and Negs stocks presets are not \
                 installed. The photo shows without its film look; the film settings are kept."
            )
        );
        let mut scanned = look();
        scanned.paper = None;
        scanned.presets = None;
        assert_eq!(
            scanned.status_with(Some(&stage)).message().as_deref(),
            Some(
                "Kodak Portra 400 is not installed. The photo shows without its film \
                 look; the film settings are kept."
            )
        );
    }

    #[test]
    fn another_model_does_not_render() {
        let mut look = look();
        look.model.spektrafilm = "0123abc".to_owned();
        install_everything();
        let status = look.status();
        assert_eq!(status, FilmStatus::OtherModel(look.model.clone()));
        assert!(
            status
                .message()
                .is_some_and(|message| message.contains("spektrafilm 0123abc, film-model 0.1.0"))
        );
        assert!(self::look().status().renders());
        install_stage(None);
    }

    /// A look reaches the render parameters (by key) only while it renders.
    #[test]
    fn a_look_renders_only_when_the_stage_can() {
        let mut settings = crate::DevelopSettings::default();
        settings.adjustments.film = Some(look());
        install_stage(None);
        assert_eq!(settings.to_edit_parameters().unwrap().film, None);
        install_everything();
        let film = settings.to_edit_parameters().unwrap().film.expect("film");
        assert_eq!(crate::film_look_for_key(film.key), Some(look()));
        install_stage(None);
    }

    #[test]
    fn loading_clamps_settings_and_checks_references() {
        let mut wild = look();
        wild.exposure_ev = 9.0;
        wild.grain_size = 1.0;
        wild.neutral_filters = Some([-3.0, 500.0, 50.0]);
        wild.development_time = Some(-1.0);
        wild.stock.sha256 = "AB".repeat(32);
        let clean = wild.sanitized().expect("valid");
        assert_eq!(clean.exposure_ev, 5.0);
        assert_eq!(clean.grain_size, 25.0);
        assert_eq!(clean.neutral_filters, Some([0.0, 400.0, 50.0]));
        assert_eq!(clean.development_time, None);
        assert_eq!(clean.stock.sha256, "ab".repeat(32));

        let mut scanned = look();
        scanned.paper = None;
        assert_eq!(scanned.sanitized().expect("valid").neutral_filters, None);

        let mut bad = look();
        bad.table.sha256 = "not a hash".to_owned();
        assert!(bad.sanitized().is_err());
        let mut bad = look();
        bad.halation = f32::NAN;
        assert!(bad.sanitized().is_err());
        let mut bad = look();
        bad.model.version = String::new();
        assert!(bad.sanitized().is_err());
    }
}
