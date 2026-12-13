use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let photos = demo.photos;
    if photos >= 2 {
        client.execute("library.select", json!({ "index": 1 }))?;
        client.execute("cull.flag", json!({ "flag": "reject" }))?;
        let rejected = client.call("ui.inspect", json!({}))?;
        check(
            rejected["library"]["culling"]["flag"] == "reject",
            "the second photo is rejected",
        )?;
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;
    client.execute("cull.rate", json!({ "stars": 4 }))?;
    let culled = client.screenshot("02-culled")?;
    let culling = &culled["inspect"]["library"]["culling"];
    eprintln!("culled: {culling}");
    check(
        culling["flag"] == "pick" && culling["rating"] == 4,
        "the first photo is picked with four stars",
    )?;
    Ok(())
}
