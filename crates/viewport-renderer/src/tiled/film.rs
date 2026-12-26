//! The film stage (#479) in the compositor: the final pass in two passes
//! around the film (see [`crate::film`]). The first composes the film
//! window's pixels up to the tone and colour controls into a float
//! target, read back for the film (film-gpu on this device, or the CPU);
//! the second is the whole final pass with the film's output in place of
//! the display step.

use std::sync::Arc;
use std::time::{Duration, Instant};

use wgpu::util::DeviceExt;

use super::{ComposeView, LETTERBOX, ReferencePlane, TileDraw, TiledCompositor, reference_linear};
use crate::RenderError;
use crate::film::{
    FilmGeometry, FilmPath, FilmRenderer, after_film_at, before_film, before_film_at,
    film_renderer, lut_after_film, render_film,
};
use crate::reference::PixelAt;

/// Which half of the final pass a compose pass runs.
pub(super) enum FilmPass<'a> {
    /// Up to the tone and colour controls, into the film's input.
    Before,
    /// From the film's output (`plane`, placed by `uniform`) on.
    After {
        uniform: [f32; 8],
        plane: &'a wgpu::TextureView,
    },
}

/// The last film output, reused while the film's input and settings stay
/// the same (a slider after the film: LUT, curves, grading, grain).
pub(super) struct FilmCache {
    key: u64,
    seed: u32,
    origin: (usize, usize),
    size: (usize, usize),
    pitch: (u64, u64),
    input: Vec<f32>,
    path: FilmPath,
    plane: wgpu::TextureView,
}

impl FilmCache {
    fn matches(&self, request: &crate::film::FilmRequest<'_>) -> bool {
        self.key == request.key
            && self.seed == request.seed
            && self.origin == request.origin
            && self.size == (request.width, request.height)
            && self.pitch == (request.pitch_um.to_bits(), request.full_pitch_um.to_bits())
            && self.input == request.input
    }
}

/// How the last film frame went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmStats {
    pub path: FilmPath,
    /// The film window, pixels.
    pub window: (usize, usize),
    /// Composing and reading back the film's input.
    pub before: Duration,
    /// The film itself (zero when its last output was reused).
    pub film: Duration,
    /// The last output was reused: nothing before the film changed.
    pub reused: bool,
    /// Film input pixels no drawn plane covered, so the film read black
    /// there. Zero when the caller draws everything [`film_reach`] names.
    pub uncovered: usize,
    /// Uploading its output and composing the frame from it.
    pub after: Duration,
}

/// The film over `view`, if it has a film look the installed renderer
/// can render and any of its frame is drawn.
pub(super) fn film_view(view: &ComposeView) -> Option<(FilmGeometry, Arc<dyn FilmRenderer>)> {
    let field = view.vignettes.film_field()?;
    let renderer = film_renderer()?;
    let geometry = FilmGeometry::new(
        field,
        view.stored_per_screen(),
        Some(view.drawn_rect()),
        renderer.as_ref(),
    )?;
    Some((geometry, renderer))
}

/// The stored pixels the film over `view` reads, `[x0, y0, x1, y1]`: its
/// window with the look's margin, which reaches past what is drawn because
/// the film blurs. A caller must draw planes over all of it, or the film
/// reads black at the edges ([`FilmStats::uncovered`]). `None` without a
/// film look the installed renderer can render.
pub fn film_reach(view: &ComposeView) -> Option<[f64; 4]> {
    let (geometry, _) = film_view(view)?;
    let before = before_film_view(view, &geometry);
    let (width, height) = (f64::from(before.width), f64::from(before.height));
    // The window's edge, sampled: a warp can bend it.
    const STEPS: u32 = 16;
    let mut reach = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for step in 0..=STEPS {
        let t = f64::from(step) / f64::from(STEPS);
        for point in [
            (width * t, 0.0),
            (width * t, height),
            (0.0, height * t),
            (width, height * t),
        ] {
            if let Some((x, y)) = before.screen_to_stored.apply(point) {
                reach = [
                    reach[0].min(x),
                    reach[1].min(y),
                    reach[2].max(x),
                    reach[3].max(y),
                ];
            }
        }
    }
    (reach[0] <= reach[2] && reach[1] <= reach[3]).then_some(reach)
}

/// The view of the film window's pixels for the pass before the film: one
/// pixel per film pixel, at the frame's place.
fn before_film_view(view: &ComposeView, geometry: &FilmGeometry) -> ComposeView {
    let (x, y) = geometry.drawn_centre(0, 0);
    let half = 0.5 * geometry.scale;
    ComposeView {
        width: geometry.window[2] as u32,
        height: geometry.window[3] as u32,
        screen_to_stored: view.screen_to_stored.after([
            geometry.scale,
            0.0,
            0.0,
            geometry.scale,
            x - half,
            y - half,
        ]),
        clip: None,
        vignettes: before_film(&view.vignettes),
        ..*view
    }
}

/// The view of the pass after the film: the LUT reads the film's display
/// values.
fn after_film_view(view: &ComposeView) -> ComposeView {
    ComposeView {
        lut: lut_after_film(view.lut),
        ..*view
    }
}

