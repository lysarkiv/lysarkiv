// SPDX-License-Identifier: GPL-3.0-or-later
//! The film stage (#479) of this build: film-model on the CPU and
//! film-gpu on the GPU, with the film data the film store installed. Only
//! with the `film` feature; [`install`] makes it the build's
//! [`develop_settings::film::FilmStage`] and
//! [`viewport_renderer::film::FilmRenderer`].
//!
//! A look names its data by SHA-256 ([`develop_settings::FilmLook`]); a
//! resolver (the film store's `resolve`) finds each file. A profile or a
//! table keeps its pack's layout, so its pack is the nearest folder above
//! it with a `pack.toml`; a presets pin resolves to the pack itself. The
//! pack gives the stock's presets (`presets/couplers.toml`,
//! `presets/grain.toml`), the neutral print filters
//! (`filters/neutral_print_filters.json`) and the enlarger's heat filter
//! (`filters/heat_absorbing/schott/KG3.csv`), each optional unless the look
//! pins the presets. Every file is checked against its hash when read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use develop_settings::film::{FilmModel, FilmStage, install_stage};
use develop_settings::{FilmData, FilmLook, film_look_for_key};
use film_gpu::{FilmGpu, GpuError, GpuImage};
use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use film_model::data::profile::{Polarity, Profile};
use film_model::data::table::SpectralTable;
use film_model::look::Scanner;
use film_model::{ColourSpace, EnlargerFilters, Look, Output, Plan, RenderOptions, StockData};
use image_domain::OutputSpace;
use sha2::{Digest, Sha256};
use viewport_renderer::film::{
    FilmError, FilmGpuRequest, FilmRenderer, FilmRequest, install_film_renderer,
};

/// Finds a film file (or, for a presets pin, a pack folder) by SHA-256.
pub type Resolver = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;

/// The paths below a pack's root.
const COUPLERS: &str = "presets/couplers.toml";
const GRAIN: &str = "presets/grain.toml";
const NEUTRAL_FILTERS: &str = "filters/neutral_print_filters.json";
const KG3: &str = "filters/heat_absorbing/schott/KG3.csv";

/// Plans kept, by look and preview grain: a few looks at two sizes.
const PLANS: usize = 8;

/// A pack by its folder and whether its presets are pinned.
type PackKey = (Option<PathBuf>, bool);

/// The film stage: the data, the plans and a film-gpu per device.
pub struct FilmAdapter {
    resolver: Box<Resolver>,
    plans: Mutex<Vec<(PlanKey, Arc<Plan>)>>,
    /// film-gpu on each device that asked, with the plan it holds.
    /// film-gpu per device; the compositor's number tells devices apart
    /// for renders that stay on the GPU (`FilmGpuRequest::device_id`).
    gpus: Mutex<Vec<GpuEntry>>,
    /// The device exports use, made on first use (`None`: no GPU).
    own_device: OnceLock<Option<(wgpu::Device, wgpu::Queue)>>,
    /// film-gpu's scratch budget, bytes (`None`: its default).
    scratch_budget: Option<u64>,
    /// Parsed data, so a changed setting only builds a plan: profiles and
    /// tables by hash (with the profile's path), packs by folder.
    profiles: Mutex<HashMap<String, (PathBuf, Profile)>>,
    tables: Mutex<HashMap<String, Arc<SpectralTable>>>,
    packs: Mutex<HashMap<PackKey, Arc<Pack>>>,
}

/// What a look takes from its film pack.
struct Pack {
    data: StockData,
    filters: EnlargerFilters,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PlanKey {
    look: u64,
    /// The space the plan encodes its display values in.
    output: OutputSpace,
    /// The full-size pitch a coarser render matches its grain to.
    preview_of: Option<u64>,
}

/// A device, the compositor's number for renders that stay on the GPU,
/// and film-gpu on it.
type GpuEntry = (wgpu::Device, Option<u64>, Arc<Mutex<GpuSlot>>);

struct GpuSlot {
    film: Option<FilmGpu>,
    plan: Option<PlanKey>,
}

impl FilmAdapter {
    pub fn new(resolver: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static) -> Self {
        Self {
            resolver: Box::new(resolver),
            plans: Mutex::new(Vec::new()),
            gpus: Mutex::new(Vec::new()),
            own_device: OnceLock::new(),
            scratch_budget: None,
            profiles: Mutex::new(HashMap::new()),
            tables: Mutex::new(HashMap::new()),
            packs: Mutex::new(HashMap::new()),
        }
    }

