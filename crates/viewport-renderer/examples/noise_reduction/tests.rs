use super::cpu::{self, Algorithm, Frame};
use super::gpu::Gpu;
use super::report;

fn quantized(frame: &Frame) -> Frame {
    Frame {
        rgb: frame
            .rgb
            .iter()
            .map(|p| p.map(|v| half::f16::from_f32(v).to_f32()))
            .collect(),
        ..frame.clone()
    }
}

#[test]
fn noise_evaluation_gpu_reference_seams_and_determinism() {
    let gpu = Gpu::new();
    for (iso, scale) in [(100, 1.0), (3200, 0.5), (12800, 0.125), (12800, 1.0)] {
        let sigma = cpu::noise(iso, scale);
        let input = quantized(&cpu::noisy(&cpu::scene(53, 47), sigma, true));
        for algorithm in Algorithm::ALL {
            let expected = cpu::apply(&input, algorithm, sigma, 2.0);
            let actual = gpu.apply(&input, algorithm, sigma, 2.0);
            let repeated = gpu.apply(&input, algorithm, sigma, 2.0);
            assert_eq!(
                actual.rgb,
                repeated.rgb,
                "{} deterministic ISO {iso}",
                algorithm.name()
            );
            let max_error = actual
                .rgb
                .iter()
                .zip(&expected.rgb)
                .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs()))
                .fold(0.0_f32, f32::max);
            assert!(
                max_error < 0.0015,
                "{} CPU/GPU ISO {iso}: {max_error}",
                algorithm.name()
            );
            // Odd origins, a partial last core, all four image borders,
            // and EXACTLY the documented overlap, not an oversized halo.
            let reach = algorithm.reach();
            for y in (0..input.height).step_by(19) {
                for x in (0..input.width).step_by(23) {
                    let (left, top) = (x.saturating_sub(reach), y.saturating_sub(reach));
                    let (right, bottom) = (
                        (x + 23 + reach).min(input.width),
                        (y + 19 + reach).min(input.height),
                    );
                    let tile = gpu.apply(
                        &input.crop(left, top, right - left, bottom - top),
                        algorithm,
                        sigma,
                        2.0,
                    );
                    for cy in y..(y + 19).min(input.height) {
                        for cx in x..(x + 23).min(input.width) {
                            assert_eq!(
                                tile.rgb[(cy - top) * tile.width + cx - left],
                                actual.rgb[cy * input.width + cx],
                                "{} seam at {cx},{cy}, ISO {iso}",
                                algorithm.name()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn noise_evaluation_reduces_known_noise_without_erasing_structure() {
    let clean = cpu::scene(96, 80);
    for correlated in [false, true] {
        let sigma = cpu::noise(3200, 1.0);
        let noisy = cpu::noisy(&clean, sigma, correlated);
        let before = report::metrics(&clean, &noisy);
        for algorithm in Algorithm::ALL {
            let filtered = cpu::apply(&noisy, algorithm, sigma, 1.0);
            let after = report::metrics(&clean, &filtered);
            assert!(
                after.0 < before.0 * 0.85,
                "{} luminance: {after:?} vs {before:?}",
                algorithm.name()
            );
            assert!(
                after.1 < before.1 * 0.85,
                "{} chroma: {after:?} vs {before:?}",
                algorithm.name()
            );
            assert!(
                after.2 > 0.65,
                "{} lost structure: {after:?}",
                algorithm.name()
            );
        }
    }
}

#[test]
fn noise_evaluation_wavelet_noise_gains_match_filters() {
    let mut previous = vec![0.0_f32; 15];
    previous[7] = 1.0;
    for (level, expected) in cpu::BAND_GAINS.into_iter().enumerate() {
        let step = 1 << level;
        let mut next = vec![0.0; 15];
        for (i, &v) in previous.iter().enumerate() {
            for (dx, weight) in [(-1, 0.25), (0, 0.5), (1, 0.25)] {
                let j = i as isize + dx * step;
                if (0..15).contains(&j) {
                    next[j as usize] += v * weight;
                }
            }
        }
        let gain: f32 = (0..15)
            .flat_map(|y| (0..15).map(move |x| (x, y)))
            .map(|(x, y)| (previous[x] * previous[y] - next[x] * next[y]).powi(2))
            .sum::<f32>()
            .sqrt();
        assert!(
            (gain - expected).abs() < 1e-6,
            "level {level}: {gain} != {expected}"
        );
        previous = next;
    }
}

#[test]
fn noise_evaluation_batched_tiles_keep_their_own_results() {
    let gpu = Gpu::new();
    let sigma = cpu::noise(6400, 1.0);
    for algorithm in Algorithm::ALL {
        let inputs: Vec<_> = (0..10)
            .map(|i| {
                let mut frame = cpu::noisy(&cpu::scene(37 + i % 2, 31), sigma, true);
                for p in &mut frame.rgb {
                    for value in p {
                        *value *= 0.5 + i as f32 * 0.2;
                    }
                }
                frame
            })
            .collect();
        let expected: Vec<_> = inputs
            .iter()
            .map(|frame| gpu.apply(frame, algorithm, sigma, 1.0))
            .collect();
        let planes: Vec<_> = inputs.iter().map(|frame| gpu.upload(frame)).collect();
        let mut outputs = Vec::new();
        for batch in planes.chunks(viewport_renderer::STAGE_RUNS_PER_SUBMIT as usize) {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            outputs.extend(
                batch
                    .iter()
                    .map(|input| gpu.record(&mut encoder, input, algorithm, sigma, 1.0, None)),
            );
            gpu.queue.submit([encoder.finish()]);
        }
        for (output, expected) in outputs.iter().zip(expected) {
            assert_eq!(
                gpu.read(output).rgb,
                expected.rgb,
                "{} reused scratch before its reads",
                algorithm.name()
            );
        }
    }
}
