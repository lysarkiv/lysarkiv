// SPDX-License-Identifier: GPL-3.0-only
// film-gpu: runs film-model's film stage on our wgpu device.
//! The film stage on the GPU (#480).
//!
//! film-model describes the work ([`film_model::gpu`]): the WGSL, the
//! look's buffers and, per region, a list of dispatches. This crate owns
//! the wgpu side: the pipelines (built once per device), the look's
//! buffers (once per look), and the scratch planes, which are kept and
//! reused from render to render.
//!
//! A render is split into tiles when the frame does not fit the device's
//! buffer limits or [`FilmGpu::scratch_budget`]. Each tile is rendered with
//! the margins the spatial steps need, as [`Plan::render_region`] does, so
//! tiles join without seams and a tile gives the whole frame's pixels.
//!
//! ```ignore
//! let mut film = FilmGpu::new(device, queue)?;
//! film.set_plan(&plan);
//! let rgb = film.render(&input, width, height, &opts)?;
//! ```

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use film_model::gpu::{Binding, Entry, PASS_BYTES, Program, Rect, Slot};
use film_model::{Plan, Region, RenderOptions};

/// RGB or RGBA `f32` pixels in a GPU buffer: pixel `(x, y)` at float
/// `y row + x channels`.
#[derive(Clone, Copy, Debug)]
pub struct GpuImage<'a> {
    pub buffer: &'a wgpu::Buffer,
    /// Floats from one row to the next.
    pub row: usize,
    /// 3, or 4 (an input's alpha is not read; the output's is 1).
    pub channels: usize,
}

impl GpuImage<'_> {
    fn check(&self, width: usize, height: usize, what: &str) -> Result<()> {
        let fits = width
            .checked_mul(self.channels)
            .is_some_and(|w| w <= self.row)
            && height
                .checked_mul(self.row)
                .and_then(|n| n.checked_mul(4))
                .is_some_and(|n| n as u64 <= self.buffer.size());
        if !matches!(self.channels, 3 | 4) || !fits || height * self.row > u32::MAX as usize {
            return Err(GpuError::Model(film_model::Error::Parameter(format!(
                "the {what} buffer does not hold {width} × {height} pixels of {} floats in rows of {}",
                self.channels, self.row
            ))));
        }
        Ok(())
    }
}

/// Where a render's input comes from.
enum Source<'a> {
    /// The frame (or window), packed RGB, `width` pixels wide.
    Cpu { input: &'a [f32], width: usize },
    /// A buffer the Expose passes read directly.
    Gpu(&'a wgpu::Buffer),
}

/// Where a render's output goes.
enum Target<'a> {
    /// Read back into `out`, packed RGB, the region's size.
    Cpu { out: &'a mut [f32], region: Region },
    /// A buffer the Encode passes write directly.
    Gpu(&'a wgpu::Buffer),
}

/// Why a render could not run.
#[derive(Debug)]
pub enum GpuError {
    /// The model refused the request (bad sizes, region outside the frame).
    Model(film_model::Error),
    /// [`FilmGpu::render`] before [`FilmGpu::set_plan`].
    NoPlan,
    /// Not even a small tile fits the device's limits.
    TooLarge(String),
    /// The device refused a pipeline or a buffer.
    Device(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::Model(e) => write!(f, "film model: {e}"),
            GpuError::NoPlan => write!(f, "no film look is set"),
            GpuError::TooLarge(s) => write!(f, "too large for this device: {s}"),
            GpuError::Device(s) => write!(f, "GPU device: {s}"),
        }
    }
}

impl std::error::Error for GpuError {}

impl From<film_model::Error> for GpuError {
    fn from(e: film_model::Error) -> Self {
        GpuError::Model(e)
    }
}

pub type Result<T> = std::result::Result<T, GpuError>;

/// Where the time of the last render went.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub tiles: usize,
    pub dispatches: usize,
    /// Copying the input into staging memory.
    pub upload: Duration,
    /// From submitting the commands until the GPU finished them.
    pub gpu: Duration,
    /// Mapping the result and copying it out.
    pub readback: Duration,
    /// All scratch buffers held after the render.
    pub scratch_bytes: u64,
}

