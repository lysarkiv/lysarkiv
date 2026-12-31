//! The film stage (#479) in an export. The film renders the whole output at
//! once, so the strips stop before it: each output pixel's final pass up to
//! the tone and colour controls is kept, the film renders the lot (on the
//! GPU, or the CPU when the GPU refuses), and the final pass after it
//! finishes every pixel. Without an installed film stage (a build without
//! the `film` feature) the export renders as before film existed; a look
//! the installed stage cannot plan (unknown, or its data missing) fails the
//! export with [`RenderError::Film`] rather than dropping the film.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use develop_pyramid::{Affine, FinalParams};
use image_domain::{Dimensions, GrainPlan, OutputSpace, PreparedTone, Vignettes};
use viewport_renderer::PixelAt;
use viewport_renderer::film::{
    FilmGeometry, FilmRenderer, FilmRequest, after_film_at, before_film, before_film_at,
    film_renderer, lut_after_film, render_film,
};

use crate::RenderError;

/// The film's input as a render would hand it to the film: scene-linear
/// pixels after the Light controls, and where they sit on the film.
#[cfg_attr(not(feature = "film"), allow(dead_code))]
pub(crate) struct FilmInput {
    pub input: Vec<f32>,
    pub width: usize,
    pub height: usize,
    pub origin: (usize, usize),
    pub seed: u32,
    pub pitch_um: f64,
    pub full_pitch_um: f64,
}

