//! The film stage (#479) in the final pass. The final pass splits around
//! it: everything up to the tone and colour controls runs first, on the
//! film frame's pixels (scene-linear Rec. 709, clipped to non-negative);
//! the film renders that whole window at once (it blurs and draws grain,
//! so it is not per pixel); then the LUT, the Tone Curve, Colour Grading,
//! the post-crop vignette, grain (#265) and the Masks tool's overlay finish
//! each pixel from the film's display values. The film replaces the
//! display step: the process's base curve and the camera profile's
//! LookTable and tone curve.
//!
//! The film itself (film-model and film-gpu, with the film data) is
//! installed by the build ([`install_film_renderer`]); without one, a view
//! with a film look composes as if it had none.

use std::sync::{Arc, PoisonError, RwLock};

use image_domain::{
    CurveTable, FilmField, GrainPlan, LookLut, LutInput, OutputSpace, PreparedGrading, PreparedLut,
    PreparedTone, ProfileStage, Vignettes,
};

use crate::reference::{PixelAt, quantize};
pub use crate::tiled::{FilmCachePolicy, FilmStats, film_reach};

/// One film render: a window of the film frame.
#[derive(Clone, Copy, Debug)]
pub struct FilmRequest<'a> {
    /// The look ([`image_domain::FilmEdit::key`]).
    pub key: u64,
    /// The photo's grain seed.
    pub seed: u32,
    /// The window's scene-linear Rec. 709 RGB, non-negative, row by row.
    pub input: &'a [f32],
    pub width: usize,
    pub height: usize,
    /// The window's top-left pixel in the film frame, so the grain is
    /// drawn at frame positions.
    pub origin: (usize, usize),
    /// The film's pixel pitch, micrometres.
    pub pitch_um: f64,
    /// The full-size render's pitch: a coarser render draws the grain as
    /// the full-size grain looks shrunk (`Plan::match_preview_grain`).
    pub full_pitch_um: f64,
    /// The space the film's display values are encoded in: sRGB, or
    /// Display P3 for an export that keeps the slide's wider colours.
    pub output: OutputSpace,
}

/// One film render that stays on the GPU: a window of the film frame, from
/// one buffer to another on the compositor's device. Both hold RGBA `f32`
/// pixels, row by row; the input's alpha is not read, the output's is 1.
#[derive(Clone, Copy, Debug)]
pub struct FilmGpuRequest<'a> {
    /// The compositor's own number, unique in the process: wgpu tells two
    /// devices of different instances apart only by an id that can be the
    /// same, and the buffers must stay on their own device.
    pub device_id: u64,
    pub key: u64,
    pub seed: u32,
    /// The window's scene-linear Rec. 709 RGB, non-negative.
    pub input: &'a wgpu::Buffer,
    /// Floats from one input row to the next.
    pub input_row: usize,
    /// Gets the film's sRGB-encoded Rec. 709 RGB.
    pub output: &'a wgpu::Buffer,
    /// Floats from one output row to the next.
    pub output_row: usize,
    pub width: usize,
    pub height: usize,
    pub origin: (usize, usize),
    pub pitch_um: f64,
    pub full_pitch_um: f64,
}

/// Why a film render failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilmError {
    /// The GPU cannot render it (no device, out of memory, too large); the
    /// CPU can.
    Refused(String),
    /// It cannot render at all (unknown look, unreadable data).
    Failed(String),
}

impl std::fmt::Display for FilmError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(formatter, "the GPU refused the film: {reason}"),
            Self::Failed(reason) => write!(formatter, "the film did not render: {reason}"),
        }
    }
}

/// Where a film render ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmPath {
    Gpu,
    Cpu,
}

/// The film stage, as the build provides it. Outputs are sRGB-encoded
/// Rec. 709 RGB, row by row, the input's size.
pub trait FilmRenderer: Send + Sync {
    /// The pixels the look's blurs reach at `pitch_um` (the margin a
    /// window keeps around the part it shows); [`FilmError::Failed`] when
    /// the look is unknown or its data cannot load, so it cannot render.
    fn margin(&self, key: u64, pitch_um: f64) -> Result<usize, FilmError>;