struct Pipeline {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

struct LookBuffers {
    plan: Plan,
    tables: wgpu::Buffer,
    uniform: wgpu::Buffer,
}

/// A buffer kept between renders and replaced only by a bigger one.
#[derive(Default)]
struct Kept(Option<wgpu::Buffer>);

impl Kept {
    fn get(
        &mut self,
        device: &wgpu::Device,
        label: &str,
        size: u64,
        usage: wgpu::BufferUsages,
    ) -> &wgpu::Buffer {
        let size = size.max(16).next_multiple_of(16);
        if self.0.as_ref().is_none_or(|b| b.size() < size) {
            self.0 = None;
            self.0 = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            }));
        }
        self.0.as_ref().expect("just made")
    }

    fn size(&self) -> u64 {
        self.0.as_ref().map_or(0, |b| b.size())
    }
}

#[derive(Default)]
struct Scratch {
    planes: Vec<Kept>,
    input: Kept,
    output: Kept,
    readback: Kept,
    params: Kept,
}

impl Scratch {
    fn bytes(&self) -> u64 {
        self.planes.iter().map(Kept::size).sum::<u64>()
            + self.input.size()
            + self.output.size()
            + self.readback.size()
            + self.params.size()
    }
}

/// Catches out-of-memory and validation errors from the work between
/// [`Scopes::push`] and [`Scopes::check`], so they come back as
/// [`GpuError::Device`] instead of reaching wgpu's uncaptured-error handler
/// (which panics by default).
struct Scopes {
    out_of_memory: wgpu::ErrorScopeGuard,
    validation: wgpu::ErrorScopeGuard,
}

impl Scopes {
    fn push(device: &wgpu::Device) -> Self {
        let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        Scopes {
            out_of_memory,
            validation,
        }
    }

    fn check(self) -> Result<()> {
        let validation = pollster::block_on(self.validation.pop());
        let out_of_memory = pollster::block_on(self.out_of_memory.pop());
        match validation.or(out_of_memory) {
            Some(error) => Err(GpuError::Device(error.to_string())),
            None => Ok(()),
        }
    }
}

/// The film stage on one device.
pub struct FilmGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: HashMap<Entry, Pipeline>,
    /// Unbound lanes: one small buffer per plane binding.
    dummies: Vec<wgpu::Buffer>,
    look: Option<LookBuffers>,
    scratch: Scratch,
    /// The most scratch memory a render may hold, bytes; bigger frames are
    /// split into tiles.
    pub scratch_budget: u64,
    /// Time each dispatch on its own (slow: one submission per dispatch),
    /// into [`FilmGpu::profile`].
    pub profiling: bool,
    profile: Vec<(Entry, Duration)>,
    stats: Stats,
}

/// The default [`FilmGpu::scratch_budget`]: with grain, a 60 MP frame
/// renders in four bands, a 24 MP frame whole.
pub const DEFAULT_SCRATCH_BUDGET: u64 = 2 << 30;

fn storage(read_only: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only },
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}

fn binding_type(b: Binding) -> wgpu::BindingType {
    match b {
        Binding::Look | Binding::Pass => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        Binding::Tables | Binding::Input | Binding::Read(_) => storage(true),
        Binding::Output | Binding::Write(_) => storage(false),
    }
}

/// The largest buffer the device lets one binding see.
fn max_binding(limits: &wgpu::Limits) -> u64 {
    limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size)
}

/// The scratch one program needs: `(largest single buffer, total)`.
/// `copies`: the input and output go through buffers of this stage's own
/// (not when the caller's buffers are read and written directly).
fn needs(p: &Program, copies: bool) -> (u64, u64) {
    let plane = p.plane_len() as u64 * 4;
    let c0 = p.crops[0];
    let c4 = p.crops[4];
    let (input, output) = if copies {
        ((c0.w * c0.h * 12) as u64, (c4.w * c4.h * 12) as u64)
    } else {
        (0, 0)
    };
    let params = (p.dispatches.len() * PASS_BYTES) as u64;
    (
        plane.max(input).max(output),
        plane * p.planes as u64 + input + 2 * output + params,
    )
}

