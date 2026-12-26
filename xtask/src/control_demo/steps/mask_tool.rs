use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    mask_tool(client, &demo.dir.join("mask-tool"))
}

/// The Masks tool (#198): M opens it in place of the Develop panel; a
/// drag on the photo draws a linear mask from the top (after L) and a
/// radial one (after E), each one undo step, and the export darkens at
/// the top; the overlay (O) shows the selected mask without being an edit
/// or reaching the export; the brush (K) paints a mask that renders and
/// erases (X) back to the bytes before; a luminance range narrows the
/// linear mask, Pick sets a colour range from a click and a luminance
/// mask lifts the shadows (step 6); Cancel undoes everything since
/// the tool opened and the export is byte-identical to the one before.
fn mask_tool(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    let listed = |shot: &Value| {
        shot["inspect"]["masks"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let undo = |shot: &Value| shot["inspect"]["history"]["undo"].clone();
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let history = client.call("ui.inspect", json!({}))?["history"].clone();

    client.execute("develop.mask.toggle", json!({}))?;
    let opened = client.call("ui.inspect", json!({}))?;
    check(
        opened["mask_tool"].is_object() && opened["mask_tool"]["selected"].is_null(),
        "M opens the Masks tool with nothing selected",
    )?;
    let done = client.call("ui.widgets", json!({ "contains": "mask.done" }))?;
    check(
        done["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "the Masks panel replaces the Develop panel",
    )?;

    // L, then a drag down from the top of the photo.
    client.execute("develop.mask.draw", json!({ "kind": "linear" }))?;
    let found = client.call("ui.widgets", json!({ "contains": "mask.canvas" }))?;
    let height = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "mask.canvas"))
        .and_then(|widget| number(&widget["rect"]["height"]))
        .ok_or("the Masks tool's canvas is on screen")?;
    client.call(
        "ui.drag",
        json!({ "id": "mask.canvas", "x": 0.5, "y": 0.12, "dx": 0, "dy": height * 0.3 }),
    )?;
    let linear = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&linear).len() == 1 && listed(&linear)[0]["kind"] == "linear",
        "a drag after L draws a linear mask",
    )?;
    check(
        undo(&linear) == "Undo Add Linear Mask",
        &format!("drawing it is one step ({})", undo(&linear)),
    )?;
    client.execute("develop.mask.set", json!({ "exposure": -1.5 }))?;

    // E, then a drag out from the lower right.
    client.execute("develop.mask.draw", json!({ "kind": "radial" }))?;
    client.call(
        "ui.drag",
        json!({ "id": "mask.canvas", "x": 0.7, "y": 0.65, "dx": height * 0.15, "dy": height * 0.1 }),
    )?;
    client.execute(
        "develop.mask.set",
        json!({ "exposure": 0.7, "saturation": -40 }),
    )?;
    let drawn = client.screenshot("03-mask-tool-drawn")?;
    let masks = listed(&drawn);
    let tool = &drawn["inspect"]["mask_tool"];
    eprintln!("mask tool: {} {}", drawn["inspect"]["masks"], tool);
    check(
        masks.len() == 2 && masks[1]["kind"] == "radial" && masks[1]["name"] == "Radial 1",
        "a drag after E draws a radial mask",
    )?;
    check(
        tool["selected"] == 1
            && tool["on_screen"]
                .as_array()
                .is_some_and(|marks| marks.len() == 2),
        "the tool draws both masks with the new one selected",
    )?;
    client.check_labelled("the Masks tool")?;
    let masked = export_once(client, &dir.join("drawn"), EDGE)?;
    let (top, _) = band_difference(&plain, &masked)?;
    eprintln!("mask tool: export mean darkening at the top {top:.2}");
    check(top > 5.0, "the mask drawn by pointer renders in the export")?;

    client.execute("develop.mask.select", json!({ "index": 0 }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": true }))?;
    let tinted = client.screenshot("03-mask-tool-overlay")?;
    check(
        tinted["inspect"]["mask_tool"]["overlay"]["shown"] == true,
        "O shows the overlay",
    )?;
    check(
        tinted["inspect"]["history"] == drawn["inspect"]["history"],
        "the overlay is not an edit",
    )?;
    let shown = export_once(client, &dir.join("tinted"), EDGE)?;
    check(shown == masked, "the export never shows the overlay")?;
    client.call("ui.theme", json!({ "name": "warm" }))?;
    client.screenshot("08-warm-mask-tool")?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": false }))?;

    // K, then a drag across the lower part of the photo paints a brush
    // mask (#198 step 5); the brush stays armed, and X then a wider,
    // hard-edged drag along the same path erases it all. The eraser
    // can keep points farther apart, including near the end of the drag.
    client.execute("develop.mask.draw", json!({ "kind": "brush" }))?;
    client.execute("develop.mask.brush", json!({ "radius": 0.03 }))?;
    let width = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "mask.canvas"))
        .and_then(|widget| number(&widget["rect"]["width"]))
        .ok_or("the Masks tool's canvas has a width")?;
    let stroke = json!({ "id": "mask.canvas", "x": 0.25, "y": 0.85, "dx": width * 0.5, "dy": 0 });
    client.call("ui.drag", stroke.clone())?;
    client.execute("develop.mask.set", json!({ "exposure": 1.5 }))?;
    let brushed = client.screenshot("03-mask-tool-brush")?;
    let masks = listed(&brushed);
    let tool = &brushed["inspect"]["mask_tool"];
    eprintln!(
        "mask tool: brush {} {}",
        masks.last().unwrap_or(&Value::Null),
        tool["brush"]
    );
    check(
        masks.len() == 3
            && masks[2]["kind"] == "brush"
            && masks[2]["strokes"]
                .as_array()
                .is_some_and(|strokes| strokes.len() == 1),
        "a drag after K paints a brush mask with one stroke",
    )?;
    check(
        tool["mode"] == "brush" && tool["selected"] == 2,
        "the brush stays armed on its mask",
    )?;
    let painted = export_once(client, &dir.join("brushed"), EDGE)?;
    let (brushed_top, brushed_bottom) = band_changed(&masked, &painted)?;
    eprintln!(
        "mask tool: the brush changes {:.1}% of the bottom's pixels, {:.2}% of the top's",
        brushed_bottom * 100.0,
        brushed_top * 100.0
    );
    check(
        brushed_bottom > 0.02,
        "the brush stroke renders in the export",
    )?;
    check(brushed_top < 0.001, "the brush leaves the top alone")?;
    client.execute("develop.mask.erase", json!({}))?;
    client.execute(
        "develop.mask.brush",
        json!({ "radius": 0.08, "feather": 0, "flow": 100 }),
    )?;
    client.call("ui.drag", stroke)?;
    let erased = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undo(&erased) == "Undo Erase Stroke",
        &format!("erasing is one step ({})", undo(&erased)),
    )?;
    let erased = export_once(client, &dir.join("erased"), EDGE)?;
    check(
        erased == masked,
        "erased all along its stroke the export is byte-identical to the one before",
    )?;
    client.execute("develop.mask.erase", json!({}))?;
    client.execute("develop.mask.draw", json!({ "kind": "none" }))?;

    // Ranges and components (#198 step 6): the linear mask narrowed to the
    // bright darkens the top less; Pick sets a subtracted colour range from
    // a click on the photo; a luminance mask on its own lifts the shadows.
    client.execute(
        "develop.mask.component.add",
        json!({ "index": 0, "kind": "luminance", "low": 55, "feather": 20 }),
    )?;
    let narrowed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undo(&narrowed) == "Undo Add Luminance Component",
        &format!("a component is one step ({})", undo(&narrowed)),
    )?;
    let sky = &listed(&narrowed)[0];
    check(
        sky["kind"] == "combined" && sky["components"][1]["mode"] == "intersect",
        &format!("a range intersects by default: {sky}"),
    )?;
    client.execute("develop.mask.select", json!({ "index": 0, "component": 1 }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": true }))?;
    let shot = client.screenshot("03-mask-tool-luminance-component")?;
    check(
        shot["inspect"]["mask_tool"]["component"] == 1,
        "the luminance component is selected",
    )?;
    let ranged = export_once(client, &dir.join("narrowed"), EDGE)?;
    let (ranged_top, _) = band_difference(&plain, &ranged)?;
    eprintln!(
        "mask tool: a luminance range keeps {ranged_top:.2} of {top:.2} darkening at the top"
    );
    check(
        ranged_top > 0.5 && ranged_top < top,
        "narrowed to the bright, the gradient darkens the top less",
    )?;
    client.execute(
        "develop.mask.component.add",
        json!({ "index": 0, "kind": "colour", "mode": "subtract" }),
    )?;
    client.execute("develop.mask.pick", json!({ "index": 0, "component": 2 }))?;
    let armed = client.call("ui.inspect", json!({}))?;
    check(
        armed["mask_tool"]["picking"] == true && armed["mask_tool"]["component"] == 2,
        "Pick arms on the colour range",
    )?;
    client.call(
        "ui.click",
        json!({ "id": "mask.canvas", "x": 0.5, "y": 0.3 }),
    )?;
    let picked = client.screenshot("03-mask-tool-colour-pick")?;
    eprintln!("mask tool: picked {}", listed(&picked)[0]["components"][2]);
    check(
        undo(&picked) == "Undo Pick Mask Colour"
            && picked["inspect"]["mask_tool"]["picking"] == false,
        &format!("a click picks the colour as one step ({})", undo(&picked)),
    )?;
    client.execute(
        "develop.mask.add",
        json!({ "kind": "luminance", "low": 0, "high": 25, "feather": 40 }),
    )?;
    client.execute(
        "develop.mask.set",
        json!({ "shadows": 60, "exposure": 0.5 }),
    )?;
    let shadows = client.screenshot("03-mask-tool-luminance-mask")?;
    let added = listed(&shadows);
    check(
        added.last().is_some_and(|mask| mask["kind"] == "luminance")
            && shadows["inspect"]["mask_tool"]["overlay"]["shown"] == true,
        "a luminance mask on its own, under the overlay",
    )?;
    client.check_labelled("the Masks tool's components")?;
    let lifted = export_once(client, &dir.join("shadows"), EDGE)?;
    check(lifted != ranged, "the luminance mask renders in the export")?;
    client.execute("develop.mask.overlay", json!({ "enabled": false }))?;

    client.execute("develop.mask.cancel", json!({}))?;
    let cancelled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        cancelled["inspect"]["mask_tool"].is_null() && listed(&cancelled).is_empty(),
        "Cancel closes the tool and undoes its masks",
    )?;
    check(
        cancelled["inspect"]["history"] == history,
        "Cancel leaves the history as it was",
    )?;
    let undone = export_once(client, &dir.join("cancelled"), EDGE)?;
    check(
        undone == plain,
        "after Cancel the export is byte-identical to the one before",
    )?;
    eprintln!(
        "mask tool: linear and radial drawn, brush painted and erased, ranges and \
         components, overlay, cancelled"
    );
    Ok(())
}
