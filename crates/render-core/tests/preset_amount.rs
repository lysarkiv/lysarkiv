//! A preset's Amount (#256) fades its look in on the rendered pixels: the
//! mean colour difference from the photo grows with the Amount, with no
//! step at 1 %, for a look made of per-channel point curves (a VSCO-style
//! preset) and for one that turns black & white on.
//!
//! The renders are the viewport's CPU reference final pass on a synthetic
//! scene-linear chart, so no RAW fixture is needed. `--nocapture` prints
//! the measurements.

use develop_settings::presets::blend;
use develop_settings::{
    Adjustments, BlackWhiteAdjustments, BlackWhiteFilter, CurveChannel, DevelopSettings,
};
use image_domain::{Dimensions, WorkingLinearRgb};
use viewport_renderer::render_reference;

const AMOUNTS: [f32; 11] = [
    0.0, 1.0, 2.0, 5.0, 10.0, 25.0, 49.0, 50.0, 75.0, 99.0, 100.0,
];

/// Hues across, from dark to bright down, with a grey column.
fn chart() -> WorkingLinearRgb {
    const WIDTH: u32 = 25;
    const HEIGHT: u32 = 12;
    let mut pixels = Vec::new();
    for row in 0..HEIGHT {
        let level = 0.02 + 0.9 * (row as f32 / (HEIGHT - 1) as f32).powi(2);
        for column in 0..WIDTH {
            if column == WIDTH - 1 {
                pixels.push([level; 3]);
                continue;
            }
            let hue = column as f32 / (WIDTH - 1) as f32 * 6.0;
            let channel = |offset: f32| {
                let distance = ((hue - offset).rem_euclid(6.0) - 3.0).abs();
                (distance - 1.0).clamp(0.0, 1.0)
            };
            let pure = [channel(0.0), channel(4.0), channel(2.0)];
            pixels.push(pure.map(|value| level * (0.25 + 0.75 * value)));
        }
    }
    WorkingLinearRgb::new(Dimensions::new(WIDTH, HEIGHT).expect("size"), pixels).expect("chart")
}

fn render(adjustments: &Adjustments) -> Vec<[u8; 3]> {
    let settings = DevelopSettings {
        adjustments: adjustments.clone(),
        ..DevelopSettings::default()
    };
    let chart = chart();
    render_reference(
        &chart,
        chart.dimensions(),
        settings.to_edit_parameters().expect("valid"),
    )
    .chunks_exact(4)
    .map(|rgba| [rgba[0], rgba[1], rgba[2]])
    .collect()
}

/// CIELAB (D65) of an sRGB pixel.
fn lab(rgb: [u8; 3]) -> [f64; 3] {
    let linear = rgb.map(|value| {
        let value = f64::from(value) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let xyz = [
        (0.412_456_4 * linear[0] + 0.357_576_1 * linear[1] + 0.180_437_5 * linear[2]) / 0.950_47,
        0.212_672_9 * linear[0] + 0.715_152_2 * linear[1] + 0.072_175 * linear[2],
        (0.019_333_9 * linear[0] + 0.119_192 * linear[1] + 0.950_304_1 * linear[2]) / 1.088_83,
    ];
    let f = xyz.map(|t| {
        if t > 216.0 / 24_389.0 {
            t.cbrt()
        } else {
            (24_389.0 / 27.0 * t + 16.0) / 116.0
        }
    });
    [
        116.0 * f[1] - 16.0,
        500.0 * (f[0] - f[1]),
        200.0 * (f[1] - f[2]),
    ]
}

/// The mean CIE76 ΔE between two renders.
fn mean_delta_e(a: &[[u8; 3]], b: &[[u8; 3]]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| {
            let (a, b) = (lab(*a), lab(*b));
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum();
    sum / a.len() as f64
}

/// The mean ΔE from `before` at each of [`AMOUNTS`].
fn measure(label: &str, before: &Adjustments, full: &Adjustments) -> Vec<f64> {
    let base = render(before);
    let no_resolve = |_: &_| None;
    let measured: Vec<f64> = AMOUNTS
        .iter()
        .map(|amount| mean_delta_e(&base, &render(&blend(before, full, *amount, &no_resolve))))
        .collect();
    eprintln!("{label}: mean ΔE against the photo");
    for (amount, delta) in AMOUNTS.iter().zip(&measured) {
        eprintln!("  {amount:>5.0} %  {delta:6.2}");
    }
    measured
}

fn curves_preset(before: &Adjustments) -> Adjustments {
    let mut full = before.clone();
    for (channel, points) in [
        (
            CurveChannel::Rgb,
            &[[0.0, 20.0], [64.0, 70.0], [190.0, 200.0], [255.0, 240.0]][..],
        ),
        (
            CurveChannel::Red,
            &[
                [0.0, 0.0],
                [44.0, 24.0],
                [110.0, 116.0],
                [180.0, 198.0],
                [255.0, 255.0],
            ],
        ),
        (
            CurveChannel::Green,
            &[
                [0.0, 0.0],
                [44.0, 22.0],
                [117.0, 121.0],
                [174.0, 197.0],
                [255.0, 255.0],
            ],
        ),
        (
            CurveChannel::Blue,
            &[
                [0.0, 30.0],
                [44.0, 46.0],
                [109.0, 109.0],
                [180.0, 192.0],
                [255.0, 235.0],
            ],
        ),
    ] {
        full.tone_curve.set_points(channel, points).expect("finite");
    }
    full.tone_curve.set_splits([20.0, 42.0, 72.0]);
    full.tone_curve.shadows = -16.0;
    full
}

#[test]
fn point_curves_fade_in_with_the_amount() {
    let before = Adjustments::default();
    let full = curves_preset(&before);
    let measured = measure("per-channel point curves", &before, &full);
    let whole = measured[AMOUNTS.len() - 1];
    assert!(whole > 5.0, "the preset changes the chart ({whole})");
    assert_eq!(measured[0], 0.0, "0 % is the photo");
    for (amount, delta) in AMOUNTS.iter().zip(&measured) {
        let share = delta / whole;
        assert!(
            (share - f64::from(*amount) / 100.0).abs() < 0.08,
            "{amount} %: {delta:.2} of {whole:.2}, not in proportion"
        );
    }
    assert!(
        measured[1] < 0.05 * whole,
        "1 % is close to the photo ({:.2} of {whole:.2})",
        measured[1]
    );
    for pair in measured.windows(2) {
        assert!(
            pair[1] >= pair[0] - 0.05,
            "grows with the Amount: {measured:?}"
        );
    }
}

#[test]
fn black_and_white_fades_without_a_step() {
    let mut before = Adjustments::default();
    before.color.saturation = 10.0;
    let mut full = before.clone();
    full.black_white = BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Red);
    let measured = measure("black & white, red filter", &before, &full);
    let whole = measured[AMOUNTS.len() - 1];
    assert!(whole > 5.0, "the preset changes the chart ({whole})");
    assert!(
        measured[1] < 0.05 * whole,
        "1 % is close to the photo ({:.2} of {whole:.2})",
        measured[1]
    );
    for (pair, amounts) in measured.windows(2).zip(AMOUNTS.windows(2)) {
        let step = (pair[1] - pair[0]).abs();
        let span = f64::from(amounts[1] - amounts[0]);
        assert!(
            step <= 0.03 * whole * span.max(1.0) + 1.0,
            "{} → {} %: a step of {step:.2} (of {whole:.2})",
            amounts[0],
            amounts[1]
        );
    }
    let back = measure("black & white turned off", &full, &before);
    assert!(back[1] < 0.05 * back[AMOUNTS.len() - 1], "{back:?}");
}
