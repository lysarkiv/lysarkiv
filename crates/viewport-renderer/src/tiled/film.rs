//! The film stage (#479) in the compositor: the final pass in two passes
//! around the film (see [`crate::film`]). The first composes the film
//! window's pixels up to the tone and colour controls into a float
//! target, read back for the film (film-gpu on this device, or the CPU);
//! the second is the whole final pass with the film's output in place of
//! the display step.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    ComposeView, DrawPlacement, LETTERBOX, ReferencePlane, TileDraw, TiledCompositor,
    reference_linear,
};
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
    input: FilmInput,
    /// Film input pixels no drawn plane covered.
    uncovered: usize,
    path: FilmPath,
    plane: wgpu::TextureView,
}

/// What a film output was rendered from: the film's settings and window,
/// the pass before the film and the planes it drew. A plane's texture is
/// never written after it is made, and the cache holds it, so the same
/// textures with the same view give the same input without reading it
/// back. Equal inputs from other planes (a tile developed again) render
/// again.
#[derive(PartialEq)]
struct FilmInput {
    key: u64,
    seed: u32,
    origin: (usize, usize),
    size: (usize, usize),
    pitch: (u64, u64),
    before: ComposeView,
    draws: Vec<(wgpu::Texture, DrawPlacement, Option<[f32; 9]>)>,
}

