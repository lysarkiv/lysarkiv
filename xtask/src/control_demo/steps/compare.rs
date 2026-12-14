use super::develop_open::scroll_pans;
use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    compare(client)
}

/// The two sides of a comparison and the active one, once the open photo
/// has settled and the candidate shows its first frame.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Sides {
    select: String,
    candidate: String,
    active_pane: i64,
}

impl Sides {
    fn swapped(&self) -> (String, String) {
        (self.candidate.clone(), self.select.clone())
    }

    pub(super) fn names(&self) -> (String, String) {
        (self.select.clone(), self.candidate.clone())
    }
}

pub(super) fn compare_settled(client: &mut Client, stage: &str) -> Result<Sides, Box<dyn Error>> {
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    loop {
        let inspect = client.call("ui.inspect", json!({}))?;
        check(inspect["mode"] == "compare", &format!("{stage}: comparing"))?;
        let compare = &inspect["compare"];
        if compare["candidate_ready"] == true {
            let name = |key: &str| compare[key].as_str().unwrap_or_default().to_owned();
            let sides = Sides {
                select: name("select"),
                candidate: name("candidate"),
                active_pane: compare["active_pane"].as_i64().unwrap_or(-1),
            };
            eprintln!("{stage}: {sides:?}, linked {}", compare["linked"]);
            return Ok(sides);
        }
        if Instant::now() > deadline {
            return Err(format!("{stage}: the candidate never showed a frame: {compare}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Compare in the Library (#106): the first photo and the next side by
/// side; the candidate wins a pick (Shift+Right, Return) and S swaps with
/// linked panes; then a pick after an unlinked swap and relinking. Each
/// opens a prefetched photo beside the comparison, which crashed the app
/// (#103). D opens the active side in Develop, C compares again, and the
/// header's Done ends in the grid with the pair selected.
fn compare(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("view.grid", json!({}))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.compare", json!({}))?;
    let start = compare_settled(client, "compare")?;
    check(start.active_pane == 0, "the select's side is active")?;
    let layout = client.call("ui.inspect", json!({}))?["layout"].clone();
    check(
        layout["view"] == "compare"
            && layout["header"] == true
            && layout["side_panel"] == false
            && layout["filmstrip"] == true,
        &format!("Compare shows the header and the filmstrip: {layout}"),
    )?;
    client.check_labelled("Compare")?;

    client.execute("compare.switch", json!({ "side": "right" }))?;
    client.execute("compare.pick", json!({}))?;
    let picked = compare_settled(client, "switch and pick")?;
    check(
        picked.select == start.candidate,
        "the picked candidate moves to the left",
    )?;

    client.execute("compare.swap", json!({}))?;
    let swapped = compare_settled(client, "swap")?;
    check(swapped.names() == picked.swapped(), "S swaps the sides")?;

    client.execute("compare.link", json!({ "linked": false }))?;
    client.execute("compare.swap", json!({}))?;
    let unlinked = compare_settled(client, "unlinked swap")?;
    check(
        unlinked.names() == swapped.swapped(),
        "S swaps unlinked sides",
    )?;
    if unlinked.active_pane == 0 {
        client.execute("compare.switch", json!({ "side": "right" }))?;
    }
    client.execute("compare.link", json!({ "linked": true }))?;
    client.execute("compare.pick", json!({}))?;
    let relinked = compare_settled(client, "relinked pick")?;
    check(
        relinked.select == unlinked.candidate,
        "the picked candidate moves to the left of relinked sides",
    )?;

    scroll_pans(client, "compare.select", Some("06-compare-scrolled"))?;

    let shot = client.screenshot("06-compare")?;
    check(
        shot["inspect"]["library"]["culling"]["flag"] == "pick",
        "the picked photo is flagged",
    )?;

    // D opens the active side, the candidate here, in Develop.
    client.execute("compare.switch", json!({ "side": "right" }))?;
    client.execute("compare.develop", json!({}))?;
    let developed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let developed = &developed["inspect"];
    check(developed["mode"] == "develop", "D opens Develop")?;
    check(
        developed["file"]
            .as_str()
            .is_some_and(|file| file.ends_with(&relinked.candidate)),
        &format!(
            "D opens the active side, {} ({})",
            relinked.candidate, developed["file"]
        ),
    )?;

    // C compares the open photo with the next; Done ends in the grid with
    // both selected.
    client.execute("library.compare", json!({}))?;
    compare_settled(client, "compare from Develop")?;
    client.call("ui.click", json!({ "id": "compare.done" }))?;
    let ended = client.call("ui.inspect", json!({}))?;
    check(ended["mode"] == "library", "Done ends in the grid")?;
    check(
        ended["library"]["selection"] == 2,
        &format!("the pair is selected: {}", ended["library"]),
    )
}
