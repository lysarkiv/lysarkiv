use super::*;

pub(super) use camera_profile::write_synthetic_profiles;
pub(super) use dynamic_range::seed_dynamic_range;
pub(super) use lightroom_reference::seed_lightroom_reference;
pub(super) use process::seed_outdated;

struct Demo<'a> {
    app: &'a mut App,
    client: Option<Client>,
    dir: &'a Path,
    export: &'a Path,
    folder: &'a Path,
    outdated: Option<&'a str>,
    photos: u64,
    only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    None,
    Library,
    Culling,
    Develop,
    Outdated,
    Pair,
}

impl Group {
    fn timing(self) -> Option<&'static str> {
        match self {
            Self::Library => Some("01 library"),
            Self::Culling => Some("02 culling"),
            Self::Develop => Some("03 develop"),
            _ => None,
        }
    }

    fn enabled(self, demo: &Demo<'_>) -> bool {
        match self {
            Self::Pair => demo.photos >= 2,
            Self::Outdated => demo.outdated.is_some(),
            _ => true,
        }
    }
}

struct PrimaryStep {
    name: &'static str,
    group: Group,
    only: &'static [&'static str],
    run: fn(&mut Demo<'_>) -> Result<(), Box<dyn Error>>,
}

pub(super) struct LaunchContext<'a> {
    pub(super) root: &'a Path,
    pub(super) dir: &'a Path,
    pub(super) binary: &'a Path,
    pub(super) folder: &'a Path,
    pub(super) export: &'a Path,
    pub(super) profile_dir: &'a Path,
    pub(super) outdated: Option<&'a str>,
    pub(super) dynamic_range_folder: Option<&'a Path>,
    pub(super) reference: Option<&'a (PathBuf, PathBuf)>,
}

/// The film packs the app sees: the folder `FILM_PACKS` names, or an
/// empty one in the demo's folder (so a film look says its data is
/// missing).
fn film_packs(dir: &Path) -> PathBuf {
    std::env::var_os("FILM_PACKS")
        .filter(|packs| !packs.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("film-packs"))
}

impl LaunchContext<'_> {
    fn primary(&self) -> Result<App, Box<dyn Error>> {
        self.launch(
            "app.log",
            &self.dir.join("catalog.sqlite3"),
            Some(self.folder),
        )
    }

    fn launch(
        &self,
        log: &str,
        catalog: &Path,
        folder: Option<&Path>,
    ) -> Result<App, Box<dyn Error>> {
        let log = self.dir.join(log);
        eprintln!(
            "launching {} (log: {})",
            self.binary.display(),
            log.display()
        );
        let child = Command::new(self.binary)
            .current_dir(self.root)
            .arg("--control")
            .arg(self.dir)
            .arg("--catalog")
            .arg(catalog)
            // Never the user's presets folder (#188).
            .arg("--presets-root")
            .arg(self.dir.join("presets"))
            .args(folder)
            .env_remove("PHOTO_WORKFLOW_CONTROL")
            // Never the machine's Adobe or VSCO profiles (#254).
            .env(camera_profiles::ENV_DIRS, self.profile_dir)
            // Help's pages are recorded, never opened in a browser (#255).
            .env("PHOTO_WORKFLOW_NO_OPEN", "1")
            .env("PHOTO_WORKFLOW_PREFERENCES", self.dir.join("preferences"))
            // Move to Trash moves into the demo's folder, never the user's Trash (#316).
            .env("PHOTO_WORKFLOW_TRASH_DIR", self.dir.join("trash"))
            // Film packs from `FILM_PACKS`, never the user's (#479).
            .env("PHOTO_WORKFLOW_FILM_PACKS", film_packs(self.dir))
            .stdout(Stdio::null())
            .stderr(File::create(&log)?)
            .spawn()?;
        Ok(App {
            child,
            quit: None,
            log,
            budget: quit_budget(self.binary),
        })
    }
}

