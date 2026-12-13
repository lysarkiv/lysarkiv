use super::process::all_default;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    reset_all(client)
}

/// Photo ▸ Reset All Settings (#118): every control back to its default
/// as one undo step, and undo restores the edit.
fn reset_all(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("develop.reset_all", json!({}))?;
    let reset = client.screenshot("03-reset-all")?;
    let inspect = &reset["inspect"];
    eprintln!("reset all: {}", inspect["history"]);
    check(
        all_default(&inspect["controls"]),
        "Reset All returns every control to its default",
    )?;
    check(
        inspect["history"]["undo"] == "Undo Reset All",
        "Reset All is one undo step",
    )?;
    check(
        inspect["render"]["status"] == "settled",
        "the reset photo renders",
    )?;
    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let controls = &undone["inspect"]["controls"];
    check(
        controls["light.exposure"].as_f64() == Some(EXPOSURE)
            && controls["light.contrast"].as_f64() == Some(CONTRAST),
        "undo restores the edits",
    )
}
