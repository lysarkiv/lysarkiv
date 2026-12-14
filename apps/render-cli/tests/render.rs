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
            .args(["--set", "exposure=0.5", "--white-balance", "tungsten"])
            .args(["--size", "200", "-o"])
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

/// `pwl export` writes the same pixels `pwl render` does, as a JPEG.
#[test]
fn cli_export_writes_the_render_as_a_jpeg() {
    let Some(path) = fixture(PEF) else { return };
    let output_dir = std::env::temp_dir().join(format!("pwl-export-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&output_dir);
    let pwl = || Command::new(env!("CARGO_BIN_EXE_pwl"));
    let png = output_dir.join("render.png");
    std::fs::create_dir_all(&output_dir).expect("temp dir");
    let rendered = pwl()
        .arg("render")
        .arg(&path)
        .args(["--set", "exposure=0.5", "--white-balance", "tungsten"])
        .args(["--size", "200", "-o"])
        .arg(&png)
        .status()
        .expect("pwl runs");
    assert!(rendered.success());
    let exported = pwl()
        .arg("export")
        .arg(&path)
        .args(["--set", "exposure=0.5", "--white-balance", "tungsten"])
        .args(["--size", "200", "--quality", "100"])
        .args(["--name", "{original}-web", "-d"])
        .arg(output_dir.join("out"))
        .output()
        .expect("pwl runs");
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let jpeg = output_dir.join("out/pentax-k10d-iso100-web.jpg");
    assert!(String::from_utf8_lossy(&exported.stdout).contains("written"));

    let mut reader = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&png).expect("PNG written"),
    ))
    .read_info()
    .expect("valid PNG");
    let mut expected = vec![0; reader.output_buffer_size().expect("size")];
    reader.next_frame(&mut expected).expect("PNG pixels");
    let decoded = image::ImageReader::open(&jpeg)
        .expect("JPEG written")
        .decode()
        .expect("valid JPEG")
        .into_rgb8();
    assert_eq!(decoded.dimensions(), (200, 134));
    let difference = decoded
        .as_raw()
        .iter()
        .zip(&expected)
        .map(|(&a, &b)| f64::from(a.abs_diff(b)))
        .sum::<f64>()
        / expected.len() as f64;
    assert!(
        difference < 1.5,
        "JPEG differs by {difference:.2} codes on average"
    );

    let rejected = pwl()
        .arg("export")
        .arg(&path)
        .args(["--quality", "0", "-d"])
        .arg(output_dir.join("rejected"))
        .output()
        .expect("pwl runs");
    assert_eq!(
        rejected.status.code(),
        Some(2),
        "quality 0 is a usage error"
    );
    assert!(!output_dir.join("rejected").exists());
    std::fs::remove_dir_all(&output_dir).expect("cleanup");
}

