use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    offline_previews(client, demo.folder, demo.dir)
}

/// A disk image attached for the offline previews step, detached when
/// dropped.
pub(super) struct DiskImage {
    pub(super) mount: PathBuf,
    /// Attached at `mount` rather than at `/Volumes/<name>`.
    at_mount: bool,
    attached: bool,
}

impl DiskImage {
    /// A small APFS image at `dir/share.sparseimage`, attached at
    /// `dir/share` (an external volume to the app). `None` where `hdiutil`
    /// is unavailable.
    fn attach(dir: &Path) -> Result<Option<Self>, Box<dyn Error>> {
        if !cfg!(target_os = "macos") {
            return Ok(None);
        }
        let image = dir.join("share");
        let created = Command::new("hdiutil")
            .args([
                "create", "-quiet", "-size", "200m", "-fs", "APFS", "-type", "SPARSE",
            ])
            .args(["-volname", "Lysarkiv Demo Share"])
            .arg(&image)
            .status();
        if !created.is_ok_and(|status| status.success()) {
            return Ok(None);
        }
        let mount = dir.join("share-mount");
        fs::create_dir_all(&mount)?;
        let mut image = image.into_os_string();
        image.push(".sparseimage");
        let mut disk = Self {
            mount,
            at_mount: true,
            attached: false,
        };
        disk.reattach(Path::new(&image))?;
        Ok(Some(disk))
    }

    /// An APFS image at `dir/<name>.dmg` named `name` with `contents`,
    /// attached where macOS mounts it: `/Volumes/<name>`, as a share would
    /// be, with its files there from the start. `None` where `hdiutil` is
    /// unavailable or the name is taken.
    pub(super) fn attach_as_volume(
        dir: &Path,
        name: &str,
        contents: &Path,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        let mount = Path::new("/Volumes").join(name);
        if !cfg!(target_os = "macos") || mount.exists() {
            return Ok(None);
        }
        let image = dir.join(format!("{name}.dmg"));
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-fs", "APFS", "-format", "UDRW"])
            .args(["-volname", name, "-srcfolder"])
            .arg(contents)
            .arg(&image)
            .status();
        if !created.is_ok_and(|status| status.success()) {
            return Ok(None);
        }
        let mut disk = Self {
            mount,
            at_mount: false,
            attached: false,
        };
        disk.reattach(Path::new(&image))?;
        check(disk.mount.is_dir(), "the disk image mounts under /Volumes")?;
        Ok(Some(disk))
    }

    fn reattach(&mut self, image: &Path) -> Result<(), Box<dyn Error>> {
        let mut attach = Command::new("hdiutil");
        attach.args(["attach", "-quiet"]);
        // Not `-nobrowse`: the app ignores volumes the Finder hides.
        if self.at_mount {
            attach.arg("-mountpoint").arg(&self.mount);
        }
        let status = attach.arg(image).status()?;
        check(status.success(), "the demo share's disk image attaches")?;
        self.attached = true;
        Ok(())
    }