thread_local! {
    /// While set, a render on this thread keeps its film input here and
    /// skips the film ([`tap_film_input`]).
    static TAP: std::cell::RefCell<Option<Option<FilmInput>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `render` (on this thread) and returns the input its film stage
/// was handed, without rendering the film: the film match measures the
/// film on it itself. `None` when the render had no film.
#[cfg_attr(not(feature = "film"), allow(dead_code))]
pub(crate) fn tap_film_input<T>(render: impl FnOnce() -> T) -> (T, Option<FilmInput>) {
    TAP.with(|tap| *tap.borrow_mut() = Some(None));
    let result = render();
    let input = TAP.with(|tap| tap.borrow_mut().take().flatten());
    (result, input)
}

/// An export's film: its geometry and the pixels gathered for it.
pub(crate) struct FilmFinish {
    geometry: FilmGeometry,
    renderer: Arc<dyn FilmRenderer>,
    /// The space the film encodes its display values in.
    output_space: OutputSpace,
    output: Dimensions,
    to_frame: Affine,
    tone: PreparedTone,
    before: Vignettes,
    input: Mutex<Vec<f32>>,
    /// Each pixel's developed-frame point, for the grain (#265).
    stored: Option<Mutex<Vec<[f64; 2]>>>,
}

impl FilmFinish {
    /// The film of `final_pass` over an output of `output` pixels, each
    /// `footprint` developed pixels wide, placed in the framed photo by
    /// `to_frame`; `None` without a film look or without a film stage in
    /// this build.
    pub(crate) fn new(
        final_pass: &FinalParams,
        vignettes: &Vignettes,
        output_space: OutputSpace,
        output: Dimensions,
        to_frame: Affine,
        footprint: f64,
    ) -> Result<Option<Self>, RenderError> {
        let (Some(field), Some(renderer)) = (vignettes.film_field(), film_renderer()) else {
            return Ok(None);
        };
        // The film frame (the framed photo) in output pixels: the output
        // is the film's window, so a crop render sees only the crop.
        let [sx, _, _, sy, ex, ey] = to_frame.coefficients();
        let [x0, y0, x1, y1] = field.frame;
        let frame = [
            (x0 - ex) / sx,
            (y0 - ey) / sy,
            (x1 - ex) / sx,
            (y1 - ey) / sy,
        ];
        let size = (
            (frame[2] - frame[0]).round().max(1.0) as usize,
            (frame[3] - frame[1]).round().max(1.0) as usize,
        );
        let origin = (
            (-frame[0]).round().max(0.0) as usize,
            (-frame[1]).round().max(0.0) as usize,
        );
        let pitch_um = field.pitch_um(footprint);
        renderer
            .margin(field.key, pitch_um)
            .map_err(|error| RenderError::Film(error.to_string()))?;
        let geometry = FilmGeometry {
            field,
            frame_origin: (-(origin.0 as f64), -(origin.1 as f64)),
            scale: 1.0,
            draft: 1,
            size,
            window: [
                origin.0,
                origin.1,
                output.width() as usize,
                output.height() as usize,
            ],
            pitch_um,
            full_pitch_um: field.pitch_um(1.0),
        };
        let pixels = output.width() as usize * output.height() as usize;
        Ok(Some(Self {
            geometry,
            renderer,
            output_space,
            output,
            to_frame,
            tone: final_pass.tone.prepare_for(final_pass.tone_curve),
            before: before_film(vignettes),
            input: Mutex::new(vec![0.0; pixels * 3]),
            stored: vignettes
                .grain_field()
                .map(|_| Mutex::new(vec![[f64::NAN; 2]; pixels])),
        }))
    }

    /// Keeps output pixels `(u, v)`: their scene-linear pixel (after the
    /// linear and spatial stages) and their developed-frame point, through
    /// the final pass up to the film.
    pub(crate) fn put(
        &self,
        final_pass: &FinalParams,
        pixels: impl Iterator<Item = ((u32, u32), [f32; 3], Option<(f64, f64)>)>,
    ) -> Result<(), RenderError> {
        let width = self.output.width() as usize;
        let kept: Vec<_> = pixels
            .map(|((u, v), linear, stored)| {
                let adjusted = before_film_at(
                    linear,
                    final_pass.exposure_scale,
                    &self.tone,
                    &self.before,
                    stored,
                    final_pass.profile.as_ref(),
                )
                .0;
                (v as usize * width + u as usize, adjusted, stored)
            })
            .collect();
        {
            let mut input = self.input.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (at, adjusted, _) in &kept {
                input[at * 3..at * 3 + 3].copy_from_slice(adjusted);
            }
        }
        if let Some(stored) = &self.stored {
            let mut stored = stored.lock().map_err(|_| RenderError::WorkerPanicked)?;
            for (at, _, point) in kept {
                if let Some((x, y)) = point {
                    stored[at] = [x, y];
                }
            }
        }
        Ok(())
    }

    /// Renders the film and finishes every pixel: 8-bit RGB, row by row,
    /// and the time it took. `grain_at` plans the grain (#265) at an output
    /// pixel centre.
    pub(crate) fn finish(
        self,
        final_pass: &FinalParams,
        vignettes: &Vignettes,
        workers: usize,
        grain_at: impl Fn((f64, f64)) -> Option<GrainPlan> + Sync,
    ) -> Result<(Vec<u8>, Duration), RenderError> {
        let started = Instant::now();
        let input = self
            .input
            .into_inner()
            .map_err(|_| RenderError::WorkerPanicked)?;
        let stored = self
            .stored
            .map(Mutex::into_inner)
            .transpose()
            .map_err(|_| RenderError::WorkerPanicked)?;
        let (width, height) = (self.output.width() as usize, self.output.height() as usize);
        let tapped = TAP.with(|tap| {
            let mut tap = tap.borrow_mut();
            let slot = tap.as_mut()?;
            let request = self.geometry.request(&input);
            *slot = Some(FilmInput {
                input: input.clone(),
                width: request.width,
                height: request.height,
                origin: request.origin,
                seed: request.seed,
                pitch_um: request.pitch_um,
                full_pitch_um: request.full_pitch_um,
            });
            Some(())
        });
        if tapped.is_some() {
            return Ok((vec![0; width * height * 3], started.elapsed()));
        }
        let request = FilmRequest {
            output: self.output_space,
            ..self.geometry.request(&input)
        };
        let (film, _) = render_film(self.renderer.as_ref(), None, &request)
            .map_err(|error| RenderError::Film(error.to_string()))?;
        drop(input);
        let lut = lut_after_film(final_pass.lut).and_then(|lut| lut.prepare(final_pass.tone_curve));
        let curves = final_pass.curves.map(|curves| curves.table());
        let grading = final_pass.grading.map(|grading| grading.prepare());
        let rows = |range: std::ops::Range<usize>| -> Vec<u8> {
            let mut out = Vec::with_capacity(range.len() * width * 3);
            for v in range {
                for u in 0..width {
                    let at = v * width + u;
                    let centre = (u as f64 + 0.5, v as f64 + 0.5);
                    let stored = stored
                        .as_ref()
                        .map(|stored| stored[at])
                        .filter(|[x, _]| !x.is_nan())
                        .map(|[x, y]| (x, y));
                    let grain = stored.and_then(|_| grain_at(centre));
                    out.extend_from_slice(&after_film_at(
                        [film[at * 3], film[at * 3 + 1], film[at * 3 + 2]],
                        lut.as_ref(),
                        curves.as_ref(),
                        grading.as_ref(),
                        vignettes,
                        PixelAt {
                            stored,
                            frame: self.to_frame.apply(centre),
                        },
                        grain.as_ref(),
                        [0.0; 3],
                    ));
                }
            }
            out
        };
        let workers = workers.clamp(1, height.max(1));
        let band = height.div_ceil(workers).max(1);
        let rgb = std::thread::scope(|scope| {
            let bands: Vec<_> = (0..height)
                .step_by(band)
                .map(|top| {
                    let rows = &rows;
                    scope.spawn(move || rows(top..(top + band).min(height)))
                })
                .collect();
            bands
                .into_iter()
                .map(|band| band.join().map_err(|_| RenderError::WorkerPanicked))
                .collect::<Result<Vec<_>, _>>()
        })?
        .concat();
        Ok((rgb, started.elapsed()))
    }
}