    /// The same with film-gpu's scratch budget at `bytes` (tests: a tiny
    /// budget makes the GPU refuse).
    pub fn with_scratch_budget(mut self, bytes: u64) -> Self {
        self.scratch_budget = Some(bytes);
        self
    }

    /// The bytes of the file `sha256` names, checked against it.
    fn read(&self, sha256: &str, what: &str) -> Result<(PathBuf, Vec<u8>), String> {
        let path = (self.resolver)(sha256).ok_or_else(|| format!("the {what} is not installed"))?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if format!("{:x}", Sha256::digest(&bytes)) != sha256 {
            return Err(format!(
                "{} is not the {what} the look names",
                path.display()
            ));
        }
        Ok((path, bytes))
    }

    /// A profile and its file, parsed once.
    fn profile(&self, data: &FilmData, what: &str) -> Result<(PathBuf, Profile), String> {
        if let Some(found) = lock(&self.profiles).get(&data.sha256) {
            return Ok(found.clone());
        }
        let (path, bytes) = self.read(&data.sha256, what)?;
        let profile = Profile::load(&bytes).map_err(|e| format!("{}: {e}", data.name))?;
        lock(&self.profiles).insert(data.sha256.clone(), (path.clone(), profile.clone()));
        Ok((path, profile))
    }

    /// A spectral table (its `.npy`, with the `.toml` beside it), parsed
    /// once.
    fn table(&self, data: &FilmData) -> Result<Arc<SpectralTable>, String> {
        if let Some(table) = lock(&self.tables).get(&data.sha256) {
            return Ok(table.clone());
        }
        let (path, npy) = self.read(&data.sha256, "spectral table")?;
        let toml_path = path.with_extension("toml");
        let toml =
            std::fs::read(&toml_path).map_err(|e| format!("{}: {e}", toml_path.display()))?;
        let table =
            Arc::new(SpectralTable::load(&npy, &toml).map_err(|e| format!("{}: {e}", data.name))?);
        lock(&self.tables).insert(data.sha256.clone(), table.clone());
        Ok(table)
    }

    /// The presets and filters from the pack at `root`, read once. With
    /// `pinned` presets every file must be there; otherwise a missing one
    /// is spektrafilm's default, except the heat filter a print needs.
    fn pack(&self, root: Option<PathBuf>, pinned: bool) -> Result<Arc<Pack>, String> {
        let key = (root.clone(), pinned);
        if let Some(pack) = lock(&self.packs).get(&key) {
            return Ok(pack.clone());
        }
        let pack_file = |rel: &str| -> Result<Option<Vec<u8>>, String> {
            match root.as_ref().map(|root| root.join(rel)) {
                Some(path) if path.is_file() => std::fs::read(&path)
                    .map(Some)
                    .map_err(|e| format!("{}: {e}", path.display())),
                _ if pinned => Err(format!("the film pack has no {rel}")),
                _ => Ok(None),
            }
        };
        let data = StockData {
            couplers: pack_file(COUPLERS)?
                .map(|b| CouplerPresets::load(&b))
                .transpose()
                .map_err(|e| format!("{COUPLERS}: {e}"))?,
            grain: pack_file(GRAIN)?
                .map(|b| GrainPresets::load(&b))
                .transpose()
                .map_err(|e| format!("{GRAIN}: {e}"))?,
            neutral_filters: pack_file(NEUTRAL_FILTERS)?
                .map(|b| NeutralFilters::load(&b))
                .transpose()
                .map_err(|e| format!("{NEUTRAL_FILTERS}: {e}"))?,
        };
        let kg3 = pack_file(KG3)?
            .map(|bytes| FilterCurve::from_csv(&bytes, Scale::Fraction))
            .transpose()
            .map_err(|e| format!("{KG3}: {e}"))?;
        let pack = Arc::new(Pack {
            data,
            filters: EnlargerFilters {
                kg3,
                ..EnlargerFilters::default()
            },
        });
        lock(&self.packs).insert(key, pack.clone());
        Ok(pack)
    }