    pub(super) fn detach(&mut self) -> Result<(), Box<dyn Error>> {
        if self.attached {
            let status = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.mount)
                .status()?;
            check(status.success(), "the demo share's disk image detaches")?;
            self.attached = false;
        }
        Ok(())
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

/// Offline previews (#227, step 3) on a disk image standing in for a
/// share: a new share starts on *Viewed* (#526) and its photos' thumbnails
/// are durable; Previews… shows the disk all previews use and costs each
/// choice, and *All*, one click there, makes a preview of each in the
/// background; switching to *Selected* keeps them as viewed ones;
/// Available Offline, from the folder's menu, pins a folder and badges it;
/// and with the share detached nothing is evicted, the grid badges the
/// photo with only a thumbnail, the availability filter finds both kinds,
/// the Loupe shows the stored preview with its chip, Develop explains why
/// it is read-only and export reports what it skipped.
fn offline_previews(client: &mut Client, folder: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let Some(mut disk) = DiskImage::attach(dir)? else {
        eprintln!("offline previews: no hdiutil; skipped");
        return Ok(());
    };
    let originals: Vec<PathBuf> = {
        let mut originals: Vec<PathBuf> = fs::read_dir(folder)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| raw_loader::formats::is_raw_path(path))
            .collect();
        originals.sort();
        originals.truncate(3);
        originals
    };
    let year = disk.mount.join("2024");
    fs::create_dir_all(&year)?;
    for original in &originals {
        fs::copy(
            original,
            year.join(original.file_name().ok_or("no file name")?),
        )?;
    }
    let expected = originals.len() as u64;
    let year = year.canonicalize()?;
    let year_text = year.to_str().ok_or("the share is not UTF-8")?.to_owned();
    client.execute("library.volume.refresh", json!({}))?;
    client.execute("library.folder.add", json!({ "path": year_text }))?;
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: {} (marks {}, collections {}, sidebar {})",
                    library["offline_previews"],
                    library["offline_view"]["marks"],
                    library["offline_view"]["collections"],
                    library["collections"],
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let share_volume = |library: &Value| -> Option<Value> {
        library["folders"]["volumes"]
            .as_array()?
            .iter()
            .find(|volume| {
                volume["folders"].as_array().is_some_and(|folders| {
                    folders
                        .iter()
                        .any(|folder| folder["path"].as_str() == Some(year_text.as_str()))
                })
            })
            .cloned()
    };
    let (library, took) = wait(client, "the share's photos", &|library| {
        share_volume(library).is_some_and(|volume| volume["photos"] == expected)
            && library["scans"].as_array().is_some_and(Vec::is_empty)
    })?;
    let volume = share_volume(&library).ok_or("the share is not listed")?["id"].clone();
    eprintln!("offline previews: the share's {expected} photos catalogued in {took} ms");
    let previews_of = |library: &Value| -> Value {
        library["offline_previews"]["volumes"]
            .as_array()
            .and_then(|volumes| volumes.iter().find(|status| status["volume"] == volume))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let settled = |library: &Value| library["offline_previews"]["settled"] == true;

    // A new share starts on Viewed (#526); nothing is viewed yet.
    let (library, _) = wait(client, "the first pass", &|library| {
        settled(library) && !previews_of(library).is_null()
    })?;
    let status = previews_of(&library);
    let all = &status["choices"][3];
    eprintln!(
        "offline previews: {} (rules {}); All would pin {} photos, {} bytes more, {} bytes read",
        status["policy"], status["rules"], all["pinned"], all["more_disk_bytes"], all["read_bytes"]
    );
    check(
        status["policy"] == "viewed"
            && status["pinned"] == 0
            && status["thumbnail_only"] == expected
            && status["durable_thumbnails"] == expected,
        &format!("the share starts on Viewed with durable thumbnails only ({status})"),
    )?;
    check(
        all["pinned"] == expected
            && number(&all["more_disk_bytes"]).is_some_and(|bytes| bytes > 0.0),
        "Previews… costs All before switching",
    )?;

    // Previews… (#526, Offline Previews… before): the disk all previews
    // use, and the share's row, each choice with its cost.
    client.execute("library.previews.show", json!({}))?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let sheet = shown["inspect"]["library"]["offline_view"]["sheet"].clone();
    let position = sheet["volumes"]
        .as_array()
        .and_then(|rows| rows.iter().position(|row| row["volume"] == volume))
        .ok_or_else(|| format!("Previews… lists the share ({sheet})"))?;
    let row = &sheet["volumes"][position];
    let costs: Vec<&str> = row["choices"]
        .as_array()
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| choice["cost"].as_str())
                .collect()
        })
        .unwrap_or_default();
    eprintln!(
        "offline previews: the sheet shows {} ({}), costs {costs:?}; {}",
        row["name"], row["policy"], sheet["total"]
    );
    check(
        sheet["total"]
            .as_str()
            .is_some_and(|total| total.ends_with(" on this Mac")),
        &format!("Previews… shows the disk all previews use ({sheet})"),
    )?;
    check(
        sheet["open"] == true
            && row["policy"] == "viewed"
            && costs.len() == 4
            && costs[3].contains("about"),
        &format!("Previews… shows the share's policy and what All costs ({row})"),
    )?;
    client.screenshot("08-offline-previews-sheet")?;

    // All: one click, previews made in the background.
    let started = Instant::now();
    client.call(
        "ui.click",
        json!({ "id": format!("offline_previews.{position}.policy.all") }),
    )?;
    let (library, _) = wait(client, "All's previews", &|library| {
        settled(library) && previews_of(library)["offline_previews"] == expected
    })?;
    let status = previews_of(&library);
    let bytes = number(&status["bytes"]).unwrap_or(0.0);
    eprintln!(
        "offline previews: All made {expected} previews in {} ms, {:.0} kB each",
        started.elapsed().as_millis(),
        bytes / expected as f64 / 1000.0
    );
    check(
        status["pinned"] == expected && status["queued"] == 0 && bytes > 0.0,
        &format!("All pins a preview of every photo ({status})"),
    )?;
    check(
        library["offline_view"]["sheet"]["volumes"][position]["policy"] == "all",
        "the sheet shows All",
    )?;
    client.call("ui.click", json!({ "id": "offline_previews.done" }))?;
    let closed = client.call("ui.inspect", json!({}))?;
    check(
        closed["library"]["offline_view"]["sheet"]["open"] == false,
        "Done closes Previews…",
    )?;

    // To Selected: nothing is deleted; the previews are viewed ones.
    let started = Instant::now();
    client.execute(
        "library.previews.policy",
        json!({ "volume": volume, "policy": "selected" }),
    )?;
    let (library, _) = wait(client, "Selected", &|library| {
        settled(library) && previews_of(library)["policy"] == "selected"
    })?;
    let status = previews_of(&library);
    eprintln!(
        "offline previews: to Selected in {} ms",
        started.elapsed().as_millis()
    );
    check(
        status["pinned"] == 0 && status["offline_previews"] == expected,
        &format!("switching to Selected keeps the previews, unpinned ({status})"),
    )?;

    // Available Offline, from the folder's menu, pins its photos again
    // and badges the folder; choosing it again clears the mark.
    let widgets = client.call("ui.widgets", json!({ "contains": ":2024" }))?;
    let row = widgets["widgets"]
        .as_array()
        .and_then(|widgets| {
            widgets.iter().find_map(|widget| {
                widget["id"]
                    .as_str()
                    .filter(|id| id.starts_with("sidebar.folder.") && id.ends_with(":2024"))
                    .map(str::to_owned)
            })
        })
        .ok_or("FOLDERS lists the share's folder")?;
    let menu_pick = |client: &mut Client, row: &str| -> Result<(), Box<dyn Error>> {
        client.call("ui.click", json!({ "id": row, "button": "right" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.call("ui.click", json!({ "id": "sidebar.menu.offline-pin" }))?;
        Ok(())
    };
    menu_pick(client, &row)?;
    let (library, took) = wait(client, "the folder's mark", &|library| {
        settled(library) && previews_of(library)["pinned"] == expected
    })?;
    eprintln!("offline previews: Available Offline pinned the folder in {took} ms");
    let marks = &library["offline_view"]["marks"];
    check(
        marks.as_array().is_some_and(|marks| {
            marks.len() == 1 && marks[0]["folder"] == "2024" && marks[0]["mark"] == "pin"
        }),
        &format!("the folder is marked Available Offline ({marks})"),
    )?;
    widget(client, &row.replace("sidebar.", "sidebar.offline."))?;
    // Opened right of the badge, so both show.
    client.call(
        "ui.click",
        json!({ "id": row, "button": "right", "x": 0.9 }),
    )?;
    client.screenshot("08-offline-folder-menu")?;
    client.call("ui.click", json!({ "id": "sidebar.menu.offline-pin" }))?;
    let (library, _) = wait(client, "the folder's mark to clear", &|library| {
        settled(library) && previews_of(library)["pinned"] == 0
    })?;
    check(
        library["offline_view"]["marks"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "choosing Available Offline again clears the mark",
    )?;

    // A collection marked Available Offline pins its photo; its previews
    // discarded, the last photo keeps only its thumbnail.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": year_text }),
    )?;
    client.execute("library.select", json!({ "index": expected - 1 }))?;
    client.execute(
        "library.collection.new",
        json!({ "name": "Offline demo", "add": "selection" }),
    )?;
    let made = client.call("ui.inspect", json!({}))?;
    let collection = made["library"]["collections"]
        .as_array()
        .and_then(|collections| {
            collections
                .iter()
                .find(|collection| collection["name"] == "Offline demo")
        })
        .map(|collection| collection["id"].clone())
        .ok_or("the demo collection is listed")?;
    menu_pick(client, &format!("sidebar.collection.{collection}"))?;
    let (library, _) = wait(client, "the collection's mark", &|library| {
        settled(library) && previews_of(library)["pinned"] == 1
    })?;
    check(
        library["offline_view"]["collections"] == json!([collection]),
        "the collection is marked Available Offline",
    )?;
    widget(client, &format!("sidebar.offline.collection.{collection}"))?;
    menu_pick(client, &format!("sidebar.collection.{collection}"))?;
    client.execute(
        "library.previews.discard",
        json!({ "collection": collection }),
    )?;
    wait(client, "the collection's previews to go", &|library| {
        settled(library)
            && library["offline_view"]["collections"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && previews_of(library)["offline_previews"] == expected - 1
    })?;

    // The share goes away: its previews stay, even past the budget.
    disk.detach()?;
    client.execute("library.volume.refresh", json!({}))?;
    let (library, took) = wait(client, "the share to go offline", &|library| {
        settled(library) && previews_of(library)["online"] == false
    })?;
    let status = previews_of(&library);
    eprintln!("offline previews: the share went offline in {took} ms");
    check(
        status["offline_previews"] == expected - 1,
        &format!("nothing is evicted while the share is offline ({status})"),
    )?;
    offline_viewing(client, &year_text, expected)?;
    // Back to the demo folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    Ok(())
}

/// With the share offline: the grid's ◌ badge, the availability filter,
/// the Loupe from the stored preview and its chip, Develop's read-only
/// notice and export's skip report (#227 step 3).
fn offline_viewing(client: &mut Client, year: &str, expected: u64) -> Result<(), Box<dyn Error>> {
    client.execute("library.source", json!({ "kind": "folder", "path": year }))?;
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let inspect = settle(client)?;
    let badges = &inspect["library"]["offline_view"]["badges"];
    let thumbnail_only = badges
        .as_array()
        .and_then(|badges| badges.iter().position(|badge| badge == "◌"))
        .ok_or_else(|| format!("the grid badges the photo with only a thumbnail ({badges})"))?;
    check(
        badges.as_array().is_some_and(|badges| {
            badges.iter().filter(|badge| *badge == "").count() as u64 == expected - 1
        }),
        &format!("the other photos show their stored previews ({badges})"),
    )?;

    for (availability, shown) in [("available_offline", expected - 1), ("thumbnail_only", 1)] {
        client.execute("library.filter", json!({ "availability": availability }))?;
        let library = settle(client)?["library"].clone();
        eprintln!(
            "offline previews: {availability} shows {} of {expected}",
            library["shown"]
        );
        check(
            library["filter"]["availability"] == availability && library["shown"] == shown,
            &format!(
                "the availability filter's {availability} ({})",
                library["filter"]
            ),
        )?;
    }
    client.execute("library.filter", json!({ "availability": "any" }))?;

    // The Loupe shows the stored preview, read-only, with its chip.
    let stored = usize::from(thumbnail_only == 0);
    client.execute("library.select", json!({ "index": stored }))?;
    client.execute("view.loupe", json!({}))?;
    let loupe = client.screenshot("08-offline-loupe")?;
    let view = &loupe["inspect"]["library"]["offline_view"];
    let current = &loupe["inspect"]["library"]["current"];
    eprintln!(
        "offline previews: the Loupe shows {} with \"{}\"",
        current["offline_shows"], view["chip"]
    );
    check(
        view["active"] == true
            && view["chip"] == "Original offline"
            && current["offline_shows"] == "preview"
            && current["stored_preview"] == "current",
        &format!("the Loupe shows the stored preview offline ({view})"),
    )?;
    let delta = thumbnail_only as i64 - stored as i64;
    let step = |client: &mut Client, delta: i64| -> Result<(), Box<dyn Error>> {
        for _ in 0..delta.abs() {
            client.execute("nav.step", json!({ "delta": delta.signum() }))?;
        }
        Ok(())
    };
    step(client, delta)?;
    let view = settle(client)?["library"]["offline_view"].clone();
    check(
        view["chip"] == "Thumbnail only, original offline",
        &format!("the Loupe says when only the thumbnail is kept ({view})"),
    )?;

    // Develop: read-only, saying why.
    step(client, -delta)?;
    client.execute("view.develop", json!({}))?;
    let develop = client.screenshot("08-offline-develop")?;
    let view = &develop["inspect"]["library"]["offline_view"];
    check(
        develop["inspect"]["mode"] == "develop"
            && view["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains("not connected")),
        &format!("Develop explains that the original is offline ({view})"),
    )?;
    widget(client, "develop.offline_notice")?;

    // Export skips every offline original and says so.
    client.execute("view.grid", json!({}))?;
    client.execute("library.select_all", json!({}))?;
    client.execute("export.open", json!({}))?;
    let export = client.screenshot("08-offline-export")?;
    let status = &export["inspect"]["export"];
    eprintln!("offline previews: export says {}", status["status"]);
    check(
        status["dialog_open"] == false
            && status["status"].as_str().is_some_and(|status| {
                status.contains(&format!("{expected} photos skipped")) && status.contains("offline")
            }),
        &format!("export reports the offline photos it skipped ({status})"),
    )?;
    Ok(())
}
