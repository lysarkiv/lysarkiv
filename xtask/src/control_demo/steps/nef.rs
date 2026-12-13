use super::lens_profile::NEF_LENS;
use super::lens_profile::lens_profile_gated;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    nikon_nef(client, &demo.dir.join("nef"), demo.folder)
}

/// The committed Z 50 NEFs (#274) whose in-file distortion the demo
/// checks. Other NEFs, from other bodies, other image areas or in High
/// Efficiency, have no profile by design (#274), so a `--folder` run never
/// gates them.
const NEF_FIXTURES: [&str; 2] = [
    "nikon-z-50-iso250-12bit-lossless.nef",
    "nikon-z-50-iso250-14bit-lossless.nef",
];

/// Nikon Z 50 NEFs (#274), 12- and 14-bit lossless: each of
/// [`NEF_FIXTURES`] in the folder opens in Develop from the Library
/// (`03-nef-<file stem>.png`) with the in-file distortion polynomial
/// corrected from import, and goes through [`lens_profile_gated`] under
/// [`NEF_LENS`] (`03-nef-lens-on.png` and `-off.png` are the last file's).
/// Beside the exports, `corners-<stem>.png` puts the top-left corner of the
/// camera's JPEG, the uncorrected export and the corrected one side by
/// side, magnified. Skipped when the folder has none of them.
fn nikon_nef(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let names: Vec<&str> = NEF_FIXTURES
        .into_iter()
        .filter(|name| folder.join(name).is_file())
        .collect();
    if names.is_empty() {
        eprintln!("nef: the folder has none of the Z 50 fixtures; skipping the NEF step");
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    // The steps after this one expect the photo and view it found.
    let before = client.call("ui.inspect", json!({}))?;
    let was_develop = before["mode"] == "develop";
    let was_file = before["library"]["current"]["file"]
        .as_str()
        .or_else(|| {
            before["file"]
                .as_str()
                .and_then(|file| Path::new(file).file_name()?.to_str())
        })
        .map(str::to_owned);
    let grid = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        Ok(())
    };
    grid(client)?;
    let photos = client.call("ui.inspect", json!({}))?["library"]["photos"]
        .as_u64()
        .unwrap_or(0);
    let select = |client: &mut Client, name: &str| -> Result<bool, Box<dyn Error>> {
        for index in 0..photos {
            client.execute("library.select", json!({ "index": index }))?;
            let inspect = client.call("ui.inspect", json!({}))?;
            if inspect["library"]["current"]["file"] == name {
                return Ok(true);
            }
        }
        Ok(false)
    };
    for &name in &names {
        grid(client)?;
        check(select(client, name)?, &format!("the Library lists {name}"))?;
        client.execute("library.open", json!({}))?;
        show_panel_row(client, "slider.light.exposure")?;
        let stem = name
            .trim_end_matches(|c: char| c != '.')
            .trim_end_matches('.');
        let shot = client.screenshot(&format!("03-nef-{stem}"))?;
        let inspect = &shot["inspect"];
        eprintln!(
            "nef: {name}: lens {}, framing {}",
            inspect["lens"], inspect["framing"]
        );
        check(
            inspect["mode"] == "develop"
                && inspect["file"]
                    .as_str()
                    .is_some_and(|file| file.ends_with(name)),
            &format!("{name} opens in Develop"),
        )?;
        check(
            inspect["lens"]["has_profile"] == true && inspect["lens"]["applied"] == true,
            &format!("{name}'s in-file distortion profile is applied from import"),
        )?;
        let (corrected, plain, camera) =
            lens_profile_gated(client, &dir.join(stem), folder, &NEF_LENS)?
                .ok_or("the NEF's lens profile went missing")?;
        let corner = |image: &image::RgbImage| {
            let side = image.width() / 6;
            let crop = image::imageops::crop_imm(image, 0, 0, side, side).to_image();
            image::imageops::resize(
                &crop,
                side * 3,
                side * 3,
                image::imageops::FilterType::Nearest,
            )
        };
        let on = image::load_from_memory(&corrected)?.to_rgb8();
        let off = image::load_from_memory(&plain)?.to_rgb8();
        let camera = image::imageops::resize(
            &camera,
            on.width(),
            on.height(),
            image::imageops::FilterType::Triangle,
        );
        let tiles = [corner(&camera), corner(&off), corner(&on)];
        let (width, height) = (tiles[0].width(), tiles[0].height());
        let mut strip = image::RgbImage::from_pixel(width * 3 + 8, height, image::Rgb([0, 0, 0]));
        for (at, tile) in tiles.iter().enumerate() {
            image::imageops::replace(&mut strip, tile, i64::from(at as u32 * (width + 4)), 0);
        }
        let path = dir.join(format!("corners-{stem}.png"));
        let mut encoded = Vec::new();
        let mut encoder = png::Encoder::new(&mut encoded, strip.width(), strip.height());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(strip.as_raw())?;
        writer.finish()?;
        fs::write(&path, encoded)?;
        eprintln!("nef: wrote {} (camera JPEG | off | on)", path.display());
    }
    grid(client)?;
    match was_file {
        Some(file) => check(select(client, &file)?, &format!("the Library lists {file}"))?,
        None => {
            client.execute("library.select", json!({ "index": 0 }))?;
        }
    }
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}