    /// Renders on the CPU.
    fn render_cpu(&self, request: &FilmRequest<'_>) -> Result<Vec<f32>, FilmError>;

    /// Renders on `gpu` (or, with `None`, a device of the renderer's own);
    /// [`FilmError::Refused`] sends the render to the CPU.
    fn render_gpu(
        &self,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
        request: &FilmRequest<'_>,
    ) -> Result<Vec<f32>, FilmError>;

    /// Renders on `device` from and to its buffers, so nothing is copied
    /// through the CPU. The work is submitted to `queue`, not waited for.
    /// [`FilmError::Refused`] (the default) sends the caller to
    /// [`FilmRenderer::render_gpu`] or [`FilmRenderer::render_cpu`].
    fn render_on_gpu(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FilmGpuRequest<'_>,
    ) -> Result<(), FilmError> {
        let _ = (device, queue, request);
        Err(FilmError::Refused(
            "this film stage renders from the CPU".to_owned(),
        ))
    }

    /// Whether this renderer can yield the shared GPU queue between
    /// submissions. Other renderers retain their synchronous path.
    fn can_interrupt_gpu(&self) -> bool {
        false
    }

    /// Runs on a worker. `false` means the window was abandoned and its
    /// output is incomplete. Implementations may submit only one piece
    /// before giving other users of the queue a chance to run.
    fn render_on_gpu_interruptible(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FilmGpuRequest<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, FilmError> {
        let _ = (device, queue, request, cancelled);
        Err(FilmError::Refused(
            "this film stage cannot yield the GPU queue".to_owned(),
        ))
    }
}

static RENDERER: RwLock<Option<Arc<dyn FilmRenderer>>> = RwLock::new(None);

/// Installs (or, with `None`, removes) the build's film stage.
pub fn install_film_renderer(renderer: Option<Arc<dyn FilmRenderer>>) {
    *RENDERER.write().unwrap_or_else(PoisonError::into_inner) = renderer;
}

/// The installed film stage.
pub fn film_renderer() -> Option<Arc<dyn FilmRenderer>> {
    RENDERER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Renders on the GPU, then on the CPU if the GPU refuses.
pub fn render_film(
    renderer: &dyn FilmRenderer,
    gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
    request: &FilmRequest<'_>,
) -> Result<(Vec<f32>, FilmPath), FilmError> {
    match renderer.render_gpu(gpu, request) {
        Ok(rgb) => Ok((rgb, FilmPath::Gpu)),
        Err(FilmError::Refused(_)) => renderer.render_cpu(request).map(|rgb| (rgb, FilmPath::Cpu)),
        Err(error) => Err(error),
    }
}

/// The film pixels a draft renders at most, where it can: about 1.2 MP
/// takes some 20 ms on an M2 Ultra, so a drag stays interactive however
/// big the window.
pub const DRAFT_PIXELS: usize = 1_200_000;

/// How many times coarser a draft renders a film window of `pixels` at
/// full quality: the smallest factor within [`DRAFT_PIXELS`], from 1 (a
/// small window drafts at full quality) to 4.
pub fn draft_factor(pixels: usize) -> usize {
    (1..4)
        .find(|factor| pixels <= DRAFT_PIXELS * factor * factor)
        .unwrap_or(4)
}

/// The film stage over one view: its frame, its grid and the window of
/// the grid to render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmGeometry {
    pub field: FilmField,
    /// The frame's top-left corner in drawn pixels.
    pub frame_origin: (f64, f64),
    /// Drawn pixels per film pixel (1, or more when zoomed past 1:1, so
    /// the film never renders finer than the developed pixels, and `draft`
    /// times that in a draft).
    pub scale: f64,
    /// How many times coarser than full quality the film renders: 1, or
    /// more in a draft ([`draft_factor`]).
    pub draft: usize,
    /// The film frame's size in film pixels.
    pub size: (usize, usize),
    /// The window `[x, y, width, height]` in film pixels: what is drawn,
    /// with the look's margin, within the frame.
    pub window: [usize; 4],
    pub pitch_um: f64,
    pub full_pitch_um: f64,
}

impl FilmGeometry {
    /// The film over drawn pixels `stored_per_drawn` developed pixels
    /// wide, drawing `drawn` (`[x0, y0, x1, y1]`, `None`: all the frame);
    /// `None` when the frame is empty, nothing of it is drawn or the
    /// renderer cannot render the look (a preview then shows the photo
    /// without it, and the settings' film status says why).
    pub fn new(
        field: FilmField,
        stored_per_drawn: f64,
        drawn: Option<[f64; 4]>,
        renderer: &dyn FilmRenderer,
    ) -> Option<Self> {
        let full = Self::at(field, stored_per_drawn, drawn, renderer, 1)?;
        if !field.draft {
            return Some(full);
        }
        let draft = draft_factor(full.window[2] * full.window[3]);
        if draft == 1 {
            return Some(full);
        }
        Self::at(field, stored_per_drawn, drawn, renderer, draft).or(Some(full))
    }

    /// The same at full quality, whether or not `field` is a draft.
    pub fn full_quality(
        field: FilmField,
        stored_per_drawn: f64,
        drawn: Option<[f64; 4]>,
        renderer: &dyn FilmRenderer,
    ) -> Option<Self> {
        Self::at(field, stored_per_drawn, drawn, renderer, 1)
    }

    fn at(
        field: FilmField,
        stored_per_drawn: f64,
        drawn: Option<[f64; 4]>,
        renderer: &dyn FilmRenderer,
        draft: usize,
    ) -> Option<Self> {
        let [fx0, fy0, x1, y1] = field.frame;
        // The film's grid starts on a whole screen pixel, so at 1:1 each
        // film pixel is one screen pixel. A frame that starts part way into
        // a pixel (most Fit views) would otherwise be resampled twice, into
        // the film's grid and back, which visibly softens the preview.
        let (x0, y0) = (fx0.round(), fy0.round());
        let zoom = if stored_per_drawn > 0.0 && stored_per_drawn < 1.0 {
            1.0 / stored_per_drawn
        } else {
            1.0
        };
        // A draft's film pixels are `draft` times as wide, with the pitch to
        // match, so it looks the same apart from fine detail.
        let scale = zoom * draft as f64;
        let size = (
            ((x1 - x0) / scale).round().max(0.0) as usize,
            ((y1 - y0) / scale).round().max(0.0) as usize,
        );
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        let pitch_um = field.pitch_um(stored_per_drawn * scale);
        let full_pitch_um = field.pitch_um(1.0);
        let margin = renderer.margin(field.key, pitch_um).ok()? as f64;
        let [dx0, dy0, dx1, dy1] = drawn.unwrap_or([x0, y0, x1, y1]);
        let left = ((dx0.max(x0) - x0) / scale - margin).floor().max(0.0) as usize;
        let top = ((dy0.max(y0) - y0) / scale - margin).floor().max(0.0) as usize;
        let right = (((dx1.min(x1) - x0) / scale + margin).ceil().max(0.0) as usize).min(size.0);
        let bottom = (((dy1.min(y1) - y0) / scale + margin).ceil().max(0.0) as usize).min(size.1);
        (right > left && bottom > top).then_some(Self {
            field,
            frame_origin: (x0, y0),
            scale,
            draft,
            size,
            window: [left, top, right - left, bottom - top],
            pitch_um,
            full_pitch_um,
        })
    }

    /// The drawn point at the centre of window pixel `(x, y)`.
    pub fn drawn_centre(&self, x: usize, y: usize) -> (f64, f64) {
        (
            self.frame_origin.0 + (self.window[0] as f64 + x as f64 + 0.5) * self.scale,
            self.frame_origin.1 + (self.window[1] as f64 + y as f64 + 0.5) * self.scale,
        )
    }

    /// Drawn pixels → window pixels: `[scale, origin x, origin y]`, so
    /// window = (drawn − origin) / scale − 0.5 at pixel centres.
    pub fn uniform(&self) -> [f32; 8] {
        let (ox, oy) = self.drawn_centre(0, 0);
        [
            2.0,
            self.scale as f32,
            (ox - 0.5 * self.scale) as f32,
            (oy - 0.5 * self.scale) as f32,
            self.window[2] as f32,
            self.window[3] as f32,
            0.0,
            0.0,
        ]
    }

    /// The film's request for `input`, the window's pixels.
    pub fn request<'a>(&self, input: &'a [f32]) -> FilmRequest<'a> {
        FilmRequest {
            key: self.field.key,
            seed: self.field.seed,
            input,
            width: self.window[2],
            height: self.window[3],
            origin: (self.window[0], self.window[1]),
            pitch_um: self.pitch_um,
            full_pitch_um: self.full_pitch_um,
            output: OutputSpace::Srgb,
        }
    }

