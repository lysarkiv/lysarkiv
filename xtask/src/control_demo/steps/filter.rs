use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    filter(client, demo.photos)
}

fn filter(client: &mut Client, photos: u64) -> Result<(), Box<dyn Error>> {
    client.execute("library.filter", json!({ "flag": "pick", "on": true }))?;
    let picks = client.call("ui.inspect", json!({}))?;
    let library = &picks["library"];
    eprintln!(
        "filtered: {} shown, {}",
        library["shown"], library["filter"]
    );
    check(
        library["shown"] == 1 && library["filter"]["flags"] == json!(["pick"]),
        "the pick filter shows the picked photo only",
    )?;
    check(
        client
            .execute("library.select", json!({ "index": 1 }))
            .is_err_and(|error| error.to_string().contains("no photo at index 1")),
        "selecting past the filtered grid is an error",
    )?;
    if photos >= 2 {
        client.call("ui.click", json!({ "id": "filter.reject" }))?;
        let both = client.call("ui.inspect", json!({}))?;
        check(
            both["library"]["shown"] == 2
                && both["library"]["filter"]["flags"] == json!(["pick", "reject"]),
            "the Rejected chip runs library.filter too",
        )?;
    }
    client.execute("library.filter", json!({ "clear": true }))?;
    let cleared = client.call("ui.inspect", json!({}))?;
    check(
        cleared["library"]["shown"] == photos && cleared["library"]["filter"]["active"] == false,
        "clearing the filter shows every photo",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}
