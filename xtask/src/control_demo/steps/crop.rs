use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    let develop_fit =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    client.execute("crop.toggle", json!({}))?;
    let crop = client.call("ui.widgets", json!({}))?;
    check(
        crop["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.iter().any(|widget| widget["id"] == "crop.done")),
        "the crop tool is open",
    )?;
    client.check_labelled("the crop tool")?;
    crop_view(client, &develop_fit)?;
    straighten_ruler(client)?;
    crop_zoomed_ruler(client)?;
    client.execute("crop.cancel", json!({}))?;
    Ok(())
}

/// The crop tool's straighten ruler (#120): its button turns it on, a line
/// drawn 4° down to the right turns the photo 4° anticlockwise and the
/// ruler goes off, with the tool still open; leaving a ruler turned on
/// again (Esc) turns nothing. The caller cancels the tool.
/// The crop tool's view (#142): it fits the photo turned at the largest
/// angle so far, not the whole square the photo turns in, so at 0° the
/// photo is about as large as at Develop's Fit; at 20° it fits the turned
/// photo, within the viewport.
fn crop_view(client: &mut Client, develop_fit: &Value) -> Result<(), Box<dyn Error>> {
    let size =
        |index: usize| number(&develop_fit["framing"]["output"][index]).ok_or("no framing output");
    let (width, height) = (size(0)?, size(1)?);
    let develop_zoom = number(&develop_fit["views"][0]["zoom"]).ok_or("no Develop zoom")?;
    check(
        develop_fit["views"][0]["fit"] == true,
        "Develop is at Fit before the crop tool",
    )?;
    let develop_width = width * develop_zoom;
    let level = client.screenshot("03-crop-0deg")?;
    let view = level["inspect"]["crop"]["view"].clone();
    eprintln!("crop view at 0°: {view} (Develop's Fit: {develop_width:.0} px wide)");
    let rect = |value: &Value| -> Option<[f64; 4]> {
        Some([
            number(&value[0])?,
            number(&value[1])?,
            number(&value[2])?,
            number(&value[3])?,
        ])
    };
    let photo = rect(&view["photo_on_screen"]).ok_or("no photo rect")?;
    let viewport = (
        number(&view["viewport"][0]).ok_or("no viewport")?,
        number(&view["viewport"][1]).ok_or("no viewport")?,
    );
    check(view["fit"] == true, "the crop tool opens at Fit")?;
    let shown = photo[2] - photo[0];
    // Fitting the whole square the photo turns in showed it at about
    // 55-60 % of Develop's Fit.
    let side = width.hypot(height).ceil();
    let square = width * viewport.0.min(viewport.1) / side;
    check(
        shown > 0.75 * develop_width && shown > 1.3 * square,
        "at 0° the photo is about as large as at Develop's Fit",
    )?;
    let inside = |photo: [f64; 4]| {
        photo[0] >= -0.5
            && photo[1] >= -0.5
            && photo[2] <= viewport.0 + 0.5
            && photo[3] <= viewport.1 + 0.5
    };
    check(inside(photo), "the photo is all in the viewport")?;
    // A lens profile (#92) bends the photo's outline past the output at its
    // corners, so the turned extent comes from the outline fitted at 0°.
    let level_fit = rect(&view["fit_rect"]).ok_or("no fit rect")?;
    let (width, height) = (level_fit[2] - level_fit[0], level_fit[3] - level_fit[1]);
    check(
        width + 0.5 >= size(0)? && height + 0.5 >= size(1)?,
        "at 0° the view fits at least the output",
    )?;

    client.execute("crop.straighten", json!({ "degrees": 20.0 }))?;
    let turned = client.screenshot("03-crop-20deg")?;
    let view = turned["inspect"]["crop"]["view"].clone();
    eprintln!("crop view at 20°: {view}");
    let fitted = rect(&view["fit_rect"]).ok_or("no fit rect")?;
    let (sin, cos) = 20_f64.to_radians().sin_cos();
    check(
        view["fit"] == true
            && (fitted[2] - fitted[0] - (width * cos + height * sin)).abs() < 2.0
            && (fitted[3] - fitted[1] - (width * sin + height * cos)).abs() < 2.0,
        "at 20° the view fits the turned photo",
    )?;
    let turned_photo = rect(&view["photo_on_screen"]).ok_or("no photo rect")?;
    check(
        inside(turned_photo) && turned_photo[2] - turned_photo[0] < shown,
        "the turned photo fits in the viewport",
    )?;
    client.execute("crop.straighten", json!({ "degrees": 0.0 }))?;
    let level_again = client.call("ui.inspect", json!({}))?;
    check(
        level_again["crop"]["view"]["zoom"] == view["zoom"],
        "back at 0° the view keeps the 20° fit and does not breathe",
    )?;
    client.check_labelled("the crop tool's view")
}