impl FilmInput {
    fn new(view: &ComposeView, draws: &[TileDraw<'_>], geometry: &FilmGeometry) -> Self {
        let before = before_film_view(view, geometry);
        Self {
            key: geometry.field.key,
            seed: geometry.field.seed,
            origin: (geometry.window[0], geometry.window[1]),
            size: (geometry.window[2], geometry.window[3]),
            pitch: (
                geometry.pitch_um.to_bits(),
                geometry.full_pitch_um.to_bits(),
            ),
            // What only the pass after the film reads does not change
            // the film's input.
            before: ComposeView {
                lut: None,
                curves: None,
                grading: None,
                ..before
            },
            draws: draws
                .iter()
                .map(|draw| (draw.plane.texture.clone(), draw.placement, draw.correction))
                .collect(),
        }
    }
}

/// How the last film frame went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmStats {
    pub path: FilmPath,
    /// The film window, pixels.
    pub window: (usize, usize),
    /// How many times coarser than full quality the film rendered: 1, or
    /// more in a draft (`FilmField::draft`). A draft that could reuse the
    /// full-quality output (only a slider after the film moved) does, at 1.
    pub draft: usize,
    /// Composing and reading back the film's input (zero when its last
    /// output was reused).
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

/// The full-quality film over `view` when `geometry` is a draft.
fn full_quality(
    view: &ComposeView,
    geometry: &FilmGeometry,
    renderer: &dyn FilmRenderer,
) -> Option<FilmGeometry> {
    (geometry.draft > 1)
        .then(|| {
            FilmGeometry::full_quality(
                geometry.field,
                view.stored_per_screen(),
                Some(view.drawn_rect()),
                renderer,
            )
        })
        .flatten()
}

/// The stored pixels the film over `view` reads, `[x0, y0, x1, y1]`: its
/// window with the look's margin, which reaches past what is drawn because
/// the film blurs. A caller must draw planes over all of it, or the film
/// reads black at the edges ([`FilmStats::uncovered`]). `None` without a
/// film look the installed renderer can render.
pub fn film_reach(view: &ComposeView) -> Option<[f64; 4]> {
    let (geometry, renderer) = film_view(view)?;
    // A draft reads what the settled frame will, so the same tiles serve
    // both; its coarser pixels can reach a pixel or two further.
    let full = full_quality(view, &geometry, renderer.as_ref());
    [Some(geometry), full]
        .into_iter()
        .flatten()
        .filter_map(|geometry| window_reach(view, &geometry))
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
}

/// The stored pixels `geometry`'s window reads.
fn window_reach(view: &ComposeView, geometry: &FilmGeometry) -> Option<[f64; 4]> {
    let before = before_film_view(view, geometry);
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

/// Threads for the film's CPU-side copies: a 13-megapixel window has
/// 200 MB to convert each way.
fn copy_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

impl TiledCompositor {
    /// Reads back the pass before the film (RGBA32F) as the film's RGB
    /// input, with the number of pixels no plane covered (alpha 0), in row
    /// bands on several threads straight from the mapped buffer.
    fn read_film_input(&self, pass: &wgpu::Texture) -> Result<(Vec<f32>, usize), RenderError> {
        let (width, height) = (pass.width() as usize, pass.height() as usize);
        self.with_mapped_texture(pass, 16, |mapped, padded| {
            let mut rgb = vec![0.0_f32; width * height * 3];
            let band = height.div_ceil(copy_threads()).max(1);
            let uncovered = std::thread::scope(|scope| {
                let workers: Vec<_> = rgb
                    .chunks_mut(band * width * 3)
                    .enumerate()
                    .map(|(index, out)| {
                        scope.spawn(move || {
                            let mut uncovered = 0;
                            for (y, out) in (index * band..).zip(out.chunks_exact_mut(width * 3)) {
                                let row = &mapped[y * padded..y * padded + width * 16];
                                let texels = bytemuck::cast_slice::<u8, f32>(row).chunks_exact(4);
                                for (texel, out) in texels.zip(out.chunks_exact_mut(3)) {
                                    out.copy_from_slice(&texel[..3]);
                                    // The pass writes alpha 1 wherever a
                                    // plane covers the pixel.
                                    uncovered += usize::from(texel[3] == 0.0);
                                }
                            }
                            uncovered
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| worker.join().expect("film input band"))
                    .sum()
            });
            (rgb, uncovered)
        })
    }

    /// Uploads the film's RGB output as an RGBA32F plane, each row band
    /// converted and written on its own thread.
    fn upload_film_output(&self, rgb: &[f32], width: usize, height: usize) -> wgpu::TextureView {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("film output"),
            size: wgpu::Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        in_bands(height, copy_threads(), |rows| {
            let texels: Vec<f32> = rgb[rows.start * width * 3..rows.end * width * 3]
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 1.0])
                .collect();
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: rows.start as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width as u32 * 16),
                    rows_per_image: Some(rows.len() as u32),
                },
                wgpu::Extent3d {
                    width: width as u32,
                    height: rows.len() as u32,
                    depth_or_array_layers: 1,
                },
            );
            Vec::<()>::new()
        });
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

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
        let mut cache = self
            .film_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A draft first looks for the full-quality output: a slider after
        // the film leaves it as it was.
        let full = full_quality(view, geometry, renderer)
            .map(|full| (FilmInput::new(view, draws, &full), full))
            .filter(|(input, _)| cache.as_ref().is_some_and(|c| c.input == *input));
        let (input, geometry) = match full {
            Some((input, full)) => (input, full),
            None => (FilmInput::new(view, draws, geometry), *geometry),
        };
        let geometry = &geometry;
        let reused = cache.as_ref().is_some_and(|c| c.input == input);
        let mut before = Duration::ZERO;
        let mut film = Duration::ZERO;
        if !reused {
            *cache = None;
            let pass = self.compose_pass(
                &before_film_view(view, geometry),
                draws,
                false,
                Some(FilmPass::Before),
            )?;
            let (rgb, uncovered) = self.read_film_input(&pass)?;
            drop(pass);
            let read = Instant::now();
            before = read - started;
            let (output, path) = match render_film(
                renderer,
                Some((&self.device, &self.queue)),
                &geometry.request(&rgb),
            ) {
                Ok(output) => output,
                // A look that cannot render shows without its film.
                Err(_) => {
                    drop(cache);
                    return self.compose_pass(view, draws, readable, None);
                }
            };
            drop(rgb);
            let plane = self.upload_film_output(&output, geometry.window[2], geometry.window[3]);
            drop(output);
            film = read.elapsed();
            *cache = Some(FilmCache {
                input,
                uncovered,
                path,
                plane,
            });
        }
        let cached = cache.as_ref().expect("a film output");
        let (path, uncovered, plane) = (cached.path, cached.uncovered, &cached.plane);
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
            draft: geometry.draft,
            before,
            film,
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
