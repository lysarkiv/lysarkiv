use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    client.execute("library.select", json!({"index": 0}))?;
    client.execute("view.develop", json!({}))?;
    capture(client, "develop-shown", 1)?;
    client.execute("view.zoom_controls", json!({}))?;
    capture(client, "develop-hidden", 0)?;

    client.execute("view.grid", json!({}))?;
    client.execute("library.compare", json!({}))?;
    compare::compare_settled(client, "zoom controls in Compare")?;
    capture(client, "compare-hidden", 0)?;
    client.execute("view.zoom_controls", json!({"shown": true}))?;
    capture(client, "compare-shown", 2)?;
    Ok(())
}

fn capture(client: &mut Client, state: &str, expected_bars: usize) -> Result<(), Box<dyn Error>> {
    client.screenshot(&format!("zoom-controls-{state}"))?;
    let found = client.call("ui.widgets", json!({"contains": ".zoom_bar"}))?;
    check(
        found["widgets"].as_array().map(Vec::len) == Some(expected_bars),
        &format!("{state}: expected {expected_bars} visible zoom bars: {found}"),
    )
}
