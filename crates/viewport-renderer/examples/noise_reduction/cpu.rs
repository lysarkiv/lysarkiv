//! Original, deliberately bounded references for the #321 experiment.
//! Nothing in the application calls these candidates.

use image_domain::{LUMINANCE, SpatialLook};

pub const FLOOR: f32 = 0.01;

#[derive(Clone, Copy, Debug)]
pub enum Algorithm {
    Bilateral,
    Wavelet,
    Nlm,
}

impl Algorithm {
    pub const ALL: [Self; 3] = [Self::Bilateral, Self::Wavelet, Self::Nlm];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bilateral => "bilateral",
            Self::Wavelet => "wavelet",
            Self::Nlm => "nlm",
        }
    }

    pub fn reach(self) -> usize {
        match self {
            Self::Bilateral => 3,
            Self::Wavelet => 7,
            Self::Nlm => 4,
        }
    }
}

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[f32; 3]>,
}

impl Frame {
    #[cfg(test)]
    pub fn crop(&self, x: usize, y: usize, width: usize, height: usize) -> Self {
        assert!(x + width <= self.width && y + height <= self.height);
        Self {
            width,
            height,
            rgb: (y..y + height)
                .flat_map(|row| self.rgb[row * self.width + x..row * self.width + x + width].iter())
                .copied()
                .collect(),
        }
    }
}

/// Same ISO/level law as SpatialLook::kernel (#172). Chroma is a separate
/// heuristic: twice the log-luminance sigma in relative R-Y/B-Y units.
/// This is NOT a measured camera profile.
pub fn noise(iso: u32, scale: f32) -> [f32; 3] {
    let stops = (iso.max(100) as f32 / 100.0).log2();
    let sigma =
        SpatialLook::BASE_V11.mask.noise * (0.5 * stops).exp2() * scale.clamp(1e-6, 1.0).sqrt();
    [sigma, 2.0 * sigma, 2.0 * sigma]
}

pub fn signal(rgb: [f32; 3]) -> [f32; 3] {
    let y = rgb[0] * LUMINANCE[0] + rgb[1] * LUMINANCE[1] + rgb[2] * LUMINANCE[2];
    let base = y.max(0.0) + FLOOR;
    [base.log2(), (rgb[0] - y) / base, (rgb[2] - y) / base]
}

pub fn reconstruct(s: [f32; 3]) -> [f32; 3] {
    let base = s[0].exp2();
    let y = base - FLOOR;
    let r = y + s[1] * base;
    let b = y + s[2] * base;
    [
        r,
        (y - r * LUMINANCE[0] - b * LUMINANCE[2]) / LUMINANCE[1],
        b,
    ]
}

fn at(x: isize, y: isize, w: usize, h: usize) -> Option<usize> {
    (x >= 0 && y >= 0 && x < w as isize && y < h as isize).then(|| y as usize * w + x as usize)
}

#[cfg(test)]
fn distance(a: [f32; 3], b: [f32; 3], sigma: [f32; 3]) -> f32 {
    (0..3)
        .map(|c| ((a[c] - b[c]) / sigma[c]).powi(2))
        .sum::<f32>()
        / 3.0
}

#[cfg(test)]
pub fn apply(frame: &Frame, algorithm: Algorithm, sigma: [f32; 3], strength: f32) -> Frame {
    let (w, h) = (frame.width, frame.height);
    let input: Vec<_> = frame.rgb.iter().map(|&rgb| signal(rgb)).collect();
    let output = match algorithm {
        Algorithm::Wavelet => wavelet(&input, w, h, sigma, strength),
        Algorithm::Bilateral | Algorithm::Nlm => (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                let mut sum = [0.0; 3];
                let mut weights = 0.0;
                for dy in -3..=3 {
                    for dx in -3..=3 {
                        let Some(j) = at(x + dx, y + dy, w, h) else {
                            continue;
                        };
                        let weight = match algorithm {
                            Algorithm::Bilateral => {
                                let spatial = (dx * dx + dy * dy) as f32 / 8.0;
                                (-spatial
                                    - distance(input[i], input[j], sigma)
                                        / (2.0 * strength * strength))
                                    .exp()
                            }
                            Algorithm::Nlm => {
                                let mut d = 0.0;
                                let mut count = 0.0;
                                for py in -1..=1 {
                                    for px in -1..=1 {
                                        if let (Some(a), Some(b)) = (
                                            at(x + px, y + py, w, h),
                                            at(x + dx + px, y + dy + py, w, h),
                                        ) {
                                            d += distance(input[a], input[b], sigma);
                                            count += 1.0;
                                        }
                                    }
                                }
                                (-(d / count - 2.0).max(0.0) / (strength * strength)).exp()
                            }
                            Algorithm::Wavelet => unreachable!(),
                        };
                        weights += weight;
                        for c in 0..3 {
                            sum[c] += input[j][c] * weight;
                        }
                    }
                }
                sum.map(|v| v / weights)
            })
            .collect(),
    };
    Frame {
        width: w,
        height: h,
        rgb: output.into_iter().map(reconstruct).collect(),
    }
}