#[test]
fn cli_export_metadata_modes_and_legacy_flags() {
    let Some(fixture) = fixture(PEF) else { return };
    let root = std::env::temp_dir().join(format!("pwl-export-metadata-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("scratch folder");
    let source = root.join("source.pef");
    std::fs::copy(fixture, &source).expect("copy fixture");
    std::fs::write(
        source.with_extension("xmp"),
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:e="http://ns.adobe.com/exif/1.0/"
            xmlns:p="http://ns.adobe.com/photoshop/1.0/" xmlns:x="http://ns.adobe.com/xap/1.0/"
            e:GPSLatitude="55,30N" e:GPSLongitude="12,15W" p:City="Odense" x:Rating="3"/>
        </rdf:RDF>"#,
    )
    .expect("sidecar");
    for (name, flags, has_location, has_capture) in [
        ("all", vec!["--metadata", "all"], true, true),
        ("strip", vec!["--strip-gps"], false, true),
        (
            "restricted",
            vec!["--metadata", "copyright-and-contact-only"],
            false,
            false,
        ),
        ("none", vec!["--strip-gps", "--no-metadata"], false, false),
    ] {
        let out = root.join(name);
        let result = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("export")
            .arg(&source)
            .args(flags)
            .args(["--size", "64", "-d"])
            .arg(&out)
            .output()
            .expect("pwl runs");
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let details =
            raw_loader::read_jpeg_metadata(&std::fs::read(out.join("source.jpg")).unwrap());
        assert_eq!(details.gps().is_some(), has_location, "{name}");
        assert_eq!(
            details.embedded.location.city.is_some(),
            has_location,
            "{name}"
        );
        assert_eq!(
            details.capture.date_time_original.is_some(),
            has_capture,
            "{name}"
        );
        assert_eq!(details.embedded.rating, has_capture.then_some(3), "{name}");
    }
    let rejected = Command::new(env!("CARGO_BIN_EXE_pwl"))
        .arg("export")
        .arg(&source)
        .args(["--metadata", "typo", "-d"])
        .arg(root.join("typo"))
        .output()
        .expect("pwl runs");
    assert_eq!(rejected.status.code(), Some(2));
    assert!(!root.join("typo").exists());
    std::fs::remove_dir_all(&root).expect("cleanup");
}

/// `pwl export --output-sharpen` (#300): Standard adds edge contrast to
/// the resized photo, a Custom amount of 0 writes the unsharpened file, and
/// bad flags are usage errors.
#[test]
fn cli_export_sharpens_for_screen() {
    let Some(path) = fixture(PEF) else { return };
    let output_dir =
        std::env::temp_dir().join(format!("pwl-export-sharpen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&output_dir);
    let export = |name: &str, flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("export")
            .arg(&path)
            .args(["--size", "400", "--quality", "100", "--name", name])
            .args(flags)
            .arg("-d")
            .arg(&output_dir)
            .output()
            .expect("pwl runs");
        (output.status.code(), output_dir.join(format!("{name}.jpg")))
    };
    let (status, off) = export("off", &[]);
    assert_eq!(status, Some(0));
    let (status, standard) = export("standard", &["--output-sharpen", "standard"]);
    assert_eq!(status, Some(0));
    let (status, zero) = export(
        "zero",
        &["--output-sharpen", "high", "--output-sharpen-amount", "0"],
    );
    assert_eq!(status, Some(0));
    let bytes = |path: &Path| without_icc_date(std::fs::read(path).expect("JPEG written"));
    assert!(bytes(&zero) == bytes(&off), "amount 0 sharpens nothing");
    // Edge energy: the mean absolute horizontal step in green.
    let energy = |path: &Path| {
        let image = image::open(path).expect("valid JPEG").into_rgb8();
        assert_eq!(image.width().max(image.height()), 400);
        let (width, height) = image.dimensions();
        let mut sum = 0.0;
        for y in 0..height {
            for x in 1..width {
                sum += f64::from(image.get_pixel(x, y)[1].abs_diff(image.get_pixel(x - 1, y)[1]));
            }
        }
        sum / f64::from((width - 1) * height)
    };
    let (soft, sharp) = (energy(&off), energy(&standard));
    assert!(sharp > soft * 1.05, "standard {sharp:.3} vs off {soft:.3}");

    for flags in [
        &["--output-sharpen", "ultra"][..],
        &["--output-sharpen", "off", "--output-sharpen-amount", "50"],
        &["--output-sharpen-radius", "3"],
        &["--output-sharpen-threshold", "-1"],
        &["--output-sharpen-amount", "nan"],
    ] {
        let (status, written) = export("rejected", flags);
        assert_eq!(status, Some(2), "{flags:?}");
        assert!(!written.exists(), "{flags:?}");
    }
    std::fs::remove_dir_all(&output_dir).expect("cleanup");
}

/// The file's bytes with its ICC profile's creation time (header bytes
/// 24..36, written when the file is) zeroed, so two exports compare.
fn without_icc_date(mut bytes: Vec<u8>) -> Vec<u8> {
    const MARKER: &[u8] = b"ICC_PROFILE\0";
    let at = bytes
        .windows(MARKER.len())
        .position(|window| window == MARKER)
        .expect("an ICC profile");
    let date = at + MARKER.len() + 2 + 24;
    bytes[date..date + 12].fill(0);
    bytes
}

/// `pwl export --name` takes the template tokens (#298): subfolders by the
/// EXIF capture date, made as needed, and a traversal is a usage error.
#[test]
fn cli_export_names_files_with_tokens() {
    let Some(path) = fixture(PEF) else { return };
    let output_dir =
        std::env::temp_dir().join(format!("pwl-export-cli-tokens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&output_dir);
    let capture = photo_workflow_render_cli::export::NamingFacts::read(&path)
        .capture_time
        .expect("the K10D fixture has a capture time");
    let digits: String = capture.chars().filter(char::is_ascii_digit).collect();
    let (year, month, date) = (&digits[..4], &digits[4..6], &digits[..8]);
    let export = |name: &str, to: &str| {
        Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("export")
            .arg(&path)
            .args(["--size", "64", "--name", name, "-d"])
            .arg(output_dir.join(to))
            .output()
            .expect("pwl runs")
    };
    let exported = export("{YYYY}/{YYYY}-{MM}/{date}-{original}", "out");
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let jpeg = output_dir.join(format!(
        "out/{year}/{year}-{month}/{date}-pentax-k10d-iso100.jpg"
    ));
    assert!(jpeg.is_file(), "{} is written", jpeg.display());
    for traversal in ["../{original}", "/tmp/{original}", "{nope}"] {
        let rejected = export(traversal, "rejected");
        assert_eq!(rejected.status.code(), Some(2), "{traversal}");
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("--name"),
            "{traversal}: {}",
            String::from_utf8_lossy(&rejected.stderr)
        );
    }
    assert!(!output_dir.join("rejected").exists());
    std::fs::remove_dir_all(&output_dir).expect("cleanup");
}

#[test]
fn cli_catalog_export_uses_the_current_version_without_changing_the_catalog() {
    let Some(path) = fixture(PEF) else { return };
    let root = std::env::temp_dir().join(format!("pwl-cli-versions-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("workspace");
    let catalog_path = root.join("catalog.sqlite3");
    let mut edits = catalog_sqlite::EditCatalog::open(&catalog_path).expect("edit catalog");
    let photo = edits.photo_for_source(&path).expect("catalog the fixture");
    let original = edits.current_version(&photo).expect("original");
    let mut catalog = catalog_sqlite::Library::open(&catalog_path).expect("catalog");
    let bright = catalog
        .create_version(&original.id, Some("Bright"))
        .expect("copy")
        .version;
    let mut document = edits.load_version(&bright.id).expect("document");
    let control = develop_settings::control(develop_settings::ControlId::EXPOSURE.as_str())
        .expect("registered control");
    document.preview(control, 2.0).expect("adjust");
    assert!(document.commit_control(control));
    edits.save_version(&bright.id, &document).expect("save");
    let export = |folder: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("export")
            .arg(&path)
            .arg("--catalog")
            .arg(&catalog_path)
            .args(["--size", "64", "--name", "{original}-{version}", "-d"])
            .arg(root.join(folder))
            .output()
            .expect("pwl runs");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    export("bright");
    assert_eq!(
        edits.current_version(&photo).expect("current").id,
        bright.id
    );
    assert_eq!(
        edits.load_version(&bright.id).expect("unchanged document"),
        document
    );
    catalog.make_current(&original.id).expect("restore current");
    export("original");
    let luma = |relative: &str| {
        let image = image::open(root.join(relative))
            .expect("named output")
            .to_luma8();
        let count = f64::from(image.width()) * f64::from(image.height());
        image.into_raw().iter().map(|&x| f64::from(x)).sum::<f64>() / count
    };
    assert!(
        luma("bright/pentax-k10d-iso100-Bright.jpg")
            > luma("original/pentax-k10d-iso100.jpg") + 10.0
    );
    drop((edits, catalog));
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn cli_mask_darkens_the_top_and_leaves_the_bottom() {
    let Some(path) = fixture(PEF) else { return };
    let output_dir =
        std::env::temp_dir().join(format!("pwl-render-cli-mask-{}", std::process::id()));
    std::fs::create_dir_all(&output_dir).expect("temp dir");
    let render = |name: &str, extra: &[&str]| {
        let output = output_dir.join(name);
        let status = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .arg("render")
            .arg(&path)
            .args(extra)
            .args(["--size", "240", "-o"])
            .arg(&output)
            .status()
            .expect("pwl runs");
        assert!(status.success(), "{name}: pwl render succeeds");
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&output).expect("PNG written"),
        ))
        .read_info()
        .expect("valid PNG");
        let mut pixels = vec![0; reader.output_buffer_size().expect("size")];
        let info = reader.next_frame(&mut pixels).expect("PNG frame");
        pixels.truncate(info.buffer_size());
        (info.width as usize, info.height as usize, pixels)
    };
    let (width, height, plain) = render("plain.png", &[]);
    let (_, _, masked) = render(
        "masked.png",
        &["--mask", "linear,0.5,0,0.5,0.5,exposure=-2"],
    );
    let row = |pixels: &[u8], y: usize| -> f64 {
        let row = &pixels[y * width * 3..(y + 1) * width * 3];
        row.iter().map(|&value| f64::from(value)).sum::<f64>() / row.len() as f64
    };
    assert!(
        row(&masked, 1) + 10.0 < row(&plain, 1),
        "the top is darker: {} vs {}",
        row(&masked, 1),
        row(&plain, 1)
    );
    let bottom = height * 3 / 4 * width * 3;
    assert_eq!(
        masked[bottom..],
        plain[bottom..],
        "below the mask nothing changes"
    );
    // Local Temp (#198 step 3) warms the top: more red against blue, the
    // brightness about the same, and nothing below the mask changes.
    let (_, _, warmed) = render(
        "warmed.png",
        &["--mask", "linear,0.5,0,0.5,0.5,temperature=100"],
    );
    let channels = |pixels: &[u8], y: usize| -> [f64; 3] {
        let row = &pixels[y * width * 3..(y + 1) * width * 3];
        let mut sums = [0.0; 3];
        for pixel in row.chunks_exact(3) {
            for (sum, &value) in sums.iter_mut().zip(pixel) {
                *sum += f64::from(value);
            }
        }
        sums.map(|sum| sum / width as f64)
    };
    let (before, after) = (channels(&plain, 1), channels(&warmed, 1));
    assert!(
        after[0] - after[2] > before[0] - before[2] + 8.0,
        "the top is warmer: {after:?} vs {before:?}"
    );
    assert!(
        (after[1] - before[1]).abs() < 8.0,
        "green about the same: {after:?} vs {before:?}"
    );
    assert_eq!(warmed[bottom..], plain[bottom..], "below the mask");
    // A component (#198 step 6): the same gradient narrowed to the bright
    // darkens the top less, and still nothing below it.
    let (_, _, narrowed) = render(
        "narrowed.png",
        &[
            "--mask",
            "linear,0.5,0,0.5,0.5,exposure=-2",
            "--mask-component",
            "intersect,luminance,50,100,feather=20",
        ],
    );
    assert!(
        row(&narrowed, 1) > row(&masked, 1) && row(&narrowed, 1) <= row(&plain, 1),
        "the bright alone darken: {} between {} and {}",
        row(&narrowed, 1),
        row(&masked, 1),
        row(&plain, 1)
    );
    assert_eq!(narrowed[bottom..], plain[bottom..], "below the gradient");
    std::fs::remove_dir_all(&output_dir).expect("cleanup");
}

#[test]
fn cli_imports_lightroom_presets_after_a_dry_run() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/preset-import/tests/fixtures/Synthetic Pack");
    let root = std::env::temp_dir().join(format!("pwl175-cli-presets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let pwl = |extra: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_pwl"))
            .args(["presets", "import"])
            .arg(&fixtures)
            .arg("--to")
            .arg(&root)
            .args(extra)
            .output()
            .expect("pwl runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };
    let dry = pwl(&["--dry-run"]);
    assert!(
        dry.contains("3 presets found, 2 to import into 1 group"),
        "{dry}"
    );
    assert!(dry.contains("Dehaze: 1 preset"), "{dry}");
    assert!(!root.exists(), "a dry run writes nothing");
    let written = pwl(&[]);
    assert!(written.contains("wrote 2 presets"), "{written}");
    let folder = root.join("Presets/Synthetic Pack");
    assert!(folder.join("Synthetic Film.json").is_file());
    assert!(folder.join("Synthetic Fade.json").is_file());
    assert!(pwl(&[]).contains("wrote 0 presets"));
    let rejected = Command::new(env!("CARGO_BIN_EXE_pwl"))
        .args(["presets", "import", "--dry-run"])
        .status()
        .expect("pwl runs");
    assert_eq!(rejected.code(), Some(2), "a missing PATH is a usage error");
    let _ = std::fs::remove_dir_all(&root);
}