impl FilmGpu {
    /// Builds the film stage's pipelines on `device`. Every entry point
    /// uses at most seven storage buffers, so default limits work; larger
    /// buffer limits let bigger tiles through.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self> {
        let stage = film_model::gpu::shader();
        let scopes = Scopes::push(&device);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(stage.label),
            source: wgpu::ShaderSource::Wgsl(stage.source.as_str().into()),
        });
        let mut pipelines = HashMap::new();
        for &entry in stage.entries {
            let entries: Vec<wgpu::BindGroupLayoutEntry> = entry
                .bindings()
                .iter()
                .map(|&b| wgpu::BindGroupLayoutEntry {
                    binding: b.number(),
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: binding_type(b),
                    count: None,
                })
                .collect();
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(entry.name()),
                entries: &entries,
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry.name()),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry.name()),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry.name()),
                // Every entry point writes its workgroup memory before it
                // reads it, and zeroing it first is slow on Metal.
                compilation_options: wgpu::PipelineCompilationOptions {
                    zero_initialize_workgroup_memory: false,
                    ..Default::default()
                },
                cache: None,
            });
            pipelines.insert(entry, Pipeline { pipeline, layout });
        }
        let dummies = (0..12)
            .map(|i| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("film unused lane {i}")),
                    size: 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            })
            .collect();
        scopes.check()?;
        Ok(FilmGpu {
            device,
            queue,
            pipelines,
            dummies,
            look: None,
            scratch: Scratch::default(),
            scratch_budget: DEFAULT_SCRATCH_BUDGET,
            profiling: false,
            profile: Vec::new(),
            stats: Stats::default(),
        })
    }

    /// Uploads a look's tables and uniform. Cheap next to a render (well
    /// under a megabyte); the pipelines stay. On an error no look is set.
    pub fn set_plan(&mut self, plan: &Plan) -> Result<()> {
        let data = plan.gpu_data();
        let tables = data.table_bytes();
        let uniform = data.look_bytes();
        let reuse = self
            .look
            .take()
            .filter(|l| l.tables.size() >= tables.len() as u64);
        let scopes = Scopes::push(&self.device);
        let (tables_buf, uniform_buf) = match reuse {
            Some(l) => (l.tables, l.uniform),
            None => (
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("film tables"),
                    size: (tables.len() as u64).next_multiple_of(16),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("film look"),
                    size: uniform.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
            ),
        };
        self.queue.write_buffer(&tables_buf, 0, &tables);
        self.queue.write_buffer(&uniform_buf, 0, &uniform);
        self.queue.submit([]);
        scopes.check()?;
        self.look = Some(LookBuffers {
            plan: plan.clone(),
            tables: tables_buf,
            uniform: uniform_buf,
        });
        Ok(())
    }

    /// The device this stage runs on.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// With [`FilmGpu::profiling`], each dispatch of the last render and
    /// how long it took.
    pub fn profile(&self) -> &[(Entry, Duration)] {
        &self.profile
    }

    /// Timings and sizes of the last render.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Renders the whole frame (input and output as in
    /// [`Plan::render`]), in as few tiles as fit.
    pub fn render(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        let region = Region {
            x: 0,
            y: 0,
            width,
            height,
        };
        self.render_region(input, width, height, region, opts)
    }

    /// Renders one region of the frame (as [`Plan::render_region`]), in as
    /// few tiles as fit.
    pub fn render_region(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        check_input(input, width, height)?;
        let programs = self.fitting_tiles(width, height, region, opts, true)?;
        self.run(input, width, region, &programs)
    }

    /// Renders a window of a larger frame (as [`Plan::render_window`]):
    /// `input` is the window and `origin` its top-left pixel in the frame,
    /// so grain is drawn at frame positions.
    pub fn render_window(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        origin: (usize, usize),
        opts: &RenderOptions,
    ) -> Result<Vec<f32>> {
        check_input(input, width, height)?;
        let (region, programs) = self.window_programs(width, height, origin, opts, true)?;
        self.run(input, width, region, &programs)
    }

    /// [`FilmGpu::render_window`] from and to buffers on this stage's
    /// device, so the frame stays on the GPU: `input` holds the window's
    /// pixels, `output` gets the film's (sRGB-encoded, as
    /// [`Plan::render_window`]). The commands are submitted but not waited
    /// for; work submitted after them on the same queue sees the output.
    pub fn render_window_on_gpu(
        &mut self,
        input: GpuImage<'_>,
        output: GpuImage<'_>,
        width: usize,
        height: usize,
        origin: (usize, usize),
        opts: &RenderOptions,
    ) -> Result<()> {
        self.render_window_on_gpu_inner(input, output, (width, height), origin, opts, None)
            .map(|_| ())
    }

    /// Runs the same window on a background thread, submitting only one
    /// small batch at a time. `false` means the caller abandoned the
    /// window; its partial output must not be used.
    pub fn render_window_on_gpu_interruptible(
        &mut self,
        input: GpuImage<'_>,
        output: GpuImage<'_>,
        size: (usize, usize),
        origin: (usize, usize),
        opts: &RenderOptions,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool> {
        self.render_window_on_gpu_inner(input, output, size, origin, opts, Some(cancelled))
    }

    fn render_window_on_gpu_inner(
        &mut self,
        input: GpuImage<'_>,
        output: GpuImage<'_>,
        (width, height): (usize, usize),
        origin: (usize, usize),
        opts: &RenderOptions,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<bool> {
        let limit = max_binding(&self.device.limits());
        for (image, what) in [(&input, "input"), (&output, "output")] {
            image.check(width, height, what)?;
            if image.buffer.size() > limit {
                return Err(GpuError::TooLarge(format!(
                    "the {what} buffer is {} MB, the device binds {} MB",
                    image.buffer.size() >> 20,
                    limit >> 20
                )));
            }
        }
        let (region, mut programs) = self.window_programs(width, height, origin, opts, false)?;
        for p in &mut programs {
            let [c0, .., c4] = p.crops;
            for d in &mut p.dispatches {
                match d.entry {
                    Entry::Expose => d.read_input(
                        input.row,
                        input.channels,
                        c0.y * input.row + c0.x * input.channels,
                    ),
                    Entry::Encode => d.write_output(
                        output.row,
                        output.channels,
                        (c4.y - region.y) * output.row + (c4.x - region.x) * output.channels,
                    ),
                    _ => {}
                }
            }
        }
        self.run_on(
            Source::Gpu(input.buffer),
            Target::Gpu(output.buffer),
            &programs,
            cancelled,
        )
    }

    /// The tiles of a window at `origin` in its frame (`copies` as in
    /// [`FilmGpu::fitting_tiles`]).
    fn window_programs(
        &self,
        width: usize,
        height: usize,
        origin: (usize, usize),
        opts: &RenderOptions,
        copies: bool,
    ) -> Result<(Region, Vec<Program>)> {
        let (Ok(ox), Ok(oy)) = (u32::try_from(origin.0), u32::try_from(origin.1)) else {
            return Err(GpuError::TooLarge("the window origin needs a u32".into()));
        };
        let region = Region {
            x: 0,
            y: 0,
            width,
            height,
        };
        let mut programs = self.fitting_tiles(width, height, region, opts, copies)?;
        // Words 6 and 7 of each pass are the frame position of the planes'
        // origin, which grain and camera diffusion use to align their grids.
        for dispatch in programs.iter_mut().flat_map(|p| &mut p.dispatches) {
            dispatch.params[6] = dispatch.params[6].wrapping_add(ox);
            dispatch.params[7] = dispatch.params[7].wrapping_add(oy);
        }
        Ok((region, programs))
    }

    /// Renders the whole frame in full-width bands of `rows` rows, whatever
    /// the budget (for measuring; [`FilmGpu::render`] chooses for itself).
    pub fn render_in_bands(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        opts: &RenderOptions,
        rows: usize,
    ) -> Result<Vec<f32>> {
        check_input(input, width, height)?;
        let plan = &self.look.as_ref().ok_or(GpuError::NoPlan)?.plan;
        let region = Region {
            x: 0,
            y: 0,
            width,
            height,
        };
        let programs = tiles(plan, width, height, region, width, rows.max(1), opts, false)?;
        let limit = max_binding(&self.device.limits());
        if let Some(p) = programs.iter().find(|p| needs(p, true).0 > limit) {
            return Err(GpuError::TooLarge(format!(
                "a band needs a {} MB buffer, the device allows {} MB",
                needs(p, true).0 >> 20,
                limit >> 20
            )));
        }
        self.run(input, width, region, &programs)
    }

    /// The fewest tiles of `region` whose buffers fit the device and the
    /// budget: the whole region, then full-width bands of halving height,
    /// then narrower columns.
    /// `copies`: the input and output go through this stage's own buffers,
    /// which count against the budget; read and written in place, they are
    /// the caller's.
    fn fitting_tiles(
        &self,
        width: usize,
        height: usize,
        region: Region,
        opts: &RenderOptions,
        copies: bool,
    ) -> Result<Vec<Program>> {
        let plan = &self.look.as_ref().ok_or(GpuError::NoPlan)?.plan;
        let limit = max_binding(&self.device.limits());
        let fits = |ps: &[Program]| {
            ps.iter().all(|p| {
                let (largest, total) = needs(p, copies);
                largest <= limit && total <= self.scratch_budget
            })
        };
        let mut tile_w = region.width;
        loop {
            let mut tile_h = region.height;
            loop {
                // Lean programs blur lane by lane, which is slower but
                // needs fewer planes: better than more tiles, each with
                // its margins.
                for lean in [false, true] {
                    let programs = tiles(plan, width, height, region, tile_w, tile_h, opts, lean)?;
                    if fits(&programs) {
                        return Ok(programs);
                    }
                }
                if tile_h <= 64 {
                    break;
                }
                tile_h = tile_h.div_ceil(2);
            }
            if tile_w <= 64 {
                return Err(GpuError::TooLarge(format!(
                    "no 64-pixel tile with its margins fits {} MB per buffer and {} MB in all",
                    limit >> 20,
                    self.scratch_budget >> 20
                )));
            }
            tile_w = tile_w.div_ceil(2);
        }
    }

    /// Runs each tile's program and gathers the region's pixels.
    fn run(
        &mut self,
        input: &[f32],
        width: usize,
        region: Region,
        programs: &[Program],
    ) -> Result<Vec<f32>> {
        let mut out = vec![0.0f32; region.width * region.height * 3];
        self.run_on(
            Source::Cpu { input, width },
            Target::Cpu {
                out: &mut out,
                region,
            },
            programs,
            None,
        )?;
        Ok(out)
    }

    fn run_on(
        &mut self,
        source: Source<'_>,
        mut target: Target<'_>,
        programs: &[Program],
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<bool> {
        self.profile.clear();
        let mut stats = Stats {
            tiles: programs.len(),
            ..Stats::default()
        };
        for (index, p) in programs.iter().enumerate() {
            match self.run_tile(
                p,
                &source,
                &mut target,
                &mut stats,
                cancelled,
                index + 1 == programs.len(),
            ) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) => {
                    // A buffer from a failed render must not be reused.
                    self.scratch = Scratch::default();
                    return Err(e);
                }
            }
        }
        stats.scratch_bytes = self.scratch.bytes();
        self.stats = stats;
        Ok(true)
    }

    fn run_tile(
        &mut self,
        p: &Program,
        source: &Source<'_>,
        target: &mut Target<'_>,
        stats: &mut Stats,
        cancelled: Option<&dyn Fn() -> bool>,
        last_tile: bool,
    ) -> Result<bool> {
        if cancelled.is_some_and(|check| check()) {
            return Ok(false);
        }
        let look = self.look.as_ref().ok_or(GpuError::NoPlan)?;
        let device = &self.device;
        let [c0, .., c4] = p.crops;
        let plane_bytes = p.plane_len() as u64 * 4;
        let s = &mut self.scratch;
        let scopes = Scopes::push(device);
        while s.planes.len() < p.planes {
            s.planes.push(Kept::default());
        }
        let storage = wgpu::BufferUsages::STORAGE;
        for k in s.planes.iter_mut().take(p.planes) {
            k.get(device, "film plane", plane_bytes, storage);
        }
        let in_bytes = (c0.w * c0.h * 12) as u64;
        let out_bytes = (c4.w * c4.h * 12) as u64;
        if let Source::Cpu { .. } = source {
            s.input.get(
                device,
                "film input",
                in_bytes,
                storage | wgpu::BufferUsages::COPY_DST,
            );
        }
        if let Target::Cpu { .. } = target {
            s.output.get(
                device,
                "film output",
                out_bytes,
                storage | wgpu::BufferUsages::COPY_SRC,
            );
            s.readback.get(
                device,
                "film readback",
                out_bytes,
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            );
        }
        let params_bytes = (p.dispatches.len() * PASS_BYTES) as u64;
        s.params.get(
            device,
            "film passes",
            params_bytes,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let input_buf = match source {
            Source::Cpu { .. } => s.input.0.as_ref().expect("made"),
            Source::Gpu(buffer) => *buffer,
        };
        let output_buf = match target {
            Target::Cpu { .. } => s.output.0.as_ref().expect("made"),
            Target::Gpu(buffer) => *buffer,
        };
        let params = s.params.0.as_ref().expect("made");

        let t0 = Instant::now();
        if let Source::Cpu { input, width } = source {
            upload_crop(&self.queue, input_buf, input, *width, c0);
        }
        let words: Vec<u32> = p
            .dispatches
            .iter()
            .flat_map(|d| d.params.iter().copied())
            .collect();
        self.queue
            .write_buffer(params, 0, bytemuck::cast_slice(&words));
        stats.upload += t0.elapsed();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("film stage"),
        });
        {
            let groups: Vec<wgpu::BindGroup> = p
                .dispatches
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let pipe = &self.pipelines[&d.entry];
                    let plane = |slot: Slot, dummy: usize| match slot {
                        Slot::Plane(k) => s.planes[k].0.as_ref().expect("made").as_entire_binding(),
                        Slot::Unused => self.dummies[dummy].as_entire_binding(),
                    };
                    let entries: Vec<wgpu::BindGroupEntry> = d
                        .entry
                        .bindings()
                        .iter()
                        .map(|&b| wgpu::BindGroupEntry {
                            binding: b.number(),
                            resource: match b {
                                Binding::Tables => look.tables.as_entire_binding(),
                                Binding::Look => look.uniform.as_entire_binding(),
                                Binding::Pass => {
                                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                        buffer: params,
                                        offset: (i * PASS_BYTES) as u64,
                                        size: wgpu::BufferSize::new(PASS_BYTES as u64),
                                    })
                                }
                                Binding::Input => input_buf.as_entire_binding(),
                                Binding::Output => output_buf.as_entire_binding(),
                                Binding::Read(k) => plane(d.reads[k as usize], k as usize),
                                Binding::Write(k) => plane(d.writes[k as usize], 6 + k as usize),
                            },
                        })
                        .collect();
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(d.entry.name()),
                        layout: &pipe.layout,
                        entries: &entries,
                    })
                })
                .collect();
            if let Some(cancelled) = cancelled {
                const DISPATCHES_PER_BATCH: usize = 8;
                let started = Instant::now();
                let batches = p
                    .dispatches
                    .chunks(DISPATCHES_PER_BATCH)
                    .zip(groups.chunks(DISPATCHES_PER_BATCH));
                let batch_count = batches.len();
                for (index, (dispatches, groups)) in batches.enumerate() {
                    if cancelled() {
                        scopes.check()?;
                        return Ok(false);
                    }
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        for (d, group) in dispatches.iter().zip(groups) {
                            pass.set_pipeline(&self.pipelines[&d.entry].pipeline);
                            pass.set_bind_group(0, group, &[]);
                            let [x, y, z] = d.workgroups;
                            pass.dispatch_workgroups(x, y, z);
                        }
                    }
                    let submission_index = self.queue.submit([encoder.finish()]);
                    // Nothing else heavy follows this batch. Let the caller
                    // queue the output conversion and final frame behind it.
                    if last_tile && index + 1 == batch_count {
                        break;
                    }
                    device
                        .poll(wgpu::PollType::Wait {
                            submission_index: Some(submission_index),
                            timeout: None,
                        })
                        .map_err(|e| GpuError::Device(e.to_string()))?;
                }
                scopes.check()?;
                stats.gpu += started.elapsed();
                stats.dispatches += p.dispatches.len();
                return Ok(!cancelled());
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("film stage"),
                timestamp_writes: None,
            });
            if self.profiling {
                drop(pass);
                let mut started = Instant::now();
                for (d, group) in p.dispatches.iter().zip(&groups) {
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(&self.pipelines[&d.entry].pipeline);
                        pass.set_bind_group(0, group, &[]);
                        let [x, y, z] = d.workgroups;
                        pass.dispatch_workgroups(x, y, z);
                    }
                    self.queue.submit([encoder.finish()]);
                    device
                        .poll(wgpu::PollType::wait_indefinitely())
                        .map_err(|e| GpuError::Device(e.to_string()))?;
                    self.profile.push((d.entry, started.elapsed()));
                    started = Instant::now();
                }
                pass = encoder.begin_compute_pass(&Default::default());
            }
            for (d, group) in p.dispatches.iter().zip(&groups).filter(|_| !self.profiling) {
                pass.set_pipeline(&self.pipelines[&d.entry].pipeline);
                pass.set_bind_group(0, group, &[]);
                let [x, y, z] = d.workgroups;
                pass.dispatch_workgroups(x, y, z);
            }
        }
        let t1 = Instant::now();
        let Target::Cpu { out, region } = target else {
            // The output stays on the GPU: submitted, not waited for.
            self.queue.submit([encoder.finish()]);
            scopes.check()?;
            stats.gpu += t1.elapsed();
            stats.dispatches += p.dispatches.len();
            return Ok(true);
        };
        let readback = s.readback.0.as_ref().expect("made");
        encoder.copy_buffer_to_buffer(output_buf, 0, readback, 0, out_bytes);
        self.queue.submit([encoder.finish()]);
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Device(e.to_string()))?;
        scopes.check()?;
        stats.gpu += t1.elapsed();
        stats.dispatches += p.dispatches.len();
        let out_stride = region.width;
        let at = ((c4.y - region.y) * region.width + (c4.x - region.x)) * 3;
        let out = &mut out[at..];

        let t2 = Instant::now();
        let slice = readback.slice(..out_bytes);
        let (sender, receiver) = mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = sender.send(r);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Device(e.to_string()))?;
        receiver
            .recv()
            .map_err(|e| GpuError::Device(e.to_string()))?
            .map_err(|e| GpuError::Device(e.to_string()))?;
        {
            let mapped = slice
                .get_mapped_range()
                .map_err(|e| GpuError::Device(e.to_string()))?;
            let values: &[f32] = bytemuck::cast_slice(&mapped);
            for (y, row) in values.chunks_exact(c4.w * 3).take(c4.h).enumerate() {
                out[y * out_stride * 3..y * out_stride * 3 + c4.w * 3].copy_from_slice(row);
            }
        }
        readback.unmap();
        stats.readback += t2.elapsed();
        Ok(true)
    }
}