    /// The look's film-model plan, without preview grain, encoding its
    /// display values in `output`.
    fn build(&self, look: &FilmLook, output_space: OutputSpace) -> Result<Plan, String> {
        let (stock_path, stock) = self.profile(&look.stock, "film stock")?;
        let (output, data_path) = match &look.paper {
            Some(paper) => {
                let (path, profile) = self.profile(paper, "paper")?;
                (Output::Print(Box::new(profile)), path)
            }
            None => (Output::Scan, stock_path),
        };
        let root = match &look.presets {
            Some(presets) => Some(
                (self.resolver)(&presets.sha256)
                    .ok_or_else(|| format!("{} is not installed", presets.name))?,
            ),
            None => pack_root(&data_path),
        };
        let pack = self.pack(root, look.presets.is_some())?;
        // The enlarger's default light (TH-KG3) needs the heat filter.
        if matches!(output, Output::Print(_)) && pack.filters.kg3.is_none() {
            return Err(format!(
                "printing needs the enlarger's heat filter ({KG3}), which the film pack does \
                 not have"
            ));
        }
        let table = self.table(&look.table)?;
        let slide = matches!(output, Output::Scan) && stock.info.polarity == Polarity::Positive;
        let mut model = Look::new(stock, output, &pack.data).map_err(|e| e.to_string())?;
        tune(&mut model, look);
        if output_space == OutputSpace::DisplayP3 {
            model.output_space = ColourSpace::DisplayP3;
        }
        if slide && look.slide_view_gain {
            model.scanner.view_gain = Scanner::SLIDE_VIEW_GAIN;
        }
        // Crosstalk development is a lab model: off even where a pack's
        // couplers.toml sets a strength.
        model.develop_crosstalk(false);
        model
            .develop_grey_referenced(look.grey_referenced_couplers)
            .map_err(|e| e.to_string())?;
        model.plan(&table, &pack.filters).map_err(|e| e.to_string())
    }

    /// The plan for `key`, with preview grain matched to `full_pitch_um`
    /// when `pitch_um` is coarser, from the cache or built.
    pub(crate) fn plan(
        &self,
        key: u64,
        pitch_um: f64,
        full_pitch_um: f64,
    ) -> Result<Arc<Plan>, String> {
        self.plan_in(key, OutputSpace::Srgb, pitch_um, full_pitch_um)
    }

    /// [`Self::plan`] encoding its display values in `output`.
    pub(crate) fn plan_in(
        &self,
        key: u64,
        output: OutputSpace,
        pitch_um: f64,
        full_pitch_um: f64,
    ) -> Result<Arc<Plan>, String> {
        let preview_of = (pitch_um > full_pitch_um * 1.0001).then_some(full_pitch_um.to_bits());
        let plan_key = PlanKey {
            look: key,
            output,
            preview_of,
        };
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = plans.iter().position(|(k, _)| *k == plan_key) {
            let entry = plans.remove(at);
            let plan = entry.1.clone();
            plans.push(entry);
            return Ok(plan);
        }
        let base = match plans
            .iter()
            .find(|(k, _)| k.look == key && k.output == output)
            .map(|(_, plan)| plan.clone())
        {
            Some(plan) => plan,
            None => {
                let look = film_look_for_key(key).ok_or("the film look is no longer known")?;
                Arc::new(self.build(&look, output)?)
            }
        };
        let plan = match preview_of {
            Some(_) => {
                let mut preview = (*base).clone();
                preview.match_preview_grain(Some(full_pitch_um));
                Arc::new(preview)
            }
            None => base.clone(),
        };
        if plan_key.preview_of.is_some()
            && !plans
                .iter()
                .any(|(k, _)| k.look == key && k.output == output)
        {
            plans.push((
                PlanKey {
                    look: key,
                    output,
                    preview_of: None,
                },
                base,
            ));
        }
        plans.push((plan_key, plan.clone()));
        while plans.len() > PLANS {
            plans.remove(0);
        }
        Ok(plan)
    }

    /// Where the time of the last film-gpu render on `device` went (timing).
    pub fn gpu_stats(&self, device: &wgpu::Device) -> Option<film_gpu::Stats> {
        let gpus = self.gpus.lock().unwrap_or_else(PoisonError::into_inner);
        let (_, _, slot) = gpus.iter().find(|(d, _, _)| d == device)?;
        let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        slot.film.as_ref().map(FilmGpu::stats)
    }