    /// The film's request from and to GPU buffers (see
    /// [`FilmGpuRequest`]).
    pub fn gpu_request<'a>(
        &self,
        device_id: u64,
        input: &'a wgpu::Buffer,
        input_row: usize,
        output: &'a wgpu::Buffer,
        output_row: usize,
    ) -> FilmGpuRequest<'a> {
        FilmGpuRequest {
            device_id,
            key: self.field.key,
            seed: self.field.seed,
            input,
            input_row,
            output,
            output_row,
            width: self.window[2],
            height: self.window[3],
            origin: (self.window[0], self.window[1]),
            pitch_um: self.pitch_um,
            full_pitch_um: self.full_pitch_um,
        }
    }

    /// The film's value at drawn point `point`, bilinear between window
    /// pixel centres and clamped to the window, as the GPU samples it.
    pub fn sample(&self, film: &[f32], point: (f64, f64)) -> [f32; 3] {
        let (ox, oy) = self.drawn_centre(0, 0);
        let fx = ((point.0 - ox) / self.scale) as f32;
        let fy = ((point.1 - oy) / self.scale) as f32;
        let (w, h) = (self.window[2], self.window[3]);
        let (bx, by) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - bx, fy - by);
        let texel = |dx: i64, dy: i64| -> [f32; 3] {
            let x = (bx as i64 + dx).clamp(0, w as i64 - 1) as usize;
            let y = (by as i64 + dy).clamp(0, h as i64 - 1) as usize;
            let at = (y * w + x) * 3;
            [film[at], film[at + 1], film[at + 2]]
        };
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t);
        let top = mix(texel(0, 0), texel(1, 0), tx);
        let bottom = mix(texel(0, 1), texel(1, 1), tx);
        mix(top, bottom, ty)
    }
}