/// Three undecimated B1-spline scales (1, 2, 4), nonnegative-garrote
/// shrinkage of each detail band, plus the untouched final approximation.
/// The noise gains are the L2 norms of successive 2D filter differences.
pub const BAND_GAINS: [f32; 3] = [0.80039054, 0.2728789, 0.11977928];

#[cfg(test)]
fn wavelet(
    input: &[[f32; 3]],
    w: usize,
    h: usize,
    sigma: [f32; 3],
    strength: f32,
) -> Vec<[f32; 3]> {
    let mut current = input.to_vec();
    let mut kept = vec![[0.0; 3]; w * h];
    for (level, gain) in BAND_GAINS.into_iter().enumerate() {
        let step = 1 << level;
        let mut next = vec![[0.0; 3]; w * h];
        for i in 0..w * h {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let mut weights = 0.0;
            for dy in -1_isize..=1 {
                for dx in -1_isize..=1 {
                    let Some(j) = at(x + dx * step, y + dy * step, w, h) else {
                        continue;
                    };
                    let weight = (2 - dx.abs()) as f32 * (2 - dy.abs()) as f32;
                    weights += weight;
                    for c in 0..3 {
                        next[i][c] += current[j][c] * weight;
                    }
                }
            }
            for c in 0..3 {
                next[i][c] /= weights;
                let d = current[i][c] - next[i][c];
                let threshold = strength * sigma[c] * gain;
                kept[i][c] += d * (1.0 - threshold * threshold / (d * d).max(1e-20)).max(0.0);
            }
        }
        current = next;
    }
    current
        .into_iter()
        .zip(kept)
        .map(|(a, d)| std::array::from_fn(|c| a[c] + d[c]))
        .collect()
}

/// Seeded Box-Muller noise, optionally correlated by a binomial demosaic
/// stand-in. Always labelled simulated; never passed off as native ISO.
pub fn noisy(clean: &Frame, sigma: [f32; 3], correlated: bool) -> Frame {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut uniform = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 40) as f32 + 0.5) / (1_u64 << 24) as f32
    };
    let mut n: Vec<[f32; 3]> = (0..clean.rgb.len())
        .map(|_| {
            std::array::from_fn(|_| {
                let (u, v) = (uniform(), uniform());
                (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
            })
        })
        .collect();
    if correlated {
        let original = n.clone();
        for y in 0..clean.height {
            for x in 0..clean.width {
                let i = y * clean.width + x;
                n[i] = [0.0; 3];
                let mut norm = 0.0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let Some(j) =
                            at(x as isize + dx, y as isize + dy, clean.width, clean.height)
                        else {
                            continue;
                        };
                        let weight = ((2 - dx.abs()) * (2 - dy.abs())) as f32;
                        norm += weight * weight;
                        for c in 0..3 {
                            n[i][c] += original[j][c] * weight;
                        }
                    }
                }
                for value in &mut n[i] {
                    *value /= norm.sqrt();
                }
            }
        }
    }
    Frame {
        width: clean.width,
        height: clean.height,
        rgb: clean
            .rgb
            .iter()
            .zip(n)
            .map(|(&rgb, n)| {
                let s = signal(rgb);
                reconstruct(std::array::from_fn(|c| s[c] + n[c] * sigma[c]))
            })
            .collect(),
    }
}

pub fn scene(width: usize, height: usize) -> Frame {
    Frame {
        width,
        height,
        rgb: (0..width * height)
            .map(|i| {
                let (x, y) = ((i % width) as f32, (i / width) as f32);
                let edge = if x > width as f32 * 0.5 { 0.2 } else { 0.0 };
                let fabric = if y > height as f32 * 0.5 {
                    0.03 * (x * 1.3).sin() * (y * 0.7).cos()
                } else {
                    0.0
                };
                let hair = if (x as usize).is_multiple_of(19) {
                    -0.07
                } else {
                    0.0
                };
                let base = 0.2 + edge + fabric + hair;
                [base * 1.1, base, base * 0.8]
            })
            .collect(),
    }
}
