use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    const CONTROL: &str = "light.exposure";
    const SLIDER: &str = "slider.light.exposure";
    let client = demo.client.as_mut().expect("connected demo");
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
    }
    show_panel_row(client, SLIDER)?;
    let exposure = |client: &mut Client| -> Result<f64, Box<dyn Error>> {
        number(&widget(client, SLIDER)?["value"]).ok_or("no Exposure slider value".into())
    };
    let shift = |client: &mut Client, pressed| {
        client.call("ui.modifier", json!({ "key": "shift", "pressed": pressed }))
    };
    let hover = |client: &mut Client, x| client.call("ui.hover", json!({ "id": SLIDER, "x": x }));
    let before = exposure(client)?;
    let direction = if before > 0.0 { -1.0 } else { 1.0 };
    let x = |n: f64| 0.5 + (n - 1.5) * 0.15 * direction;
    let width = number(&widget(client, SLIDER)?["rect"]["width"]).ok_or("no slider width")?;
    client.call(
        "ui.drag",
        json!({ "id": SLIDER, "x": x(0.0), "dx": (x(1.0) - x(0.0)) * width, "dy": 0, "release": false }),
    )?;
    let normal = exposure(client)?;
    shift(client, true)?;
    hover(client, x(1.0))?;
    let pressed = exposure(client)?;
    hover(client, x(2.0))?;
    let fine = exposure(client)?;
    shift(client, false)?;
    hover(client, x(2.0))?;
    let released = exposure(client)?;
    client.call("ui.release", json!({ "id": SLIDER, "x": x(3.0) }))?;

    let ordinary_delta = normal - before;
    check(
        (pressed - normal).abs() < 0.001 && (released - fine).abs() < 0.001,
        "pressing or releasing Shift at the same pointer position does not jump",
    )?;
    check(
        ordinary_delta.abs() > 0.5 && (fine - normal - 0.1 * ordinary_delta).abs() < 0.01,
        "the same pointer movement with Shift changes Exposure by a tenth as much",
    )?;
    let after = client.call("ui.inspect", json!({}))?;
    let committed = number(&after["controls"][CONTROL]).ok_or("no committed Exposure value")?;
    check(
        (committed - fine - ordinary_delta).abs() < 0.01,
        "releasing Shift restores normal speed",
    )?;
    client.execute("edit.undo", json!({}))?;
    check(
        (exposure(client)? - before).abs() < 0.001,
        "one undo restores the value from before the whole drag",
    )?;
    eprintln!(
        "fine slider drag: {ordinary_delta:+.2} EV normally, {:+.2} EV with Shift, no jumps",
        fine - normal,
    );
    Ok(())
}
