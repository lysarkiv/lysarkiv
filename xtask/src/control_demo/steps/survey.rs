use super::*;

pub(super) const NAME: &str = "07 survey";

/// The process memory budget (docs/technical-direction.md).
const MEMORY_BUDGET: f64 = 1.5 * 1024.0 * 1024.0 * 1024.0;
pub(super) const SURVEY_PHOTOS: usize = 12;
/// The soft open-file limit macOS starts the app with, which it raises at
/// launch (#180).
const LAUNCH_OPEN_FILES: u64 = 256;

/// Survey (#132), first thing in a fresh launch so the peak resident
/// memory is the survey's: the folder [`survey_folder`] made. Twelve survey
/// 4×3 at 1440×900, each tile sharp; the arrows, culling, `/` and a tile's
/// × act on the survey; then four survey 2×2 and D opens the active one in
/// Develop. Ends in the grid of `folder`.
pub(super) fn survey(client: &mut Client, folder: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let survey_dir = dir.join("survey");
    client.execute(
        "library.open_folder",
        json!({ "path": survey_dir.to_str().ok_or("the survey path is not UTF-8")? }),
    )?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        before["inspect"]["library"]["photos"] == SURVEY_PHOTOS,
        &format!("the survey folder has {SURVEY_PHOTOS} photos"),
    )?;
    let resident = |inspect: &Value, key: &str| number(&inspect["memory"][key]).unwrap_or(0.0);
    let mib = |bytes: f64| bytes / (1024.0 * 1024.0);
    eprintln!(
        "before the survey: resident {:.0} MiB, peak {:.0} MiB",
        mib(resident(&before["inspect"], "resident")),
        mib(resident(&before["inspect"], "peak_resident")),
    );

    client.execute("library.select_all", json!({}))?;
    let started = Instant::now();
    client.execute("library.survey", json!({}))?;
    let twelve = survey_settled(client, "survey of 12")?;
    eprintln!(
        "survey of 12 sharp in {:.0} ms: {}×{} tiles, {} previews made, {:.1} MiB of previews",
        started.elapsed().as_secs_f64() * 1000.0,
        twelve["survey"]["columns"],
        twelve["survey"]["rows"],
        twelve["survey"]["previews_made"],
        mib(number(&twelve["survey"]["preview_bytes"]).unwrap_or(0.0)),
    );
    check_survey(&twelve, SURVEY_PHOTOS)?;
    let edited = &twelve["survey"]["tiles"][1];
    check(
        edited["id"].is_string() && edited["sharp"] == true,
        &format!("the edited photo's tile is sharp: {edited}"),
    )?;
    let shot = client.screenshot("07-survey-12")?;
    check(
        shot["inspect"]["mode"] == "survey",
        "the screenshot shows the survey",
    )?;
    client.check_labelled("Survey")?;

    // The arrows move the active photo; culling culls it (Shift moves on).
    let survey_of = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["survey"].clone())
    };
    let active = number(&twelve["survey"]["active"]).unwrap_or(-1.0);
    client.execute("survey.move", json!({ "to": "home" }))?;
    client.execute("survey.move", json!({ "to": "right" }))?;
    client.execute("survey.move", json!({ "to": "down" }))?;
    let moved = survey_of(client)?;
    let columns = moved["columns"].as_u64().unwrap_or(0);
    check(
        moved["active"] == 1 + columns,
        &format!(
            "Right and Down move the active photo ({active} → {})",
            moved["active"]
        ),
    )?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;
    client.execute("cull.rate", json!({ "stars": 3, "advance": true }))?;
    let culled = survey_of(client)?;
    let tile = &culled["tiles"][1 + columns as usize];
    check(
        tile["culling"]["flag"] == "pick" && tile["culling"]["rating"] == 3,
        &format!("culling applies to the active photo: {tile}"),
    )?;
    check(
        culled["active"] == 2 + columns,
        "Shift (advance) moves on to the next photo",
    )?;
    // `/` (survey.remove) and a tile's × take photos out; they stay
    // selected.
    client.execute("survey.remove", json!({}))?;
    client.call("ui.click", json!({ "id": "survey.remove.0" }))?;
    let removed = client.call("ui.inspect", json!({}))?;
    check(
        removed["survey"]["count"] == SURVEY_PHOTOS - 2
            && removed["library"]["selection"] == SURVEY_PHOTOS,
        &format!(
            "two photos leave the survey, not the selection: {}",
            removed["survey"]["count"]
        ),
    )?;
    let peak = resident(&removed, "peak_resident");
    eprintln!(
        "surveying 12: resident {:.0} MiB, peak resident {:.0} MiB (budget {:.0} MiB)",
        mib(resident(&removed, "resident")),
        mib(peak),
        mib(MEMORY_BUDGET),
    );
    check(
        peak == 0.0 || peak <= MEMORY_BUDGET,
        "the process stays within its memory budget",
    )?;
    let open_files = &removed["open_files"];
    eprintln!(
        "surveying 12: {} open files (budget {}), limit {}",
        open_files["count"], open_files["budget"], open_files["limit"],
    );
    check(
        open_files["count"].as_u64().is_none_or(|count| {
            open_files["budget"]
                .as_u64()
                .is_some_and(|budget| count <= budget)
        }),
        &format!("the process stays within its open-file budget: {open_files}"),
    )?;
    // Unless the hard limit (`ulimit -Hn`) is no higher.
    check(
        open_files["limit"].as_u64().is_none_or(|limit| {
            limit > LAUNCH_OPEN_FILES || open_files["hard_limit"].as_u64() == Some(limit)
        }),
        &format!("the app raised macOS's open-file limit: {open_files}"),
    )?;
    client.execute("survey.end", json!({}))?;
    let ended = client.call("ui.inspect", json!({}))?;
    check(
        ended["mode"] == "library" && ended["library"]["selection"] == SURVEY_PHOTOS,
        "Esc returns to the grid with the selection",
    )?;

    // Four photos survey 2×2; D opens the active one in Develop.
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.select", json!({ "index": 3, "extend": true }))?;
    client.execute("library.survey", json!({}))?;
    let four = survey_settled(client, "survey of 4")?;
    check_survey(&four, 4)?;
    check(
        four["survey"]["columns"] == 2 && four["survey"]["rows"] == 2,
        &format!(
            "four photos survey 2×2: {}×{}",
            four["survey"]["columns"], four["survey"]["rows"]
        ),
    )?;
    client.screenshot("07-survey-4")?;
    client.execute("survey.move", json!({ "to": "end" }))?;
    let name = survey_of(client)?["active_name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    client.execute("survey.develop", json!({}))?;
    let developed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        developed["inspect"]["mode"] == "develop"
            && developed["inspect"]["file"]
                .as_str()
                .is_some_and(|file| !name.is_empty() && file.ends_with(&name)),
        &format!("D opens the active photo, {name}, in Develop"),
    )?;
    client.execute("view.grid", json!({}))?;
    let back = client.call("ui.inspect", json!({}))?;
    check(
        back["mode"] == "library" && back["library"]["selection"] == 4,
        "G returns to the grid with the surveyed photos selected",
    )?;
    client.execute(
        "library.open_folder",
        json!({ "path": folder.to_str().ok_or("the folder path is not UTF-8")? }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}

/// Waits until every survey tile shows its sized preview.
fn survey_settled(client: &mut Client, stage: &str) -> Result<Value, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    loop {
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        check(inspect["mode"] == "survey", &format!("{stage}: surveying"))?;
        if inspect["survey"]["sharp"] == true {
            return Ok(inspect);
        }
        if Instant::now() > deadline {
            return Err(
                format!("{stage}: the tiles never got sharp: {}", inspect["survey"]).into(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `count` tiles, inside the stage and apart, each preview at least the
/// size its photo shows at (physical px).
fn check_survey(inspect: &Value, count: usize) -> Result<(), Box<dyn Error>> {
    let survey = &inspect["survey"];
    check(
        survey["count"] == count,
        &format!("{count} photos surveyed: {}", survey["count"]),
    )?;
    let (width, height) = (
        number(&survey["stage"]["width"]).unwrap_or(0.0),
        number(&survey["stage"]["height"]).unwrap_or(0.0),
    );
    let tiles = survey["tiles"]
        .as_array()
        .ok_or("the survey has no tiles")?;
    check(tiles.len() == count, "every photo has a tile")?;
    let rect = |value: &Value| -> [f64; 4] {
        ["x", "y", "width", "height"].map(|key| number(&value[key]).unwrap_or(f64::NAN))
    };
    let mut long_edges = Vec::new();
    for (index, tile) in tiles.iter().enumerate() {
        let cell = rect(&tile["cell"]);
        check(
            cell[0] >= 0.0
                && cell[1] >= 0.0
                && cell[0] + cell[2] <= width + 1.0
                && cell[1] + cell[3] <= height + 1.0,
            &format!("tile {index} is inside the {width}×{height} stage: {cell:?}"),
        )?;
        for other in &tiles[index + 1..] {
            let other = rect(&other["cell"]);
            check(
                cell[0] + cell[2] <= other[0] + 1.0
                    || other[0] + other[2] <= cell[0] + 1.0
                    || cell[1] + cell[3] <= other[1] + 1.0
                    || other[1] + other[3] <= cell[1] + 1.0,
                "tiles do not overlap",
            )?;
        }
        let long_edge = number(&tile["long_edge_px"]).unwrap_or(f64::INFINITY);
        let pixels = tile["pixels"].as_array().ok_or("a tile has no pixels")?;
        let shown = pixels.iter().filter_map(number).fold(0.0, f64::max);
        check(
            tile["sharp"] == true && shown + 1.0 >= long_edge,
            &format!("tile {index} is sharp: {shown} px for {long_edge} px"),
        )?;
        long_edges.push(long_edge);
    }
    eprintln!(
        "survey of {count} in a {width:.0}×{height:.0} stage at {}x: tiles {:.0}–{:.0} px long (physical)",
        survey["scale_factor"],
        long_edges.iter().copied().fold(f64::INFINITY, f64::min),
        long_edges.iter().copied().fold(0.0, f64::max),
    );
    Ok(())
}
