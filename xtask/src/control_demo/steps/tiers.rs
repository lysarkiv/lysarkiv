use super::lens_profile::developed_tile;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    support_tiers(client, &demo.dir.join("tiers"), demo.folder)
}

/// The fixtures [`support_tiers`] opens (#275): a camera at each tier that
/// develops, by the tier it is at, and an Apple ProRAW LinearRaw DNG (#279).
const TIER_FIXTURES: [(&str, &str); 4] = [
    ("apple-iphone-16-pro-max-proraw.dng", "opens"),
    ("canon-eos-10d.crw", "opens"),
    ("canon-eos-5d-mark-ii-iso800.cr2", "validated"),
    ("pentax-k10d-iso100.pef", "validated"),
];

/// The synthetic film scan [`support_tiers`] adds (#282).
const FILM_SCAN: &str = "nikon-scan-roll1.nef";

/// The synthetic floating-point LinearRaw DNG [`support_tiers`] adds
/// (#285), as an HDR merge saves one: values up to 4× white.
const HDR_MERGE: &str = "synthetic-hdr-merge.dng";

/// The film scan, unsupported, in the grid with its picture and the
/// UNSUPPORTED badge (`03-tiers-unsupported-grid.png`), then read-only in
/// Develop with the reason (`03-tiers-unsupported-develop.png`) and in the
/// Loupe with its chip (`03-tiers-unsupported-loupe.png`) (#282).
fn unsupported_scan(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let grid = client.screenshot("03-tiers-unsupported-grid")?;
    let current = &grid["inspect"]["library"]["current"];
    eprintln!(
        "tiers: {FILM_SCAN}: state {}, thumbnail {}",
        current["index_state"], current["thumbnail"]
    );
    check(
        current["index_state"] == "unsupported" && current["thumbnail"].is_string(),
        &format!("{FILM_SCAN} is unsupported, with its picture as its thumbnail"),
    )?;
    client.execute("library.open", json!({}))?;
    let shot = client.screenshot("03-tiers-unsupported-develop")?;
    let develop = &shot["inspect"];
    let view = &develop["library"]["offline_view"];
    eprintln!(
        "tiers: {FILM_SCAN} in Develop: controls {}, chip {}, notice {}",
        develop["controls_enabled"], view["chip"], view["notice"]
    );
    check(
        develop["mode"] == "develop"
            && develop["controls_enabled"] == false
            && view["active"] == true
            && view["kind"] == "preview"
            && view["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains("film scan")),
        &format!("{FILM_SCAN} opens read-only in Develop, saying why"),
    )?;
    client.execute("view.loupe", json!({}))?;
    let shot = client.screenshot("03-tiers-unsupported-loupe")?;
    let chip = &shot["inspect"]["library"]["offline_view"]["chip"];
    check(
        shot["inspect"]["mode"] == "loupe" && chip == "Not supported · embedded preview",
        &format!("{FILM_SCAN} shows its picture in the Loupe, marked: {chip}"),
    )?;
    client.execute("view.grid", json!({}))?;
    Ok(())
}

/// The support tiers (#275), in a folder of their own (`tiers/photos`,
/// links to [`TIER_FIXTURES`]): the Canon EOS 10D's CRW, a camera rawler
/// decodes that has no pinned fixture, is indexed, and Info's Camera & Lens section says "Camera
/// not validated" (`03-tiers-opens-info.png`), with the capture time read
/// from its CIFF heap (rawler reads no EXIF from a CRW); it opens and renders in
/// Develop like any other photo, with no banner
/// (`03-tiers-opens-develop.png`). The validated bodies have no such line:
/// the Canon EOS 5D Mark II's CR2 (`03-tiers-validated-cr2-info.png`), which
/// develops the same way (`03-tiers-validated-cr2-develop.png`), and the
/// K10D's PEF. An iPhone 16 Pro Max ProRAW DNG, demosaiced (LinearRaw), is
/// at the Opens tier too (`03-tiers-proraw-info.png`) and develops with its
/// own `BaselineExposure` applied, −1.26 EV (`03-tiers-proraw-develop.png`,
/// #279). It has no embedded preview, so its grid tile shows its developed
/// look (`03-tiers-proraw-grid.png`, #291). A synthetic floating-point DNG, an HDR merge, opens there too
/// and develops (`03-tiers-hdr-develop.png`), its highlights past white
/// unclipped at −2 EV (`03-tiers-hdr-develop-minus-2ev.png`, #285).
/// The folder the demo had open is opened again, with the photo and view it
/// found, for the steps after this one.
fn support_tiers(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let names: Vec<&str> = TIER_FIXTURES.iter().map(|(name, _)| *name).collect();
    let photos = link_fixtures(&root.join(FIXTURES), &names, &dir.join("photos"))?;
    // An unsupported file with a picture (#282): a synthetic film scan.
    fs::write(
        photos.join(FILM_SCAN),
        raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 1500, 1000),
    )?;
    fs::write(
        photos.join(HDR_MERGE),
        raw_loader::samples::LinearRawDng::gradient(1200, 800, 3, true).to_bytes(),
    )?;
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
    let path_text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };
    let open = |client: &mut Client, path: &Path, count: Option<usize>| {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        client.execute("library.open_folder", json!({ "path": path_text(path)? }))?;
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            let idle = library["scans"].as_array().is_some_and(Vec::is_empty);
            if idle && count.is_none_or(|count| library["photos"] == count as u64) {
                eprintln!(
                    "tiers: {} open, {} photos, first thumbnail after {} ms",
                    path.display(),
                    library["photos"],
                    library["first_thumbnail_ms"]
                );
                return Ok::<(), Box<dyn Error>>(());
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out opening {}", path.display()).into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let info_row = |inspect: &Value, section: &str, label: &str| -> Option<String> {
        inspect["info"]["sections"]
            .as_array()?
            .iter()
            .find(|found| found["title"] == section)?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)?["value"]
            .as_str()
            .map(str::to_owned)
    };
    open(client, &photos, Some(TIER_FIXTURES.len() + 2))?;
    client.execute("view.info", json!({ "shown": true }))?;
    for index in 0..TIER_FIXTURES.len() + 2 {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect =
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone();
        let file = inspect["library"]["current"]["file"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if file == FILM_SCAN {
            unsupported_scan(client)?;
            continue;
        }
        if file == HDR_MERGE {
            let note = info_row(&inspect, "Camera & Lens", "Support");
            eprintln!("tiers: {file}: Info says {note:?}");
            check(
                note.as_deref() == Some("Camera not validated"),
                &format!("Info puts the float DNG {file} at the Opens tier: {note:?}"),
            )?;
            client.execute("library.open", json!({}))?;
            let shot = client.screenshot("03-tiers-hdr-develop")?;
            let develop = &shot["inspect"];
            eprintln!(
                "tiers: {file} in Develop: render {}, controls {}",
                develop["render"]["status"], develop["controls_enabled"]
            );
            check(
                develop["mode"] == "develop"
                    && develop["file"]
                        .as_str()
                        .is_some_and(|open| open.ends_with(&file))
                    && develop["controls_enabled"] == true
                    && develop["render"]["error"].is_null()
                    && develop["render"]["reason"].is_null(),
                &format!("the floating-point DNG {file} develops fully"),
            )?;
            // Its samples run to 4× white, unclipped: −2 EV brings them
            // back.
            client.execute("develop.set", json!({ "light.exposure": -2.0 }))?;
            let shot = client.screenshot("03-tiers-hdr-develop-minus-2ev")?;
            let develop = &shot["inspect"];
            check(
                develop["controls"]["light.exposure"].as_f64() == Some(-2.0)
                    && develop["render"]["error"].is_null(),
                &format!("{file} renders at −2 EV"),
            )?;
            client.execute("develop.set", json!({ "light.exposure": 0.0 }))?;
            client.execute("view.grid", json!({}))?;
            continue;
        }
        let tier = TIER_FIXTURES
            .iter()
            .find(|(name, _)| *name == file)
            .map(|(_, tier)| *tier)
            .ok_or_else(|| format!("tiers: {file} is not a tier fixture"))?;
        let note = info_row(&inspect, "Camera & Lens", "Support");
        let captured = info_row(&inspect, "Capture", "Captured");
        eprintln!("tiers: {file}: {tier}, Info says {note:?}, captured {captured:?}");
        let expected = (tier == "opens").then(|| "Camera not validated".to_owned());
        check(
            note == expected,
            &format!("Info says {expected:?} of {file}, at the {tier} tier: {note:?}"),
        )?;
        // rawler reads no EXIF from a CRW; the capture time is the CIFF
        // TimeStamp's.
        check(
            captured.is_some()
                // The tier fixtures' own checks (format-list: ok).
                && (!file.ends_with(".crw") || captured.as_deref() == Some("2008-12-06 14:33:42")),
            &format!("Info gives {file}'s capture time: {captured:?}"),
        )?;
        let shots = if file.ends_with(".dng") {
            "03-tiers-proraw"
        } else if tier == "opens" {
            "03-tiers-opens"
        } else if file.ends_with(".cr2") {
            "03-tiers-validated-cr2"
        } else {
            continue;
        };
        if file.ends_with(".dng") {
            developed_tile(client, &file)?;
        }
        client.screenshot(&format!("{shots}-info"))?;
        client.check_labelled(&format!("the Info panel of a camera at the {tier} tier"))?;
        client.execute("library.open", json!({}))?;
        let shot = client.screenshot(&format!("{shots}-develop"))?;
        let develop = &shot["inspect"];
        eprintln!(
            "tiers: {file} in Develop: render {}, controls {}",
            develop["render"]["status"], develop["controls_enabled"]
        );
        check(
            develop["mode"] == "develop"
                && develop["file"]
                    .as_str()
                    .is_some_and(|open| open.ends_with(&file))
                && develop["controls_enabled"] == true
                && develop["render"]["error"].is_null()
                && develop["render"]["reason"].is_null(),
            &format!("{file} develops fully, with no banner"),
        )?;
        if file.ends_with(".dng") {
            let applied = develop["dynamic_range"]["applied_ev"].as_f64();
            eprintln!("tiers: {file}: DNG baseline exposure {applied:?} EV");
            check(
                applied.is_some_and(|ev| (ev + 1.258).abs() < 0.001),
                &format!("{file} develops with its BaselineExposure: {applied:?}"),
            )?;
            // Process 14 (#284): Apple's local tone map and the profile the
            // DNG embeds, with its tone curve, while none is chosen.
            let rendering = &develop["dng_rendering"];
            eprintln!(
                "tiers: {file}: process {}, DNG rendering {rendering}",
                develop["process_version"]
            );
            check(
                develop["process_version"] == develop["latest_process"]
                    && develop["profile"].is_null()
                    && rendering["gain_map"] == true
                    && rendering["embedded_profile"] == "Apple Embedded Color Profile"
                    && rendering["profile_summary"] == "Embedded (Apple Embedded Color Profile)",
                &format!("{file} renders with its gain map and embedded profile: {rendering}"),
            )?;
            profile_choice(client, &file, develop)?;
        }
        client.execute("view.grid", json!({}))?;
    }
    client.execute("view.info", json!({ "shown": false }))?;
    open(client, folder, None)?;
    let photos = client.call("ui.inspect", json!({}))?["library"]["photos"]
        .as_u64()
        .unwrap_or(0);
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        if was_file
            .as_deref()
            .is_none_or(|file| inspect["library"]["current"]["file"] == file)
        {
            found = true;
            break;
        }
    }
    check(
        found,
        &format!("the Library lists {was_file:?} again after the tiers"),
    )?;
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}