    fn gpu_slot(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        device_id: Option<u64>,
    ) -> Result<Arc<Mutex<GpuSlot>>, FilmError> {
        let (device, queue) = match gpu {
            Some((device, queue)) => (device.clone(), queue.clone()),
            None => self
                .own_device
                .get_or_init(film_gpu::headless_device)
                .clone()
                .ok_or_else(|| FilmError::Refused("no GPU adapter".to_owned()))?,
        };
        let mut gpus = self.gpus.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, _, slot)) = gpus
            .iter()
            .find(|(d, id, _)| *d == device && *id == device_id)
        {
            return Ok(slot.clone());
        }
        let film = FilmGpu::new(device.clone(), queue).map_err(refused)?;
        let slot = Arc::new(Mutex::new(GpuSlot {
            film: Some(film),
            plan: None,
        }));
        gpus.push((device, device_id, slot.clone()));
        Ok(slot)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The nearest folder above `file` with a `pack.toml`.
fn pack_root(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .find(|dir| dir.join("pack.toml").is_file())
        .map(Path::to_path_buf)
}

/// The look's Film settings on spektrafilm's defaults for its stock.
fn tune(model: &mut Look, look: &FilmLook) {
    // The develop pipeline hands the film scene-linear Rec. 709.
    model.input_space = ColourSpace::Srgb;
    model.exposure_ev = f64::from(look.exposure_ev);
    model.camera_diffusion_strength = f64::from(look.diffusion) / 100.0;
    model.enlarger.print_exposure *= 2_f64.powf(f64::from(look.print_exposure_ev));
    if let Some(grade) = look.print_grade
        && matches!(&model.output, Output::Print(paper) if paper.has_calibrated_print_grades())
    {
        model.enlarger.neutral_filters = grade.filters().map(f64::from);
        model.enlarger.print_exposure *= 2_f64.powf(f64::from(grade.print_exposure_offset_ev()));
    } else {
        model.enlarger.y_filter_shift = f64::from(look.filtration_y);
        model.enlarger.m_filter_shift = f64::from(look.filtration_m);
        if let Some(filters) = look.neutral_filters {
            model.enlarger.neutral_filters = filters.map(f64::from);
        }
    }
    let couplers = f64::from(look.couplers) / 100.0;
    model.couplers.amount *= couplers;
    model.couplers.active &= couplers > 0.0;
    model.halation.halation_amount *= f64::from(look.halation) / 100.0;
    let grain = f64::from(look.grain_amount) / 100.0;
    model.grain.rms_granularity = model.grain.rms_granularity.map(|g| g * grain);
    model.grain.active &= grain > 0.0;
    let size = f64::from(look.grain_size) / 100.0;
    for scale in &mut model.grain.particle_scale_sublayers {
        *scale *= size;
    }
    if let Some(time) = look.development_time {
        model.film_chemistry.development_time = Some(f64::from(time));
    }
}

fn refused(error: GpuError) -> FilmError {
    match error {
        GpuError::Device(_) | GpuError::TooLarge(_) => FilmError::Refused(error.to_string()),
        GpuError::Model(_) | GpuError::NoPlan => FilmError::Failed(error.to_string()),
    }
}

pub(crate) fn options(pitch_um: f64, seed: u32) -> RenderOptions {
    RenderOptions {
        pixel_pitch_um: pitch_um,
        seed: u64::from(seed),
    }
}

impl FilmStage for FilmAdapter {
    fn renders(&self, model: &FilmModel) -> bool {
        *model == FilmModel::current()
    }

    fn has(&self, sha256: &str) -> bool {
        (self.resolver)(sha256).is_some()
    }
}

impl FilmRenderer for FilmAdapter {
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, FilmError> {
        self.plan(key, pitch_um, pitch_um)
            .map(|plan| plan.margin(pitch_um))
            .map_err(FilmError::Failed)
    }

    fn render_cpu(&self, request: &FilmRequest<'_>) -> Result<Vec<f32>, FilmError> {
        let plan = self
            .plan_in(
                request.key,
                request.output,
                request.pitch_um,
                request.full_pitch_um,
            )
            .map_err(FilmError::Failed)?;
        plan.render_window(
            request.input,
            request.width,
            request.height,
            request.origin,
            &options(request.pitch_um, request.seed),
        )
        .map_err(|e| FilmError::Failed(e.to_string()))
    }

    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &FilmRequest<'_>,
    ) -> Result<Vec<f32>, FilmError> {
        self.with_film(
            gpu,
            None,
            request.key,
            request.output,
            request.pitch_um,
            request.full_pitch_um,
            |film| {
                film.render_window(
                    request.input,
                    request.width,
                    request.height,
                    request.origin,
                    &options(request.pitch_um, request.seed),
                )
            },
        )
    }