impl TiledCompositor {
    /// How the last frame with a film look went.
    pub fn film_stats(&self) -> Option<FilmStats> {
        *self
            .film_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn compose_film(
        &self,
        view: &ComposeView,
        draws: &[TileDraw<'_>],
        readable: bool,
        geometry: &FilmGeometry,
        renderer: &dyn FilmRenderer,
    ) -> Result<Arc<wgpu::Texture>, RenderError> {
        let started = Instant::now();
        let before = before_film_view(view, geometry);
        let input = self.compose_pass(&before, draws, false, Some(FilmPass::Before))?;
        let rgba = self.read_texture(&input, 16)?;
        drop(input);
        let texels = bytemuck::cast_slice::<u8, f32>(&rgba).chunks_exact(4);
        // The pass writes alpha 1 wherever a plane covers the pixel.
        let uncovered = texels.clone().filter(|texel| texel[3] == 0.0).count();
        let rgb: Vec<f32> = texels
            .flat_map(|texel| [texel[0], texel[1], texel[2]])
            .collect();
        let read = Instant::now();
        let request = geometry.request(&rgb);
        let mut cache = self
            .film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reused = cache.as_ref().is_some_and(|c| c.matches(&request));
        if !reused {
            *cache = None;
            let (film, path) =
                match render_film(renderer, Some((&self.device, &self.queue)), &request) {
                    Ok(film) => film,
                    // A look that cannot render shows without its film.
                    Err(_) => {
                        drop(cache);
                        return self.compose_pass(view, draws, readable, None);
                    }
                };
            let texels: Vec<f32> = film
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 1.0])
                .collect();
            let plane = self
                .device
                .create_texture_with_data(
                    &self.queue,
                    &wgpu::TextureDescriptor {
                        label: Some("film output"),
                        size: wgpu::Extent3d {
                            width: geometry.window[2] as u32,
                            height: geometry.window[3] as u32,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba32Float,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    bytemuck::cast_slice(&texels),
                )
                .create_view(&wgpu::TextureViewDescriptor::default());
            *cache = Some(FilmCache {
                key: request.key,
                seed: request.seed,
                origin: request.origin,
                size: (request.width, request.height),
                pitch: (request.pitch_um.to_bits(), request.full_pitch_um.to_bits()),
                input: rgb,
                path,
                plane,
            });
        }
        let cached = cache.as_ref().expect("a film output");
        let (path, plane) = (cached.path, &cached.plane);
        let filmed = Instant::now();
        let frame = self.compose_pass(
            &after_film_view(view),
            draws,
            readable,
            Some(FilmPass::After {
                uniform: geometry.uniform(),
                plane,
            }),
        )?;
        *self
            .film_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FilmStats {
            path,
            window: (geometry.window[2], geometry.window[3]),
            before: read - started,
            film: filmed - read,
            reused,
            uncovered,
            after: filmed.elapsed(),
        });
        Ok(frame)
    }
}

/// Runs `rows` of `height` in bands on up to `threads` threads, in order.
fn in_bands<T: Send>(
    height: usize,
    threads: usize,
    rows: impl Fn(std::ops::Range<usize>) -> Vec<T> + Sync,
) -> Vec<T> {
    let threads = threads.clamp(1, height.max(1));
    if threads == 1 {
        return rows(0..height);
    }
    let band = height.div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..height)
            .step_by(band)
            .map(|top| {
                let rows = &rows;
                scope.spawn(move || rows(top..(top + band).min(height)))
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("CPU film band"))
            .collect()
    })
}

/// [`super::compose_reference_parallel`] with a film look: the CPU twin of
/// [`TiledCompositor::compose_film`], with the film on the CPU. `None`
/// when the film fails, so the frame composes without it.
pub(super) fn compose_reference_film(
    view: &ComposeView,
    planes: &[ReferencePlane<'_>],
    geometry: &FilmGeometry,
    renderer: &dyn FilmRenderer,
    threads: usize,
) -> Option<Vec<u8>> {
    let before = before_film_view(view, geometry);
    let tone = view.tone.prepare();
    let width = before.width as usize;
    let input: Vec<f32> = in_bands(before.height as usize, threads, |rows| {
        let mut out = Vec::with_capacity(rows.len() * width * 3);
        for y in rows {
            for x in 0..width {
                let centre = (x as f64 + 0.5, y as f64 + 0.5);
                let adjusted = reference_linear(&before, planes, x as u32, y as u32).map_or(
                    [0.0; 3],
                    |linear| {
                        before_film_at(
                            linear,
                            view.exposure_scale,
                            &tone,
                            &before.vignettes,
                            before.screen_to_stored.apply(centre),
                            view.profile.as_ref(),
                        )
                        .0
                    },
                );
                out.extend_from_slice(&adjusted);
            }
        }
        out
    });
    let film = renderer.render_cpu(&geometry.request(&input)).ok()?;
    let after = after_film_view(view);
    let lut = after.lut.and_then(|lut| lut.prepare(view.tone_curve));
    let curves = view.curves.map(|curves| curves.table());
    let grading = view.grading.map(|grading| grading.prepare());
    let grain = view.grain_plans();
    Some(in_bands(view.height as usize, threads, |rows| {
        let mut out = Vec::with_capacity(rows.len() * view.width as usize * 4);
        for y in rows {
            for x in 0..view.width {
                let centre = (f64::from(x) + 0.5, y as f64 + 0.5);
                let linear = if view.clips(centre) {
                    None
                } else {
                    reference_linear(view, planes, x, y as u32)
                };
                let Some(linear) = linear else {
                    out.extend_from_slice(&LETTERBOX);
                    continue;
                };
                let stored = view.screen_to_stored.apply(centre);
                let scene = match (view.vignettes.lens, stored) {
                    (Some(lens), Some(stored)) => lens.apply(linear, stored),
                    _ => linear,
                }
                .map(|channel| channel * view.exposure_scale);
                let grain = grain
                    .as_ref()
                    .map(|grain| grain.at(|| view.screen_to_stored.scale_at(centre)));
                let rgb = after_film_at(
                    geometry.sample(&film, centre),
                    lut.as_ref(),
                    curves.as_ref(),
                    grading.as_ref(),
                    &view.vignettes,
                    PixelAt {
                        stored,
                        frame: centre,
                    },
                    grain.as_ref(),
                    scene,
                );
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        out
    }))
}