/// On a process 14 LinearRaw DNG (#293) *None* and *Embedded* are
/// explicit choices: *None* stores `embedded: false`, reads "None" and
/// re-runs the final pass without the embedded profile; *Embedded* stores
/// `embedded: true` and reads "Embedded (<name>)" again. Undo returns the
/// photo to no choice.
fn profile_choice(client: &mut Client, file: &str, before: &Value) -> Result<(), Box<dyn Error>> {
    let finals = |inspect: &Value| inspect["render"]["stage_runs"]["final"].as_u64();
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let entries = client.call("ui.inspect", json!({}))?;
    eprintln!("tiers: {file}: profiles {}", entries["camera_profiles"]);
    client.execute("develop.profile.set", json!({ "name": "none" }))?;
    let none = settle(client)?;
    eprintln!(
        "tiers: {file}: None: profile {}, DNG rendering {}, final runs {:?} -> {:?}",
        none["profile"],
        none["dng_rendering"],
        finals(before),
        finals(&none)
    );
    check(
        none["profile"]["embedded"] == false
            && none["profile"]["name"].is_null()
            && none["dng_rendering"]["profile_summary"] == "None"
            && none["dng_rendering"]["gain_map"] == true
            && none["render"]["error"].is_null()
            && finals(&none) > finals(before),
        &format!("{file}: None is an explicit choice that drops the embedded profile"),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )?;
    show_panel_row(client, "develop.profile.choice")?;
    client.screenshot("03-tiers-proraw-profile-none")?;
    client.execute("develop.profile.set", json!({ "name": "embedded" }))?;
    let embedded = settle(client)?;
    check(
        embedded["profile"]["embedded"] == true
            && embedded["dng_rendering"]["profile_summary"]
                == "Embedded (Apple Embedded Color Profile)"
            && embedded["history"]["undo"] == "Undo Profile: Embedded",
        &format!(
            "{file}: Embedded is an explicit choice: {} {}",
            embedded["profile"], embedded["dng_rendering"]
        ),
    )?;
    client.execute("edit.undo", json!({}))?;
    client.execute("edit.undo", json!({}))?;
    let undone = settle(client)?;
    check(
        undone["profile"].is_null()
            && undone["dng_rendering"]["profile_summary"]
                == "Embedded (Apple Embedded Color Profile)",
        &format!("{file}: undo returns to no choice: {}", undone["profile"]),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )?;
    Ok(())
}