fn check_input(input: &[f32], width: usize, height: usize) -> Result<()> {
    if width.checked_mul(height).and_then(|n| n.checked_mul(3)) != Some(input.len()) {
        return Err(GpuError::Model(film_model::Error::Parameter(
            "the input must hold width × height RGB values".into(),
        )));
    }
    Ok(())
}

/// The programs of `region` cut into tiles of at most `tile_w` ×
/// `tile_h` (`lean`: see [`Plan::gpu_program_with`]).
#[allow(clippy::too_many_arguments)]
fn tiles(
    plan: &Plan,
    width: usize,
    height: usize,
    region: Region,
    tile_w: usize,
    tile_h: usize,
    opts: &RenderOptions,
    lean: bool,
) -> Result<Vec<Program>> {
    let mut out = Vec::new();
    for y in (region.y..region.y + region.height).step_by(tile_h) {
        for x in (region.x..region.x + region.width).step_by(tile_w) {
            let tile = Region {
                x,
                y,
                width: tile_w.min(region.x + region.width - x),
                height: tile_h.min(region.y + region.height - y),
            };
            out.push(plan.gpu_program_with(width, height, tile, opts, lean)?);
        }
    }
    Ok(out)
}

/// Writes the input crop into the input buffer, interleaved, rows packed.
fn upload_crop(queue: &wgpu::Queue, buffer: &wgpu::Buffer, input: &[f32], width: usize, c0: Rect) {
    if c0.x == 0 && c0.w == width {
        let rows = &input[c0.y * width * 3..(c0.y + c0.h) * width * 3];
        queue.write_buffer(buffer, 0, bytemuck::cast_slice(rows));
        return;
    }
    let mut packed = Vec::with_capacity(c0.w * c0.h * 3);
    for y in c0.y..c0.y + c0.h {
        packed.extend_from_slice(&input[(y * width + c0.x) * 3..(y * width + c0.x + c0.w) * 3]);
    }
    queue.write_buffer(buffer, 0, bytemuck::cast_slice(&packed));
}

