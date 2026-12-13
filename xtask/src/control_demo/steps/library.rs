use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let app = &mut *demo.app;
    let mut client = Client::connect(app, demo.dir)?;
    // A 13" MacBook's window (#106).
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;

    // 1. The Library.
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &settled["inspect"]["library"];
    eprintln!(
        "library settled in {} ms: {} photos, first thumbnail {} ms",
        settled["settle_ms"], library["photos"], library["first_thumbnail_ms"]
    );
    let window = &settled["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    eprintln!(
        "window {:.0}x{:.0} logical px",
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    let photos = library["photos"].as_u64().unwrap_or(0);
    check(photos >= 1, "the folder has photos")?;
    check(
        settled["inspect"]["mode"] == "library",
        "the folder opens in the Library",
    )?;
    // The status is the Library's own, not Develop's before a photo opens.
    let status = settled["inspect"]["status"].as_str().unwrap_or_default();
    eprintln!("status: {status}");
    check(
        status == library["status"] && !status.is_empty() && status != "No photo open",
        "the Library reports its own status",
    )?;
    client.screenshot("01-library")?;
    client.check_labelled("the Library")?;
    demo.client = Some(client);
    demo.photos = photos;
    Ok(())
}
