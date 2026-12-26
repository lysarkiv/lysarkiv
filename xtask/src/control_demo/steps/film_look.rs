use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    film_look(client)?;
    film_render(client, &demo.dir.join("film"), demo.only)
}

/// A film look (#478) is a group of its own: Copy Settings and Save
/// Preset list Film, ticked by default like the LUT.
fn film_look(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const FILM: &str = "settings.group.film";
    client.execute("settings.copy", json!({}))?;
    client.screenshot("03-film-copy-settings")?;
    let found = client.call("ui.widgets", json!({ "contains": FILM }))?;
    check(
        found["widgets"].as_array().is_some_and(|widgets| {
            widgets
                .iter()
                .any(|widget| widget["id"] == FILM && widget["checked"] == true)
        }),
        "Copy Settings lists Film, ticked",
    )?;
    client.check_labelled("the Copy Settings dialog")?;
    client.call("ui.click", json!({ "id": "settings.cancel" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;

    client.execute("develop.preset.new", json!({}))?;
    let dialog = client.screenshot("03-film-save-preset")?;
    check(
        dialog["inspect"]["presets"]["panel"]["dialog"]["parts"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part == "film")),
        "Save Preset ticks Film",
    )?;
    client.call("ui.click", json!({ "id": "preset.dialog.cancel" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["presets"]["panel"]["dialog"].is_null(),
        "Cancel closes the Save Preset dialog",
    )?;
    Ok(())
}

/// The film stage (#479): a preset carrying the starter pack's Portra 400
/// look (the look-drift film recipe's) is imported and applied, as the
/// Film panel (#481) does. With `LYSARKIV_FILM_PACK` naming the
/// starter pack ZIP, the pack is installed in the demo's film store and the
/// preview and the export show the film; without it the export is
/// unchanged (the look says its data is missing). Undo returns to the
/// photo without it, and the pack is removed again for the Film panel step.
/// With the pack it also checks the Fit preview keeps the export's fine
/// detail, and shows the film at 1:2 and 100 %.
fn film_render(client: &mut Client, dir: &Path, alone: bool) -> Result<(), Box<dyn Error>> {
    const NAME: &str = "Film Demo Portra 400";
    const EDGE: &str = "1024";
    let pack = std::env::var_os("LYSARKIV_FILM_PACK")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_FILM_PACK"))
        .filter(|pack| !pack.is_empty());
    let packs = pack.is_some();
    // Run alone (`--only film-look`), the app starts in the grid.
    if alone {
        // The GFX 50R, as in the full run.
        client.execute("library.select", json!({ "index": 0 }))?;
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    std::fs::create_dir_all(dir)?;
    let file = dir.join("film-demo.json");
    let adjustments = develop_settings::Adjustments {
        film: Some(crate::look_drift::film_look()),
        ..develop_settings::Adjustments::default()
    };
    std::fs::write(
        &file,
        develop_settings::presets::Preset::from_parts(
            NAME,
            &[],
            &[develop_settings::Section::Film],
            &adjustments,
        )
        .encode(),
    )?;
    let installed = match pack {
        Some(source) => {
            let ids = |client: &mut Client| -> Result<Vec<Value>, Box<dyn Error>> {
                let inspect = client.call("ui.inspect", json!({}))?;
                Ok(inspect["film"]["packs"]
                    .as_array()
                    .map(|packs| packs.iter().map(|pack| pack["id"].clone()).collect())
                    .unwrap_or_default())
            };
            let before = ids(client)?;
            let zip = dir.join("film-starter.zip");
            std::fs::copy(source, &zip)?;
            client.execute("film.pack.install", json!({ "path": zip }))?;
            let added: Vec<Value> = ids(client)?
                .into_iter()
                .filter(|id| !before.contains(id))
                .collect();
            check(added.len() == 1, "the starter pack installs")?;
            added.into_iter().next()
        }
        None => None,
    };
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    // After the export, so both screenshots show its notice.
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let before = client.screenshot("03-film-before")?;
    let zoomed_before = zoomed_shots(client, "before")?;
    client.execute("develop.preset.import", json!({ "path": file }))?;
    client.execute("develop.preset.apply", json!({ "name": NAME }))?;
    let after = client.screenshot(if packs {
        "03-film-after"
    } else {
        "03-film-missing"
    })?;
    let zoomed_after = zoomed_shots(client, "after")?;
    let preview = changed_share(&before, &after)?;
    let filmed = export_once(client, &dir.join("after"), EDGE)?;
    let (top, bottom) = band_changed(&plain, &filmed)?;
    let (darker_top, darker_bottom) = band_difference(&plain, &filmed)?;
    eprintln!(
        "film: export pixels changed {:.0} % (top) {:.0} % (bottom), {darker_top:.1} and \
         {darker_bottom:.1} darker; preview pixels changed {:.0} %",
        top * 100.0,
        bottom * 100.0,
        preview * 100.0
    );
    // The preview must keep the export's detail: its fine detail changes
    // with the film about as the export's does. On the GFX 50R at Fit the
    // export's ratio is 1.05 and the preview's 0.95 (the boxes differ a
    // little); with the film's grid half a pixel off the screen's (#492
    // review) the preview's was 0.81.
    let export_detail = detail(&image::load_from_memory(&filmed)?.to_rgb8(), CENTRE)?
        / detail(&image::load_from_memory(&plain)?.to_rgb8(), CENTRE)?;
    let preview_detail = shot_detail(&after)? / shot_detail(&before)?;
    eprintln!(
        "film: fine detail after / before: export {export_detail:.3}, Fit preview \
         {preview_detail:.3}"
    );
    for ((zoom, before), after) in ["1:2", "100 %"].iter().zip(&zoomed_before).zip(&zoomed_after) {
        let ratio = shot_detail(after)? / shot_detail(before)?;
        eprintln!("film: fine detail after / before at {zoom}: {ratio:.3}");
        if packs {
            check(
                ratio > 0.85 * export_detail,
                &format!("the {zoom} preview keeps the film's fine detail"),
            )?;
        }
    }
    if packs {
        check(
            top > 0.5 && bottom > 0.5,
            "the export shows the film look",
        )?;
        check(
            preview_detail > 0.85 * export_detail,
            "the Fit preview keeps the export's fine detail",
        )?;
        check(
            preview > 0.3,
            "the preview shows the film look",
        )?;
        client.execute("view.zoom", json!({ "preset": "full" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.execute("develop.film.set", json!({ "diffusion": 100 }))?;
        client.call(
            "ui.scroll",
            json!({ "id": "develop.viewport", "dx": -120, "dy": -80 }),
        )?;
        client.execute("view.zoom", json!({ "preset": "fit" }))?;
        let fit = client.call("ui.settle", json!({ "timeout_ms": 2000 }))?;
        let inspect = &fit["inspect"];
        check(
            inspect["views"][0]["fit"] == true
                && inspect["render"]["view"]["quality"] == "settled"
                && inspect["render"]["status"] == "settled",
            "zooming back to Fit after a film change and pan clears Draft",
        )?;
        let diffused = export_once(client, &dir.join("diffused"), EDGE)?;
        let (top, bottom) = band_changed(&filmed, &diffused)?;
        check(
            top.max(bottom) > 0.01,
            "camera diffusion changes the film export",
        )?;
        client.execute("edit.undo", json!({}))?;
        let diffusion_undone = export_once(client, &dir.join("diffusion-undone"), EDGE)?;
        check(diffusion_undone == filmed, "undo restores the film without diffusion")?;
    } else {
        check(
            plain == filmed,
            "without its data the film look leaves the export alone",
        )?;
        check(
            preview < 0.3,
            "without its data the film look leaves the preview alone",
        )?;
    }
    client.execute("edit.undo", json!({}))?;
    let undone = export_once(client, &dir.join("undone"), EDGE)?;
    check(undone == plain, "undo returns to the export without the film")?;
    if let Some(id) = installed {
        client.execute("film.pack.remove", json!({ "id": id }))?;
    }
    Ok(())
}

/// The part of a picture whose detail is compared: its middle, which at
/// Fit, 1:2 and 100 % is photo in the screenshots (the side panel is on the
/// right) and in the exports.
const CENTRE: [f64; 4] = [0.2, 0.25, 0.6, 0.75];

/// Screenshots at 1:2 and 100 %, then back to Fit.
fn zoomed_shots(client: &mut Client, when: &str) -> Result<Vec<Value>, Box<dyn Error>> {
    let mut shots = Vec::new();
    for (preset, name) in [("half", "half"), ("full", "full")] {
        client.execute("view.zoom", json!({ "preset": preset }))?;
        shots.push(client.screenshot(&format!("03-film-{when}-{name}"))?);
    }
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    Ok(shots)
}

/// Fine detail: the mean difference between neighbouring pixels' green,
/// across and down, in the `[x0, y0, x1, y1]` share of `image`.
fn detail(image: &image::RgbImage, [x0, y0, x1, y1]: [f64; 4]) -> Result<f64, Box<dyn Error>> {
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let (left, top) = ((w * x0) as u32, (h * y0) as u32);
    let (right, bottom) = ((w * x1) as u32, (h * y1) as u32);
    let (mut sum, mut count) = (0.0, 0u64);
    for y in top..bottom {
        for x in left..right {
            let at = i32::from(image.get_pixel(x, y)[1]);
            sum += f64::from((at - i32::from(image.get_pixel(x + 1, y)[1])).abs());
            sum += f64::from((at - i32::from(image.get_pixel(x, y + 1)[1])).abs());
            count += 2;
        }
    }
    check(count > 0, "the detail box has pixels")?;
    Ok(sum / count as f64)
}

fn shot_detail(shot: &Value) -> Result<f64, Box<dyn Error>> {
    let path = shot["path"].as_str().ok_or("the screenshot has no path")?;
    let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the screenshot is too large")?
    ];
    let info = reader.next_frame(&mut pixels)?;
    let channels = info.color_type.samples();
    let rgb: Vec<u8> = pixels[..info.buffer_size()]
        .chunks_exact(channels)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    let image = image::RgbImage::from_raw(info.width, info.height, rgb)
        .ok_or("the screenshot is not RGB")?;
    detail(&image, CENTRE)
}

/// The share of pixels that differ between two screenshots.
fn changed_share(before: &Value, after: &Value) -> Result<f64, Box<dyn Error>> {
    let load = |shot: &Value| -> Result<(png::OutputInfo, Vec<u8>), Box<dyn Error>> {
        let path = shot["path"].as_str().ok_or("the screenshot has no path")?;
        let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
        let mut pixels = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or("the screenshot is too large")?
        ];
        let info = reader.next_frame(&mut pixels)?;
        pixels.truncate(info.buffer_size());
        Ok((info, pixels))
    };
    let ((info, before), (other, after)) = (load(before)?, load(after)?);
    check(
        (info.width, info.height, info.color_type) == (other.width, other.height, other.color_type),
        "the screenshots have the same size",
    )?;
    let channels = info.color_type.samples();
    let changed = before
        .chunks_exact(channels)
        .zip(after.chunks_exact(channels))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
        .count();
    Ok(changed as f64 / (f64::from(info.width) * f64::from(info.height)).max(1.0))
}