/// A headless high-performance device with the adapter's own limits (for
/// tests, benchmarks and tools; the app passes its own device). `None`
/// without a GPU.
pub fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("film stage"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            })
            .await
            .ok()
    })
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;

    /// A buffer the device refuses comes back as an error, not a panic, and
    /// is not kept: the next render works again.
    #[test]
    fn a_failed_buffer_is_an_error_and_is_not_kept() {
        let Some((device, queue)) = headless_device() else {
            support::no_device("no GPU adapter");
            return;
        };
        let mut gpu = FilmGpu::new(device, queue).unwrap();
        gpu.set_plan(&support::plan(true)).unwrap();
        let (w, h) = (64, 48);
        let img = support::scene(w, h);
        let opts = RenderOptions {
            pixel_pitch_um: 8.0,
            seed: 2,
        };
        let good = gpu.render(&img, w, h, &opts).unwrap();

        // An input buffer over the device's size limit is invalid, but big
        // enough that the next render would reuse it.
        let too_big = gpu.device.limits().max_buffer_size.saturating_add(16);
        let scopes = Scopes::push(&gpu.device);
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        gpu.scratch
            .input
            .get(&gpu.device, "too big", too_big, usage);
        assert!(scopes.check().is_err());

        let err = gpu.render(&img, w, h, &opts).unwrap_err();
        assert!(matches!(err, GpuError::Device(_)), "{err}");
        assert_eq!(gpu.scratch.bytes(), 0);
        assert_eq!(gpu.render(&img, w, h, &opts).unwrap(), good);
    }

    /// A window from and to GPU buffers (RGBA, rows longer than the
    /// window) gives the pixels of the CPU-copy path, in one tile or in
    /// several: exactly in the same tiles. The caller's buffers do not
    /// count against the scratch budget, so it can take fewer tiles.
    #[test]
    fn a_window_on_the_gpu_matches_the_copied_window() {
        use wgpu::util::DeviceExt;
        let Some((device, queue)) = headless_device() else {
            support::no_device("no GPU adapter");
            return;
        };
        let mut gpu = FilmGpu::new(device.clone(), queue.clone()).unwrap();
        gpu.set_plan(&support::plan(true)).unwrap();
        let (w, h) = (300, 200);
        let img = support::scene(w, h);
        let opts = RenderOptions {
            pixel_pitch_um: 40.0,
            seed: 2,
        };
        let origin = (37, 11);
        let row = (w + 5) * 4;
        let rgba: Vec<f32> = (0..h)
            .flat_map(|y| {
                let img = &img;
                (0..row / 4).flat_map(move |x| match x < w {
                    true => {
                        let i = (y * w + x) * 3;
                        [img[i], img[i + 1], img[i + 2], 0.0]
                    }
                    false => [f32::NAN; 4],
                })
            })
            .collect();
        let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&rgba),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * h * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: output.size(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.render_window(&img, w, h, origin, &opts).unwrap();
        let whole = gpu.stats().scratch_bytes;
        gpu.scratch = Scratch::default();
        for (budget, copied_tiles, gpu_tiles) in [
            (DEFAULT_SCRATCH_BUDGET, false, false),
            (whole * 2 / 3, true, false),
            (whole / 3, true, true),
        ] {
            gpu.scratch_budget = budget;
            let copied = gpu.render_window(&img, w, h, origin, &opts).unwrap();
            let tiles = gpu.stats().tiles;
            assert_eq!(tiles > 1, copied_tiles, "budget {budget}");
            let image = |buffer| GpuImage {
                buffer,
                row,
                channels: 4,
            };
            gpu.render_window_on_gpu(image(&input), image(&output), w, h, origin, &opts)
                .unwrap();
            let gpu_tiles_now = gpu.stats().tiles;
            assert_eq!(gpu_tiles_now > 1, gpu_tiles, "budget {budget}");
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output.size());
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let on_gpu: Vec<f32> = {
                let mapped = readback.slice(..).get_mapped_range().unwrap();
                let values: &[f32] = bytemuck::cast_slice(&mapped);
                (0..h)
                    .flat_map(|y| (0..w).map(move |x| (y, x)))
                    .flat_map(|(y, x)| {
                        let i = y * row + x * 4;
                        assert_eq!(values[i + 3], 1.0);
                        [values[i], values[i + 1], values[i + 2]]
                    })
                    .collect()
            };
            readback.unmap();
            if gpu_tiles_now == tiles {
                assert_eq!(on_gpu, copied, "budget {budget}");
            } else {
                let worst = on_gpu
                    .iter()
                    .zip(&copied)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(worst < 5e-5, "budget {budget}: {worst}");
            }
        }
    }
}
