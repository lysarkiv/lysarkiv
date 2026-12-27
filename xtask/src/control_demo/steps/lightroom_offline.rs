use super::offline::DiskImage;
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    _only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let offline_import = context.dir.join("lightroom-offline");
    let _ = fs::remove_file(context.dir.join("control.json"));
    let start = offline_import.join("start");
    fs::create_dir_all(&start)?;
    Ok(Some(context.launch(
        "app-lightroom-offline.log",
        &offline_import.join("Archive.lysarkiv"),
        Some(&start),
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    lightroom_offline(
        app,
        context.dir,
        &context.dir.join("lightroom-offline"),
        &context.root.join(FIXTURES),
    )
}

/// File ▸ Import Lightroom Catalog… with a root on a volume that is not
/// connected (#227 step 5), in a launch of its own: the dry run names the
/// volume and how many photos import as offline; the import adds the roots
/// to FOLDERS and the photos as offline; Lightroom's previews become their
/// thumbnails in the background; Choose… offers the volume for the root
/// that is missing; and a disk image of that name, attached where the share
/// would mount, is adopted: the same photos, now indexed, with the
/// imported pick.
fn lightroom_offline(
    app: &mut App,
    dir: &Path,
    work: &Path,
    fixtures: &Path,
) -> Result<(), Box<dyn Error>> {
    let fixture = lightroom_import::synthetic::create_offline(&work.join("lightroom"))?;
    let volume = fixture
        .volume
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the volume has no name")?
        .to_owned();
    let lrcat = fs::read(&fixture.catalog)?;
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let inspect = client.call("ui.inspect", json!({}))?;
            if done(&inspect) {
                return Ok((inspect, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: lightroom {}, folders {}",
                    inspect["lightroom"], inspect["library"]["folders"]
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let catalog_path = fixture
        .catalog
        .to_str()
        .ok_or("the fixture path is not UTF-8")?
        .to_owned();
    let open = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        client.execute("lightroom.open", json!({ "path": catalog_path }))?;
        let (inspect, _) = wait(client, "the dry run", &|inspect| {
            inspect["lightroom"]["has_report"] == true && inspect["lightroom"]["busy"] == false
        })?;
        Ok(inspect["lightroom"].clone())
    };
    let root_of = |state: &Value, recorded: &str| -> Value {
        state["roots"]
            .as_array()
            .and_then(|roots| roots.iter().find(|root| root["recorded"] == recorded))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let the_volume = |inspect: &Value| -> Value {
        inspect["library"]["folders"]["volumes"]
            .as_array()
            .and_then(|volumes| {
                volumes
                    .iter()
                    .find(|entry| entry["name"] == volume.as_str())
            })
            .cloned()
            .unwrap_or(Value::Null)
    };

    // The dry run.
    let state = open(&mut client)?;
    let offline = root_of(&state, &fixture.offline_root);
    eprintln!(
        "lightroom offline: {} imported as offline; {}",
        state["counts"]["Imported as offline"], offline["status"]
    );
    check(
        state["counts"]["Imported as offline"] == "3" && state["counts"]["Missing"] == "1",
        "the dry run imports the volume's 3 photos as offline and misses 1",
    )?;
    check(
        offline["offline"] == true
            && offline["status"]
                == format!("{volume}: not connected; 3 photos will be imported as offline")
                    .as_str(),
        &format!("the volume's root is not connected ({offline})"),
    )?;
    client.screenshot("10-lightroom-offline")?;
    client.check_labelled("the Lightroom dialog with an offline root")?;

    // The import, and Lightroom's previews as thumbnails.
    client.execute("lightroom.import", json!({}))?;
    let (inspect, _) = wait(&mut client, "the import", &|inspect| {
        inspect["lightroom"]["dialog_open"] == false
    })?;
    let status = inspect["library"]["status"].as_str().unwrap_or_default();
    eprintln!("lightroom offline: {status}");
    check(
        status.contains("4 added (3 offline)") && status.contains("2 new folders in FOLDERS"),
        "the import adds 4 photos, 3 offline, and 2 folders",
    )?;
    let (inspect, took) = wait(&mut client, "Lightroom's thumbnails", &|inspect| {
        let thumbnails = &inspect["lightroom"]["thumbnails"];
        the_volume(inspect)["photos"] == 3
            && thumbnails["made"].as_u64() >= Some(2)
            && thumbnails["busy"] == false
    })?;
    let thumbnails = &inspect["lightroom"]["thumbnails"];
    eprintln!("lightroom offline: thumbnails {thumbnails} after {took} ms");
    check(
        the_volume(&inspect)["state"] != "online"
            && thumbnails["made"] == 2
            && thumbnails["without_preview"] == 1
            && thumbnails["failed"] == 0,
        "Lightroom's previews give the 2 offline photos that have one a thumbnail",
    )?;

    // Choose… offers the volume for the missing root.
    let state = open(&mut client)?;
    let choice = state["root_choices"]
        .as_array()
        .and_then(|choices| {
            choices
                .iter()
                .find(|choice| choice["label"] == format!("This root is on {volume}").as_str())
        })
        .and_then(|choice| choice["id"].as_str())
        .and_then(|id| id.strip_prefix("volume-"))
        .and_then(|id| id.parse::<i64>().ok())
        .ok_or_else(|| format!("Choose… offers {volume} ({})", state["root_choices"]))?;
    let gone = root_of(&state, &fixture.gone_root)["index"].clone();
    client.execute(
        "lightroom.remap",
        json!({ "index": gone, "volume": choice }),
    )?;
    let (inspect, _) = wait(&mut client, "the root on the volume", &|inspect| {
        inspect["lightroom"]["busy"] == false
            && root_of(&inspect["lightroom"], &fixture.gone_root)["offline"] == true
    })?;
    let pinned = root_of(&inspect["lightroom"], &fixture.gone_root);
    check(
        pinned["status"]
            == format!("{volume}: not connected; 1 photo will be imported as offline").as_str(),
        &format!("Choose… points the missing root at {volume} ({pinned})"),
    )?;
    client.screenshot("10-lightroom-offline-choose")?;
    client.execute("lightroom.cancel", json!({}))?;

    // The share mounts: the first scan adopts the photos.
    let share = work.join("share");
    for file in &fixture.offline_files {
        let target = share.join("Archive").join(file);
        fs::create_dir_all(target.parent().ok_or("no parent")?)?;
        let name = Path::new(file).file_name().ok_or("no file name")?;
        fs::copy(fixtures.join(name), target)?;
    }
    let Some(mut disk) = DiskImage::attach_as_volume(work, &volume, &share)? else {
        eprintln!("lightroom offline: no disk image at /Volumes/{volume}; adoption skipped");
        app.quit(&mut client)?;
        return Ok(());
    };
    let archive = disk.mount.join("Archive");
    client.execute("library.volume.refresh", json!({}))?;
    let (inspect, took) = wait(&mut client, "the share's adoption", &|inspect| {
        let entry = the_volume(inspect);
        entry["state"] == "online"
            && entry["photos"] == 3
            && entry["folders"][0]["missing"] == 0
            && inspect["library"]["scans"]
                .as_array()
                .is_some_and(Vec::is_empty)
    })?;
    eprintln!(
        "lightroom offline: {volume} adopted after {took} ms: {}",
        the_volume(&inspect)
    );
    let archive_text = archive.to_str().ok_or("the share is not UTF-8")?.to_owned();
    client.execute("library.open_folder", json!({ "path": archive_text }))?;
    let (inspect, _) = wait(&mut client, "the share's folder", &|inspect| {
        inspect["library"]["photos"] == 3
    })?;
    let mut picked = 0;
    for index in 0..3 {
        client.execute("library.select", json!({ "index": index }))?;
        let culling = client.call("ui.inspect", json!({}))?["library"]["culling"].clone();
        if culling["flag"] == "pick" && culling["rating"] == 3 {
            picked += 1;
        }
    }
    check(
        inspect["library"]["photos"] == 3 && picked == 1,
        "the adopted photos keep the pick and rating imported from Lightroom",
    )?;
    client.screenshot("10-lightroom-offline-adopted")?;
    check(
        fs::read(&fixture.catalog)? == lrcat,
        "the Lightroom catalog is unchanged",
    )?;
    app.quit(&mut client)?;
    disk.detach()?;
    Ok(())
}
