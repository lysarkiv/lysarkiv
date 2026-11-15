//! Behavioural render tests on the reviewed fixtures (#31).
//!
//! Each test skips with a visible message when its fixture is absent.

use std::path::{Path, PathBuf};
use std::process::Command;

use develop_settings::DevelopSettings;
use image_domain::Dimensions;
use photo_workflow_render_cli::{
    EditParameters, RenderRequest, Rendered, apply_assignment, render,
};
use raw_loader::PixelRect;

const PEF: &str = "pentax-k10d-iso100.pef";
const XTRANS: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const GFX: &str = "fujifilm-gfx-50r-iso100-compressed.raf";

fn fixture(name: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw")
        .join(name);
    if path.is_file() {
        Some(path)
    } else {
        eprintln!("SKIPPED: fixture {} is absent", path.display());
        None
    }
}

fn with_exposure(exposure: f32) -> EditParameters {
    let mut settings = DevelopSettings::default();
    apply_assignment(&mut settings, &format!("exposure={exposure}")).expect("valid exposure");
    settings.to_edit_parameters().expect("valid settings")
}

fn render_ok(path: &Path, request: &RenderRequest) -> Rendered {
    render(path, request).unwrap_or_else(|error| panic!("{} renders: {error}", path.display()))
}

fn mean(rendered: &Rendered) -> f64 {
    rendered
        .rgb
        .iter()
        .map(|&value| f64::from(value))
        .sum::<f64>()
        / rendered.rgb.len() as f64
}

#[test]
fn exposure_plus_one_is_brighter_and_never_darker_per_pixel() {
    for name in [PEF, XTRANS] {
        let Some(path) = fixture(name) else { continue };
        let base = RenderRequest {
            long_edge: Some(256),
            ..RenderRequest::default()
        };
        let neutral = render_ok(&path, &base);
        let brighter = render_ok(
            &path,
            &RenderRequest {
                edits: with_exposure(1.0),
                ..base
            },
        );
        let darker = render_ok(
            &path,
            &RenderRequest {
                edits: with_exposure(-1.0),
                ..base
            },
        );
        assert_eq!(neutral.dimensions, brighter.dimensions);
        assert!(
            mean(&brighter) > mean(&neutral) + 10.0,
            "{name}: +1 EV mean {} vs {}",
            mean(&brighter),
            mean(&neutral)
        );
        assert!(mean(&darker) < mean(&neutral) - 5.0, "{name}: -1 EV");
        for ((low, mid), high) in darker.rgb.iter().zip(&neutral.rgb).zip(&brighter.rgb) {
            assert!(low <= mid && mid <= high, "{name}: exposure is monotonic");
        }
    }
}

#[test]
fn fit_and_crop_dimensions_are_exact() {
    for (name, frame, fit) in [
        (PEF, (3872, 2592), (512, 343)),
        (XTRANS, (6000, 4000), (512, 341)),
        (GFX, (8256, 6192), (512, 384)),
    ] {
        let Some(path) = fixture(name) else { continue };
        let fitted = render_ok(
            &path,
            &RenderRequest {
                long_edge: Some(512),
                ..RenderRequest::default()
            },
        );
        assert_eq!(fitted.frame, Dimensions::new(frame.0, frame.1).unwrap());
        assert_eq!(fitted.dimensions, Dimensions::new(fit.0, fit.1).unwrap());
        assert_eq!(fitted.rgb.len(), (fit.0 * fit.1 * 3) as usize);

        let cropped = render_ok(
            &path,
            &RenderRequest {
                crop: Some(PixelRect::new(frame.0 - 101, 7, 101, 63)),
                ..RenderRequest::default()
            },
        );
        assert_eq!(cropped.dimensions, Dimensions::new(101, 63).unwrap());

        let outside = render(
            &path,
            &RenderRequest {
                crop: Some(PixelRect::new(frame.0 - 100, 0, 101, 10)),
                ..RenderRequest::default()
            },
        );
        assert!(outside.is_err(), "{name}: crop past the right edge");
    }
}