/// The LUT as it runs after the film: on the film's display values, since
/// a camera-log input has no scene to read once the film has developed it.
pub fn lut_after_film(lut: Option<LookLut>) -> Option<LookLut> {
    lut.map(|lut| LookLut {
        input: LutInput::Display,
        ..lut
    })
}

/// The vignettes the film's input sees: the lens correction and the local
/// masks; the post-crop vignette, the grain, the overlay and the falloff
/// view come after the film.
pub fn before_film(vignettes: &Vignettes) -> Vignettes {
    Vignettes {
        post_crop: None,
        overlay: None,
        grain: None,
        film: None,
        ..*vignettes
    }
}

/// The final pass up to the film on one pixel: the lens correction, the
/// camera profile's scene step, exposure, the local masks and the tone and
/// colour controls, clipped to non-negative except under process 19
/// ([`clip_film_input`]). Also returns the exposed scene the range masks
/// and the overlay read. The CPU twin of `tiled.wgsl`'s pass in film mode 1.
pub fn before_film_at(
    linear: [f32; 3],
    exposure_scale: f32,
    tone: &PreparedTone,
    vignettes: &Vignettes,
    stored: Option<(f64, f64)>,
    profile: Option<&ProfileStage>,
) -> ([f32; 3], [f32; 3]) {
    let linear = match (vignettes.lens, stored) {
        (Some(lens), Some(stored)) => lens.apply(linear, stored),
        _ => linear,
    };
    let scene = linear.map(|channel| channel * exposure_scale);
    let linear = profile.map_or(linear, |profile| profile.scene(linear));
    let exposed = linear.map(|channel| channel * exposure_scale);
    let adjusted = match stored {
        Some(stored) if !vignettes.masks.is_empty() => {
            let (exposed, controls) =
                vignettes
                    .masks
                    .apply_reading(exposed, scene, tone.adjustments(), stored);
            tone.with_controls(&controls).apply(exposed)
        }
        _ => tone.apply(exposed),
    };
    (clip_film_input(adjusted, tone.is_signed()), scene)
}

