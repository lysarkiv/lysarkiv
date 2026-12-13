use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    }
    appearance(client, &demo.dir.join("appearance"))
}

/// Settings window’s Appearance section (#94): Graphite by default; `ui.theme` switches
/// to Warm live, and the Develop renderer's surround follows. Screenshots
/// of Develop (histogram and black & white), the crop tool and the Library
/// in Warm, then back to Graphite. The theme never reaches the photo: the
/// export is byte-identical in either.
fn appearance(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    const GRAPHITE: &str = "#1c1c1c";
    const WARM: &str = "#171717";
    // The theme's own accent (#94): Graphite's blue, Warm's amber.
    let theme = |name: &str, surround: &str| {
        let accent = if name == "warm" { "#f2a64a" } else { "#8fb4ff" };
        json!({
            "theme": name,
            "accent": "theme",
            "accent_color": accent,
            "surround": surround,
            "renderer_surround": surround,
            "larger_text": false,
        })
    };
    let shot = client.screenshot("08-graphite-develop")?;
    check(
        shot["inspect"]["appearance"] == theme("graphite", GRAPHITE),
        "Graphite is the default and the renderer draws its surround",
    )?;
    check_surround(client, &shot, GRAPHITE)?;
    let graphite = export_once(client, &dir.join("graphite"), EDGE)?;

    let warm = client.call("ui.theme", json!({ "name": "warm" }))?;
    check(
        warm == theme("warm", WARM),
        &format!("ui.theme switches to Warm live ({warm})"),
    )?;
    // The histogram above Black & White's mix: fold the sections between.
    const FOLDED: [&str; 3] = ["white_balance", "light", "color"];
    for section in FOLDED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    client.execute("develop.black_white", json!({ "enabled": true }))?;
    let develop = client.screenshot("08-warm-develop")?;
    check(
        develop["inspect"]["appearance"] == theme("warm", WARM)
            && develop["inspect"]["black_white"]["enabled"] == true,
        "Develop shows black & white in Warm",
    )?;
    check_surround(client, &develop, WARM)?;
    client.execute("develop.undo", json!({}))?;
    for section in FOLDED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    let warm_export = export_once(client, &dir.join("warm"), EDGE)?;
    check(
        warm_export == graphite,
        "the export is byte-identical in either theme",
    )?;

    client.execute("crop.toggle", json!({}))?;
    client.screenshot("08-warm-crop")?;
    client.execute("crop.cancel", json!({}))?;
    client.execute("view.grid", json!({}))?;
    let library = client.screenshot("08-warm-library")?;
    check(
        library["inspect"]["mode"] == "library",
        "the Library in Warm",
    )?;
    client.execute("library.open", json!({}))?;

    let back = client.call("ui.theme", json!({ "name": "graphite" }))?;
    check(
        back == theme("graphite", GRAPHITE),
        "ui.theme switches back to Graphite",
    )?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["mode"] == "develop",
        "the photo is open in Develop again",
    )?;

    // Settings window’s Appearance section, Larger Text (#264): the type one step larger,
    // live; the buttons widen with their labels.
    let width = |client: &mut Client, id: &str| -> Result<f64, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .and_then(|widget| widget["rect"]["width"].as_f64())
            .ok_or_else(|| format!("no `{id}` in ui.widgets").into())
    };
    const LABEL: &str = "mode.library";
    let before = width(client, LABEL)?;
    client.execute("appearance.larger_text", json!({ "enabled": true }))?;
    let larger = client.screenshot("08-larger-text-develop")?;
    check(
        larger["inspect"]["appearance"]["larger_text"] == true,
        "Larger Text is on",
    )?;
    let after = width(client, LABEL)?;
    check(
        after > before,
        &format!("the Library button widens with its text ({before} -> {after})"),
    )?;
    client.check_labelled("Develop with Larger Text")?;
    client.execute("appearance.larger_text", json!({ "enabled": false }))?;
    let normal = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        normal["inspect"]["appearance"]["larger_text"] == false,
        "Larger Text is off again",
    )?;
    eprintln!("appearance: graphite, warm (develop, crop, library), graphite, larger text");
    Ok(())
}

/// The screenshot `shot` shows `surround` (`#rrggbb`) at the Develop
/// viewport's left edge, halfway down: the renderer's letterbox beside the
/// photo at Fit.
fn check_surround(client: &mut Client, shot: &Value, surround: &str) -> Result<(), Box<dyn Error>> {
    let found = client.call("ui.widgets", json!({ "contains": "develop.viewport" }))?;
    let viewport = found["widgets"]
        .as_array()
        .and_then(|widgets| {
            widgets
                .iter()
                .find(|widget| widget["id"] == "develop.viewport")
        })
        .ok_or("no develop.viewport widget")?;
    let rect = &viewport["rect"];
    let (x, y, height) = (
        number(&rect["x"]).ok_or("no viewport x")?,
        number(&rect["y"]).ok_or("no viewport y")?,
        number(&rect["height"]).ok_or("no viewport height")?,
    );
    let window = number(&found["window"]["width"]).ok_or("no window width")?;
    let path = shot["path"].as_str().ok_or("the screenshot has no path")?;
    let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the screenshot is too large")?
    ];
    let info = reader.next_frame(&mut pixels)?;
    let scale = f64::from(info.width) / window;
    let (column, row) = (
        ((x + 3.0) * scale) as usize,
        ((y + height / 2.0) * scale) as usize,
    );
    let at = row * info.line_size + column * info.color_type.samples();
    let pixel = &pixels[at..at + 3];
    let shown = format!("#{:02x}{:02x}{:02x}", pixel[0], pixel[1], pixel[2]);
    check(
        shown == surround,
        &format!("{path} shows the surround {surround} beside the photo (found {shown})"),
    )
}