#[derive(PartialEq, Eq)]
enum LaunchMode {
    Full,
    Only,
    KeepOpen,
}

type Prepare = fn(&LaunchContext<'_>, bool) -> Result<Option<App>, Box<dyn Error>>;
type RunLaunch = fn(&mut App, &LaunchContext<'_>, &Steps) -> Result<(), Box<dyn Error>>;

struct LaunchStep {
    name: &'static str,
    mode: LaunchMode,
    only: &'static [&'static str],
    prepare: Prepare,
    run: RunLaunch,
}

macro_rules! registry {
    (
        primary { $($step:ident: ($name:literal, $group:ident, [$($key:literal),*]);)* }
        launches { $($launch:ident: ($label:literal, $mode:ident, [$($launch_key:literal),*]);)* }
    ) => {
        $(mod $step;)*
        $(mod $launch;)*

        const PRIMARY: &[PrimaryStep] = &[
            $(PrimaryStep { name: $name, group: Group::$group, only: &[$($key),*], run: $step::run },)*
        ];
        const RESTARTS: &[LaunchStep] = &[
            $(LaunchStep { name: $label, mode: LaunchMode::$mode, only: &[$($launch_key),*],
                prepare: $launch::prepare, run: $launch::run },)*
        ];
    };
}

// Order here is execution order, also for keys that run several steps.
// An empty name runs inside its group without a second timer.
registry! {
    primary {
        library: ("", Library, ["panels"]);
        about_window: ("about_window", Library, ["about"]);
        catalogs: ("catalogs", None, ["catalogs"]);
        info: ("info", Library, []);
        metadata_fresh: ("metadata fresh", Library, ["metadata-fresh"]);
        grid_return: ("grid return", Library, ["grid-return"]);
        survey_return: ("survey return", Library, ["survey-return"]);
        lightroom: ("lightroom", Library, ["lightroom"]);
        culling: ("", Culling, ["panels"]);
        filter: ("filter", Culling, []);
        collections: ("collections", Culling, []);
        folders: ("folders", Culling, []);
        library_messages: ("library messages", Culling, ["library-messages"]);
        keywords: ("keywords", Culling, []);
        smart_collections: ("smart_collections", Culling, ["smart-folders"]);
        smart_descriptive: ("smart descriptive", Culling, ["smart-descriptive"]);
        relink: ("relink", None, ["relink"]);
        import: ("import", None, ["import"]);
        import_copy: ("import copy", None, ["import"]);
        folder_sync: ("folder sync", None, ["folder-sync"]);
        develop_open: ("open", Develop, ["panels"]);
        panels: ("panels", Develop, ["panels"]);
        panes: ("panes", Develop, []);
        crop: ("crop", Develop, []);
        crop_panel: ("crop_panel", Develop, []);
        guided_perspective: ("guided_perspective", Develop, []);
        reset_all: ("reset_all", Develop, []);
        perspective: ("perspective", Develop, []);
        lens_profile: ("lens_profile", Develop, []);
        crop_lens_and_reset_geometry: ("crop_lens_and_reset_geometry", Develop, []);
        sharpening: ("sharpening", Develop, []);
        presence: ("presence", Develop, []);
        vignetting: ("vignetting", Develop, []);
        grain: ("grain", Develop, []);
        defringe: ("defringe", Develop, []);
        black_white: ("black_white", Develop, []);
        colour_mixer: ("colour_mixer", Develop, []);
        camera_profile: ("camera_profile", Develop, []);
        lut: ("lut", Develop, ["lut"]);
        tone_curve: ("tone_curve", Develop, []);
        colour_grading: ("colour_grading", Develop, []);
        presets: ("presets", Develop, []);
        presets_height: ("presets_height", Develop, ["presets-height"]);
        presets_favourites: ("presets_favourites", Develop, ["presets-favourites"]);
        film_look: ("film_look", Develop, ["film-look"]);
        film_panel: ("film panel", Develop, ["film-panel"]);
        preset_import: ("preset_import", Develop, ["presets-help"]);
        preset_profiles: ("preset profiles", Develop, ["preset-profiles"]);
        looks: ("looks", Develop, ["looks"]);
        preset_formats: ("preset_formats", Develop, ["presets-help"]);
        help_menu: ("help_menu", Develop, ["presets-help"]);
        clipping: ("clipping", Develop, []);
        spots: ("spots", Develop, []);
        masks: ("masks", Develop, []);
        mask_tool: ("mask_tool", Develop, []);
        mask_presets: ("mask_presets", Develop, ["mask-presets"]);
        panel_layout: ("panel_layout", Develop, ["panel-layout"]);
        section_switch: ("section_switch", Develop, ["section-switch"]);
        appearance: ("appearance", Develop, ["appearance"]);
        settings: ("settings", Develop, ["settings"]);
        settings_accent: ("settings_accent", Develop, ["settings", "appearance"]);
        settings_previews: ("settings_previews", Develop, ["settings", "previews"]);
        value_contrast: ("value_contrast", Develop, ["value-contrast"]);
        develop_tips: ("develop_tips", Develop, ["develop-tips"]);
        export: ("04 export", None, []);
        export_profiles: ("export-profiles", None, ["export-profiles"]);
        export_metadata: ("export metadata", None, ["export-metadata"]);
        nef: ("nef", None, ["nef", "export-profiles"]);
        tiers: ("tiers", None, ["tiers"]);
        noise_reduction: ("noise_reduction", None, ["noise-reduction"]);
        develop_spacing: ("develop_spacing", Outdated, ["develop-spacing"]);
        process: ("03 process", Outdated, ["process"]);
        zoom_controls: ("zoom controls", Pair, ["zoom-controls"]);
        compare: ("06 compare", Pair, []);
        loupe: ("11 loupe", Pair, ["survey-folder"]);
        info_overlay: ("11 info overlay", Pair, ["info-overlay", "survey-folder"]);
        info_overlay_size: ("11 info overlay size", Pair, ["info-overlay", "survey-folder"]);
        survey_folder: ("07 survey folder", None, ["survey-folder"]);
        offline: ("offline", None, ["offline"]);
    }
    launches {
        leave_develop: ("09 leave develop", Only, ["relaunch"]);
        relaunched: ("09 relaunched", Full, ["relaunch"]);
        dynamic_range: ("10 dynamic range", Full, []);
        exposure_bias: ("18 exposure bias", Full, ["exposure-bias"]);
        sidecar_writing: ("sidecar writing", Full, ["sidecar-writing"]);
        lightroom_reference: ("12 lightroom reference", Full, ["lightroom-reference"]);
        remove_photos: ("remove-photos", Full, ["remove-photos"]);
        versions: ("versions", Full, ["versions"]);
        stacks: ("stacks", Full, ["stacks"]);
        lightroom_offline: ("lightroom-offline", KeepOpen, ["lightroom-offline"]);
    }
}

mod survey;

pub(super) fn supports_only(key: &str) -> bool {
    PRIMARY.iter().any(|entry| entry.only.contains(&key))
        || RESTARTS.iter().any(|entry| entry.only.contains(&key))
}

pub(super) fn run(
    context: &LaunchContext<'_>,
    steps: &Steps,
    only: Option<&str>,
    keep_open: bool,
) -> Result<(), Box<dyn Error>> {
    if only.is_none_or(|key| PRIMARY.iter().any(|entry| entry.only.contains(&key))) {
        let mut app = context.primary()?;
        let mut demo = Demo {
            app: &mut app,
            client: None,
            dir: context.dir,
            export: context.export,
            folder: context.folder,
            outdated: context.outdated,
            photos: 0,
            only: only.is_some(),
        };
        let result = if let Some(key) = only {
            steps.time(key, || {
                let result = run_only(&mut demo, key);
                drop(demo.client.take());
                result.and_then(|()| demo.app.stop())
            })
        } else {
            let result = run_primary(&mut demo, steps);
            drop(demo.client.take());
            result.and_then(|()| demo.app.stop())
        };
        finish(&mut app, &result, only.is_some())?;
        result?;
    }

    for entry in RESTARTS.iter().filter(|entry| match only {
        Some(key) => entry.only.contains(&key),
        None => entry.mode != LaunchMode::Only,
    }) {
        let Some(mut app) = (entry.prepare)(context, only.is_some())? else {
            continue;
        };
        let result = steps.time(entry.name, || {
            (entry.run)(&mut app, context, steps)?;
            if only.is_none() && keep_open && entry.mode == LaunchMode::KeepOpen {
                Ok(())
            } else {
                app.stop()
            }
        });
        if entry.mode != LaunchMode::Only || result.is_err() {
            finish(&mut app, &result, only.is_some())?;
        }
        result?;
    }

    if only.is_none() {
        eprintln!(
            "control demo passed; screenshots in {}",
            context.dir.display()
        );
        if keep_open {
            eprintln!(
                "the app is still running; drive it with `cargo xtask control {} METHOD [PARAMS]`",
                context.dir.display()
            );
        }
    }
    Ok(())
}

fn finish(
    app: &mut App,
    result: &Result<(), Box<dyn Error>>,
    only: bool,
) -> Result<(), Box<dyn Error>> {
    if only {
        app.stop()?;
    } else if result.is_err() {
        // Kill an app the failed step left running without masking the step error.
        let _ = app.stop();
    }
    if result.is_err() {
        eprintln!("app log: {}", app.log.display());
    }
    Ok(())
}

fn run_primary(demo: &mut Demo<'_>, steps: &Steps) -> Result<(), Box<dyn Error>> {
    let mut group = Group::None;
    let mut timing = None;
    for entry in PRIMARY {
        if entry.group != group {
            drop(timing.take());
            group = entry.group;
            timing = group.timing().map(|name| steps.start(name));
        }
        if entry.group.enabled(demo) {
            if entry.name.is_empty() {
                (entry.run)(demo)?;
            } else {
                steps.time(entry.name, || (entry.run)(demo))?;
            }
        }
    }
    drop(timing);
    // Leave the panes resized for the next launch to remember (#160).
    let client = demo.client.as_mut().expect("connected demo");
    client.execute("view.develop", json!({}))?;
    for (pane, size) in [("side", REMEMBERED_SIDE), ("filmstrip", REMEMBERED_STRIP)] {
        client.call("ui.layout", json!({ "pane": pane, "size": size }))?;
    }
    demo.app.quit(client)
}

fn run_only(demo: &mut Demo<'_>, key: &str) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(demo.app, demo.dir)?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    demo.photos = settled["inspect"]["library"]["photos"]
        .as_u64()
        .unwrap_or(0);
    demo.client = Some(client);
    for entry in PRIMARY.iter().filter(|entry| entry.only.contains(&key)) {
        (entry.run)(demo)?;
    }
    demo.app.quit(demo.client.as_mut().expect("connected demo"))
}

/// Whether the current photo is the same one, in the same state. Viewing a
/// photo stores its preview when "Photos I've viewed" is on (#441), so
/// `stored_preview` may go from none to current, and only that way.
/// Everything else must not change.
pub(super) fn same_photo(before: &Value, after: &Value) -> bool {
    let strip = |photo: &Value| {
        let mut photo = photo.clone();
        if let Some(photo) = photo.as_object_mut() {
            photo.remove("stored_preview");
        }
        photo
    };
    let stored = (&before["stored_preview"], &after["stored_preview"]);
    let stored_ok = stored.0 == stored.1 || (stored.0.is_null() && stored.1 == "current");
    !before.is_null() && stored_ok && strip(before) == strip(after)
}