/// The film input's clip to non-negative ([`before_film_at`]), skipped for
/// signed colour (`keep_sign`, process 19 through
/// [`image_domain::PreparedTone::is_signed`]). The GPU twin is film mode 1
/// in `tiled.wgsl`.
pub fn clip_film_input(signed: [f32; 3], keep_sign: bool) -> [f32; 3] {
    if keep_sign {
        signed
    } else {
        signed.map(|channel| channel.max(0.0))
    }
}

/// The final pass after the film on one pixel: the film's display values
/// through the LUT (display input, [`lut_after_film`]), the Tone Curve,
/// Colour Grading, the post-crop vignette, grain (#265) and the overlay,
/// which reads `scene` ([`before_film_at`]). The CPU twin of `tiled.wgsl`'s
/// pass in film mode 2.
#[allow(clippy::too_many_arguments)]
pub fn after_film_at(
    film: [f32; 3],
    lut: Option<&PreparedLut>,
    curves: Option<&CurveTable>,
    grading: Option<&PreparedGrading>,
    vignettes: &Vignettes,
    at: PixelAt,
    grain: Option<&GrainPlan>,
    scene: [f32; 3],
) -> [u8; 3] {
    let display = film.map(|channel| channel.clamp(0.0, 1.0));
    let mut shown = match lut {
        Some(lut) => lut.apply(display, display),
        None => display,
    };
    if let Some(curves) = curves {
        shown = curves.apply(shown);
    }
    if let Some(grading) = grading {
        shown = grading.apply(shown);
    }
    if let Some(vignette) = vignettes.post_crop {
        shown = vignette.apply_after_film(shown, at.frame);
    }
    if let (Some(grain), Some(stored)) = (grain, at.stored) {
        shown = grain.apply(shown, stored);
    }
    if let (Some(overlay), Some(stored)) = (vignettes.overlay, at.stored) {
        shown = overlay.apply(shown, stored, scene);
    }
    shown.map(quantize)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Margin(usize);

    impl FilmRenderer for Margin {
        fn margin(&self, _: u64, _: f64) -> Result<usize, FilmError> {
            Ok(self.0)
        }
        fn render_cpu(&self, request: &FilmRequest<'_>) -> Result<Vec<f32>, FilmError> {
            Ok(request.input.to_vec())
        }
        fn render_gpu(
            &self,
            _: Option<(&wgpu::Device, &wgpu::Queue)>,
            _: &FilmRequest<'_>,
        ) -> Result<Vec<f32>, FilmError> {
            Err(FilmError::Refused("no GPU in this test".to_owned()))
        }
    }

    fn field() -> FilmField {
        FilmField {
            key: 1,
            seed: 2,
            frame: [100.0, 50.0, 900.0, 650.0],
            stored_long_edge: 6000.0,
            draft: false,
            content: 0,
        }
    }

    #[test]
    fn the_window_is_what_is_drawn_with_the_margin_within_the_frame() {
        // Fit: 7.5 developed pixels per screen pixel, all the frame drawn.
        let fit = FilmGeometry::new(field(), 7.5, None, &Margin(30)).unwrap();
        assert_eq!(fit.scale, 1.0);
        assert_eq!(fit.size, (800, 600));
        assert_eq!(fit.window, [0, 0, 800, 600]);
        assert_eq!(fit.pitch_um, 35_000.0 / 6000.0 * 7.5);
        assert_eq!(fit.full_pitch_um, 35_000.0 / 6000.0);
        // 2:1, part drawn: film pixels are developed pixels, two screen
        // pixels wide.
        let zoomed =
            FilmGeometry::new(field(), 0.5, Some([0.0, 0.0, 500.0, 300.0]), &Margin(30)).unwrap();
        assert_eq!(zoomed.scale, 2.0);
        assert_eq!(zoomed.size, (400, 300));
        assert_eq!(zoomed.window, [0, 0, 200 + 30, 125 + 30]);
        assert_eq!(zoomed.pitch_um, zoomed.full_pitch_um);
        assert_eq!(zoomed.drawn_centre(0, 0), (101.0, 51.0));
        let inner = FilmGeometry::new(
            field(),
            1.0,
            Some([400.0, 300.0, 500.0, 400.0]),
            &Margin(30),
        )
        .unwrap();
        assert_eq!(inner.window, [270, 220, 160, 160]);
        assert!(
            FilmGeometry::new(field(), 1.0, Some([0.0, 0.0, 90.0, 40.0]), &Margin(0)).is_none()
        );
    }

    /// A Fit view puts the frame part way into a screen pixel. The film's
    /// grid still lines up with the screen, so each screen pixel reads one
    /// film pixel, not a blend of four.
    #[test]
    fn the_film_grid_lines_up_with_screen_pixels() {
        let field = FilmField {
            frame: [73.4, 30.3, 1086.8, 789.7],
            ..field()
        };
        for stored_per_drawn in [8.0, 2.0, 1.0] {
            let geometry = FilmGeometry::new(field, stored_per_drawn, None, &Margin(30)).unwrap();
            let [_, _, w, h] = geometry.window;
            assert_eq!((w, h), (1014, 760));
            let film: Vec<f32> = (0..w * h * 3).map(|i| (i % 7) as f32).collect();
            for (x, y) in [(0, 0), (5, 9), (w - 1, h - 1)] {
                let (cx, cy) = geometry.drawn_centre(x, y);
                assert_eq!((cx.fract(), cy.fract()), (0.5, 0.5));
                let at = (y * w + x) * 3;
                assert_eq!(
                    geometry.sample(&film, (cx, cy)),
                    [film[at], film[at + 1], film[at + 2]]
                );
            }
        }
    }

    #[test]
    fn a_refused_gpu_falls_back_to_the_cpu() {
        let geometry = FilmGeometry::new(field(), 7.5, None, &Margin(0)).unwrap();
        let input = vec![0.25; geometry.window[2] * geometry.window[3] * 3];
        let (out, path) = render_film(&Margin(0), None, &geometry.request(&input)).unwrap();
        assert_eq!(path, FilmPath::Cpu);
        assert_eq!(out, input);
    }

    #[test]
    fn sampling_at_pixel_centres_reads_the_pixels() {
        let geometry =
            FilmGeometry::new(field(), 0.5, Some([0.0, 0.0, 500.0, 300.0]), &Margin(0)).unwrap();
        let [_, _, w, h] = geometry.window;
        let film: Vec<f32> = (0..w * h * 3).map(|i| i as f32).collect();
        let at = |x: usize, y: usize| {
            let i = (y * w + x) * 3;
            [film[i], film[i + 1], film[i + 2]]
        };
        assert_eq!(
            geometry.sample(&film, geometry.drawn_centre(3, 4)),
            at(3, 4)
        );
        let between = geometry.sample(&film, (geometry.drawn_centre(3, 4).0 + 1.0, 59.0));
        assert_eq!(between[0], (at(3, 4)[0] + at(4, 4)[0]) / 2.0);
    }
}