#[test]
fn one_to_one_crop_matches_the_same_pixels_of_the_full_render() {
    let Some(path) = fixture(PEF) else { return };
    let edits = with_exposure(0.5);
    let full = render_ok(
        &path,
        &RenderRequest {
            edits,
            ..RenderRequest::default()
        },
    );
    let width = full.dimensions.width() as usize;
    for crop in [
        PixelRect::new(0, 0, 64, 48),
        PixelRect::new(1001, 777, 257, 129),
        PixelRect::new(3872 - 33, 2592 - 17, 33, 17),
    ] {
        let cropped = render_ok(
            &path,
            &RenderRequest {
                edits,
                crop: Some(crop),
                ..RenderRequest::default()
            },
        );
        for row in 0..crop.height as usize {
            let start = ((crop.y as usize + row) * width + crop.x as usize) * 3;
            let expected = &full.rgb[start..start + crop.width as usize * 3];
            let actual = &cropped.rgb[row * crop.width as usize * 3..][..crop.width as usize * 3];
            assert_eq!(actual, expected, "crop {crop:?} row {row}");
        }
    }
}

#[test]
fn fit_render_preserves_the_full_render_brightness() {
    let Some(path) = fixture(PEF) else { return };
    let full = render_ok(&path, &RenderRequest::default());
    let fitted = render_ok(
        &path,
        &RenderRequest {
            long_edge: Some(400),
            ..RenderRequest::default()
        },
    );
    // Averaging happens in linear light, so the display-encoded mean can
    // only rise slightly (sRGB is concave); it must not drift far.
    let (full_mean, fit_mean) = (mean(&full), mean(&fitted));
    assert!(
        (fit_mean - full_mean).abs() < 3.0,
        "fit mean {fit_mean} vs full mean {full_mean}"
    );
}

#[test]
fn cli_renders_a_pef_and_a_raf_with_set_overrides() {
    let output_dir = std::env::temp_dir().join(format!("pwl-render-cli-{}", std::process::id()));
    std::fs::create_dir_all(&output_dir).expect("temp dir");
    for name in [PEF, GFX] {
        let Some(path) = fixture(name) else { continue };
        let output = output_dir.join(format!("{name}.png"));
        let status = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("render")
            .arg(&path)
            .args(["--set", "exposure=0.5", "--size", "200", "-o"])
            .arg(&output)
            .status()
            .expect("pwl runs");
        assert!(status.success(), "{name}: pwl render succeeds");
        let decoder = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&output).expect("PNG written"),
        ));
        let reader = decoder.read_info().expect("valid PNG");
        let info = reader.info();
        assert_eq!(info.width.max(info.height), 200, "{name}");
        assert_eq!(info.color_type, png::ColorType::Rgb);
    }

    let Some(path) = fixture(PEF) else { return };
    let rejected = Command::new(env!("CARGO_BIN_EXE_pwl"))
        .arg("render")
        .arg(&path)
        .args(["--set", "exposure=9", "-o"])
        .arg(output_dir.join("rejected.png"))
        .output()
        .expect("pwl runs");
    assert_eq!(
        rejected.status.code(),
        Some(2),
        "out-of-range is a usage error"
    );
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("light.exposure=9"));
    assert!(!output_dir.join("rejected.png").exists());
    std::fs::remove_dir_all(&output_dir).expect("cleanup");
}

fn channel_means(rendered: &Rendered) -> [f64; 3] {
    let mut sums = [0.0_f64; 3];
    for pixel in rendered.rgb.chunks_exact(3) {
        for (sum, &value) in sums.iter_mut().zip(pixel) {
            *sum += f64::from(value);
        }
    }
    let count = (rendered.rgb.len() / 3) as f64;
    sums.map(|sum| sum / count)
}

#[test]
fn white_balance_reaches_the_render_and_as_shot_is_unchanged() {
    let Some(path) = fixture(GFX) else { return };
    let request = |settings: DevelopSettings| RenderRequest {
        long_edge: Some(256),
        ..RenderRequest::for_settings(&settings).expect("valid settings")
    };
    let as_shot = render_ok(&path, &request(DevelopSettings::default()));

    let mut explicit = DevelopSettings::default();
    photo_workflow_render_cli::apply_white_balance(&mut explicit, "as_shot").expect("as shot");
    assert_eq!(render_ok(&path, &request(explicit)).rgb, as_shot.rgb);

    let preset = |name: &str| {
        let mut settings = DevelopSettings::default();
        photo_workflow_render_cli::apply_white_balance(&mut settings, name).expect("preset");
        channel_means(&render_ok(&path, &request(settings)))
    };
    let tungsten = preset("tungsten");
    let shade = preset("shade");
    // Balancing for a warmer light renders the scene cooler.
    assert!(
        tungsten[2] / tungsten[0] > shade[2] / shade[0] * 1.5,
        "tungsten {tungsten:?} vs shade {shade:?}"
    );
}