    fn render_on_gpu(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FilmGpuRequest<'_>,
    ) -> Result<(), FilmError> {
        let image = |buffer, row| GpuImage {
            buffer,
            row,
            channels: 4,
        };
        self.with_film(
            Some((device, queue)),
            Some(request.device_id),
            request.key,
            OutputSpace::Srgb,
            request.pitch_um,
            request.full_pitch_um,
            |film| {
                film.render_window_on_gpu(
                    image(request.input, request.input_row),
                    image(request.output, request.output_row),
                    request.width,
                    request.height,
                    request.origin,
                    &options(request.pitch_um, request.seed),
                )
            },
        )
    }

    fn can_interrupt_gpu(&self) -> bool {
        true
    }

    fn render_on_gpu_interruptible(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FilmGpuRequest<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, FilmError> {
        let image = |buffer, row| GpuImage {
            buffer,
            row,
            channels: 4,
        };
        self.with_film(
            Some((device, queue)),
            Some(request.device_id),
            request.key,
            OutputSpace::Srgb,
            request.pitch_um,
            request.full_pitch_um,
            |film| {
                film.render_window_on_gpu_interruptible(
                    image(request.input, request.input_row),
                    image(request.output, request.output_row),
                    (request.width, request.height),
                    request.origin,
                    &options(request.pitch_um, request.seed),
                    cancelled,
                )
            },
        )
    }
}

impl FilmAdapter {
    /// Runs `render` on film-gpu on `gpu` (or the adapter's own device)
    /// with the plan for `key` in `output` at `pitch_um`.
    #[allow(clippy::too_many_arguments)]
    fn with_film<T>(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        device_id: Option<u64>,
        key: u64,
        output: OutputSpace,
        pitch_um: f64,
        full_pitch_um: f64,
        render: impl FnOnce(&mut FilmGpu) -> film_gpu::Result<T>,
    ) -> Result<T, FilmError> {
        let plan = self
            .plan_in(key, output, pitch_um, full_pitch_um)
            .map_err(FilmError::Failed)?;
        let slot = self.gpu_slot(gpu, device_id)?;
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        let plan_key = PlanKey {
            look: key,
            output,
            preview_of: (pitch_um > full_pitch_um * 1.0001).then_some(full_pitch_um.to_bits()),
        };
        let GpuSlot { film, plan: held } = &mut *slot;
        let film = film
            .as_mut()
            .ok_or_else(|| FilmError::Refused("film-gpu did not start".to_owned()))?;
        if let Some(budget) = self.scratch_budget {
            film.scratch_budget = budget;
        }
        if *held != Some(plan_key) {
            *held = None;
            film.set_plan(&plan).map_err(refused)?;
            *held = Some(plan_key);
        }
        render(film).map_err(refused)
    }
}

static INSTALLED: std::sync::RwLock<Option<Arc<FilmAdapter>>> = std::sync::RwLock::new(None);

/// The film stage [`install`] installed, if any.
pub(crate) fn installed() -> Option<Arc<FilmAdapter>> {
    INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Makes `adapter` this process's film stage, for the settings' status and
/// for every render.
pub fn install(adapter: Arc<FilmAdapter>) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(adapter.clone());
    install_stage(Some(adapter.clone()));
    install_film_renderer(Some(adapter));
}

/// A resolver over the files under `root` (a folder of film packs), by
/// SHA-256 of each file, and of each pack's presets pin: for tests, tools
/// and a development build without the film store.
pub fn folder_resolver(root: &Path) -> impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static {
    let mut index = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                index.insert(format!("{:x}", Sha256::digest(&bytes)), path);
            }
        }
        if let Some(pin) = presets_pin(&dir) {
            index.insert(pin, dir.clone());
        }
    }
    move |sha256: &str| index.get(sha256).cloned()
}

/// A pack's presets pin (the film store's): SHA-256 of `film-pack-v1\0`,
/// then the raw SHA-256s of its `pack.toml` and its `SOURCES.toml`, as
/// installed.
pub fn presets_pin(pack: &Path) -> Option<String> {
    let manifest = std::fs::read(pack.join("pack.toml")).ok()?;
    let sources = std::fs::read(pack.join("SOURCES.toml")).ok()?;
    let mut hash = Sha256::new();
    hash.update(b"film-pack-v1\0");
    hash.update(Sha256::digest(&manifest));
    hash.update(Sha256::digest(&sources));
    Some(format!("{:x}", hash.finalize()))
}