/// At 100 % in the crop tool (#142), the ruler draws at the pointer: the
/// screenshot holds the line mid-drag, and letting go levels it as at Fit.
fn crop_zoomed_ruler(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const TILT_DEGREES: f64 = 3.0;
    client.execute("crop.straighten", json!({ "degrees": 0.0 }))?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    // As a person would, once the zoom has glided there (#71).
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("crop.ruler", json!({}))?;
    let run = 360.0;
    let (dx, dy) = (run, -run * TILT_DEGREES.to_radians().tan());
    let canvas = json!({ "id": "crop.ruler.canvas", "x": 0.25, "y": 0.5 });
    let mut held = canvas.clone();
    held["dx"] = json!(dx);
    held["dy"] = json!(dy);
    held["release"] = json!(false);
    client.call("ui.drag", held)?;
    let drawing = client.screenshot("03-crop-zoomed-ruler")?;
    let state = drawing["inspect"]["crop"].clone();
    eprintln!("zoomed ruler: {}", state["view"]);
    check(
        number(&state["view"]["zoom"]) == Some(1.0) && state["view"]["fit"] == false,
        "the crop tool is at 100 %",
    )?;
    check(
        state["ruler"] == true && state["ruler_drawing"] == true,
        "the ruler line is drawn mid-drag",
    )?;
    let mut release = canvas;
    release["dx"] = json!(dx);
    release["dy"] = json!(dy);
    client.call("ui.release", release)?;
    let after = client.call("ui.inspect", json!({}))?["crop"].clone();
    check(
        after["ruler"] == false
            && number(&after["straighten"])
                .is_some_and(|degrees| (degrees - TILT_DEGREES).abs() < 0.2),
        "at 100 % the ruler levels the line as at Fit",
    )?;
    check(
        number(&after["view"]["zoom"]) == Some(1.0),
        "the ruler keeps the zoom",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    // Once it has glided there (#71).
    let fit = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]["crop"]["view"].clone();
    check(
        fit["fit"] == true,
        "F and the Fit preset fit the crop view again",
    )
}

fn straighten_ruler(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const TILT_DEGREES: f64 = 4.0;
    let crop = |inspect: &Value| inspect["inspect"]["crop"].clone();
    let history = client.call("ui.inspect", json!({}))?["history"].clone();
    client.call("ui.click", json!({ "id": "crop.ruler" }))?;
    let on = client.call("ui.inspect", json!({}))?;
    check(on["crop"]["ruler"] == true, "the Ruler button turns it on")?;
    client.check_labelled("the straighten ruler")?;
    let run = 300.0;
    client.call(
        "ui.drag",
        json!({
            "id": "crop.ruler.canvas",
            "x": 0.3,
            "y": 0.45,
            "dx": run,
            "dy": run * TILT_DEGREES.to_radians().tan(),
        }),
    )?;
    let levelled = client.screenshot("03-ruler")?;
    let state = crop(&levelled);
    eprintln!("ruler: {state}");
    check(state["ruler"] == false, "drawing a line ends the ruler")?;
    check(
        number(&state["straighten"]).is_some_and(|degrees| (degrees + TILT_DEGREES).abs() < 0.2),
        "the ruler levels the line",
    )?;
    check(state["changed"] == true, "the turn is a crop tool change")?;
    check(
        levelled["inspect"]["history"] == history,
        "nothing is recorded until Done",
    )?;
    // L and Esc run these two.
    client.execute("crop.ruler", json!({}))?;
    client.execute("crop.ruler_cancel", json!({}))?;
    let after = client.call("ui.inspect", json!({}))?;
    check(
        after["crop"]["ruler"] == false
            && number(&after["crop"]["straighten"]) == number(&state["straighten"]),
        "leaving the ruler keeps the tool and its angle",
    )
}
