use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    camera_profile(client, &demo.dir.join("camera-profile"))
}

/// The demo's camera profiles (#254): one synthetic profile, "Lysarkiv
/// Synthetic", per fixture camera, written by the demo (never an Adobe or
/// VSCO file) into its own folder, which every launch reads instead of
/// the machine's profile folders.
const SYNTHETIC_PROFILE: &str = "Lysarkiv Synthetic";
const PROFILE_CAMERAS: [&str; 4] = [
    "Fujifilm GFX 50R",
    "Fujifilm X-Pro2",
    "Nikon Z 50",
    "Pentax K10D",
];

pub(in crate::control_demo) fn write_synthetic_profiles(dir: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    for camera in PROFILE_CAMERAS {
        let parts = camera_profiles::synthetic_parts(SYNTHETIC_PROFILE, camera, 1.0);
        fs::write(
            dir.join(format!("{camera} {SYNTHETIC_PROFILE}.dcp")),
            camera_profiles::write(&parts),
        )?;
    }
    Ok(())
}

/// The camera profile (#254): the Profile section lists the synthetic
/// profile for the open photo's camera (and nothing from the machine's
/// folders); choosing it is one step that re-runs only the final pass and
/// changes the export; an unknown name is refused; undo, the export is
/// the plain photo's bytes again.
fn camera_profile(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    fs::create_dir_all(dir)?;
    // The profile folders are read in the background from launch; the
    // camera's list is null until they are.
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["camera_profiles"].is_null() {
        check(
            Instant::now() < deadline,
            "the camera profile folders are read",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    // The section starts collapsed, last in the panel.
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )?;
    show_panel_row(client, "develop.profile.choice")?;
    let before = client.screenshot("03-profile-none")?;
    let inspect = &before["inspect"];
    eprintln!(
        "profile: {} of {}",
        inspect["profile"], inspect["camera_profiles"]
    );
    check(
        inspect["profile"].is_null(),
        "the photo starts without a camera profile",
    )?;
    check(
        inspect["camera_profiles"]
            .as_array()
            .is_some_and(|installed| {
                installed.len() == 1 && installed[0]["name"] == SYNTHETIC_PROFILE
            }),
        "the camera's profiles are the demo's synthetic one alone",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    client.execute("develop.profile.set", json!({ "name": SYNTHETIC_PROFILE }))?;
    let chosen = client.screenshot("03-profile-synthetic")?;
    let inspect = &chosen["inspect"];
    check(
        inspect["profile"]["name"] == SYNTHETIC_PROFILE
            && inspect["profile"]["missing"] == false
            && inspect["profile"]["hash"]
                .as_str()
                .is_some_and(|hash| hash.len() == 64),
        "the profile is chosen by name and pinned to its file",
    )?;
    check(
        inspect["history"]["undo"] == format!("Undo Profile: {SYNTHETIC_PROFILE}").as_str(),
        "choosing a profile is one step",
    )?;
    let (was, now) = (runs(&before), runs(&chosen));
    eprintln!("profile: stage runs {was:?} -> {now:?}");
    check(
        was[..3] == now[..3] && now[3] > was[3],
        "a profile re-runs the final pass and nothing before it",
    )?;
    let profiled = export_once(client, &dir.join("synthetic"), EDGE)?;
    check(profiled != plain, "the profile changes the export")?;
    check(
        client
            .execute("develop.profile.set", json!({ "name": "Not Installed" }))
            .is_err(),
        "a profile the camera does not have is refused",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["profile"].is_null(),
        "undo returns to no profile",
    )?;
    check(
        export_once(client, &dir.join("undone"), EDGE)? == plain,
        "without a profile the export is the plain photo's bytes",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )?;
    eprintln!("profile: listed, chosen, refused, undone");
    Ok(())
}
