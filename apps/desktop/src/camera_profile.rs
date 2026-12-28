//! The Develop panel's Profile section (#254): the camera profiles
//! installed for the open photo's camera (`.dcp` files, read where they
//! are by the `camera-profiles` crate), the photo's choice and whether it
//! is missing.
//!
//! A choice is stored by name and by the chosen file's hash
//! ([`ProfileAdjustments`]), so it travels to other photos of the same
//! camera, to other cameras by name, and to presets. For a DNG whose
//! process renders with the profile it embeds (#284), *Embedded* and
//! *None* are explicit choices too (#293).

use std::path::Path;
use std::rc::Rc;

use camera_profiles::ProfileEntry;
use develop_settings::ProfileAdjustments;
use slint::{ComponentHandle, Model, SharedString, VecModel};

use crate::edits::EditController;
use crate::{AppWindow, Editor, ProfileState};

pub mod store;

/// What `develop.profile.set` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileRequest<'a> {
    /// No choice: the profile a DNG embeds where its process renders with
    /// one (#284), else none.
    Clear,
    /// *None* (#293): Lysarkiv's own colour, even for a DNG that embeds a
    /// profile.
    None,
    /// *Embedded* (#293): the profile the DNG embeds.
    Embedded,
    /// The open photo's camera's profile of this name.
    Named(&'a str),
    /// The `.dcp` file at this path, read where it is.
    File(&'a Path),
}

/// `develop.profile.set`: chooses the photo's camera profile (or none) as
/// one step.
pub fn set(editor: &Editor, request: ProfileRequest<'_>) -> Result<(), String> {
    let camera = editor.develop.camera_model();
    let (next, label) = resolve(request, camera.as_deref())?;
    editor.finish_crop();
    let change = editor.edits.borrow_mut().set_profile(next, &label);
    editor.apply(Ok(change));
    Ok(())
}

/// The photo's profile after `request` for a photo of `camera` (`None`
/// until it is open), and the step's label.
fn resolve(
    request: ProfileRequest<'_>,
    camera: Option<&str>,
) -> Result<(ProfileAdjustments, String), String> {
    match request {
        ProfileRequest::Clear => Ok((ProfileAdjustments::default(), "No Profile".to_owned())),
        ProfileRequest::None => Ok((ProfileAdjustments::none(), "No Profile".to_owned())),
        ProfileRequest::Embedded => Ok((
            ProfileAdjustments::embedded(),
            "Profile: Embedded".to_owned(),
        )),
        ProfileRequest::Named(name) => {
            let camera = camera.ok_or("no photo is open yet: its camera is not known")?;
            let profiles = camera_profiles::profiles_for(camera);
            let entry = profiles
                .iter()
                .find(|entry| entry.name == name)
                .ok_or_else(|| unknown(name, camera, &profiles))?;
            chosen(entry.name.as_str(), &entry.path)
        }
        ProfileRequest::File(path) => {
            let (_, profile) = camera_profiles::load(path)
                .map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
            let profile = profile.profile();
            if let Some(camera) = camera
                && camera_profiles::normalise_model(profile.camera_model())
                    != camera_profiles::normalise_model(camera)
            {
                return Err(format!(
                    "{} is a profile for the {}, not the {camera}",
                    path.display(),
                    profile.camera_model()
                ));
            }
            let name = if profile.name().is_empty() {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                profile.name().to_owned()
            };
            chosen(&name, path)
        }
    }
}

/// The choice of the file at `path`, named `name`: its hash pins the file.
fn chosen(name: &str, path: &Path) -> Result<(ProfileAdjustments, String), String> {
    let (hash, _) = camera_profiles::load(path)
        .map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
    Ok((
        ProfileAdjustments::from_file(name, &hash),
        format!("Profile: {name}"),
    ))
}

fn unknown(name: &str, camera: &str, profiles: &[ProfileEntry]) -> String {
    if profiles.is_empty() {
        format!("no camera profile `{name}`: none is installed for the {camera}")
    } else {
        let known: Vec<&str> = profiles.iter().map(|entry| entry.name.as_str()).collect();
        format!(
            "no camera profile `{name}` for the {camera}; installed: {}",
            known.join(", ")
        )
    }
}

/// Whether the photo's profile is missing for `camera`: chosen, but not
/// installed for it (it renders without one). Not missing while the photo
/// is not open or the folders or the file are still being read; never
/// waits for them (`camera_profiles::try_resolve`).
pub fn missing(profile: &ProfileAdjustments, camera: Option<&str>) -> bool {
    match (profile.choice(), camera) {
        (Some(choice), Some(camera)) => matches!(
            camera_profiles::try_resolve(choice, camera),
            camera_profiles::Lookup::Missing
        ),
        _ => false,
    }
}

/// Why the photo's profile is missing (#368), for the note under the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// One of Adobe's own profiles: the app's colour stands in, calmly.
    Adobe,
    /// A profile installed for other cameras, not this one.
    OtherCamera,
    /// Not installed on this Mac.
    NotInstalled,
}

impl NoteKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Adobe => "adobe",
            Self::OtherCamera => "other_camera",
            Self::NotInstalled => "not_installed",
        }
    }

    /// Calm notes are not warnings: nothing the user can install helps.
    pub fn calm(self) -> bool {
        matches!(self, Self::Adobe | Self::OtherCamera)
    }
}

/// The note for a missing profile (`None` when it is not missing): calm
/// for one of Adobe's or one made for other cameras, else "Profile not
/// installed".
pub fn note(profile: &ProfileAdjustments, camera: Option<&str>) -> Option<Note> {
    if !missing(profile, camera) {
        return None;
    }
    let name = profile.name.as_str();
    let (kind, text) = if camera_profiles::is_adobe_profile_name(name) {
        let name = camera_profiles::canonical_profile_name(name);
        (
            NoteKind::Adobe,
            format!("Lightroom used {name}; shown with Lysarkiv colour."),
        )
    } else if camera_profiles::has_profile_named(name) {
        (
            NoteKind::OtherCamera,
            format!(
                "{name} is not made for this camera ({}); shown with Lysarkiv colour.",
                camera.unwrap_or_default()
            ),
        )
    } else {
        (
            NoteKind::NotInstalled,
            format!(
                "Profile not installed: {name}. Shown with Lysarkiv colour until it is imported \
                 (Settings › Profiles)."
            ),
        )
    };
    Some(Note { kind, text })
}

/// The photo's profile for `ui.inspect`: null for no choice; `name` null
/// and `embedded` true or false for *Embedded* or *None* (#293).
pub fn inspect(profile: &ProfileAdjustments, camera: Option<&str>) -> serde_json::Value {
    if profile.is_default() {
        return serde_json::Value::Null;
    }
    let note = note(profile, camera);
    serde_json::json!({
        "name": (!profile.name.is_empty()).then_some(profile.name.as_str()),
        "hash": (!profile.hash.is_empty()).then_some(profile.hash.as_str()),
        "embedded": profile.embedded,
        "missing": note.is_some(),
        "note": note.as_ref().map(|note| serde_json::json!({
            "kind": note.kind.id(),
            "text": note.text,
        })),
    })
}

/// The profiles installed for the open photo's camera, for `ui.inspect`:
/// name and file; null until the photo is open or while the folders are
/// being read.
pub fn inspect_installed(camera: Option<&str>) -> serde_json::Value {
    match camera {
        Some(camera) if camera_profiles::index_ready() => serde_json::Value::Array(
            camera_profiles::profiles_for(camera)
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "name": entry.name,
                        "path": entry.path.display().to_string(),
                    })
                })
                .collect(),
        ),
        _ => serde_json::Value::Null,
    }
}

/// One menu entry: its label and its `develop.profile.set` parameters.
fn entry(label: &str, params: serde_json::Value) -> (SharedString, SharedString) {
    (label.into(), params.to_string().into())
}

/// The section's menu, summary and warning for the photo's profile:
/// "None", then the camera's profiles, plus the photo's own if the camera
/// lacks it. `embedded` is the profile the open DNG embeds when its
/// process renders with it (process 14, #284), which adds an *Embedded*
/// entry before *None* (#293).
pub fn sync(app: &AppWindow, edits: &EditController, camera: Option<&str>, embedded: Option<&str>) {
    let state = app.global::<ProfileState>();
    state.set_heading(i32::try_from(heading_index()).unwrap_or_default());
    let profile = edits.profile();
    let ready = camera_profiles::index_ready();
    let installed: Vec<String> = match (camera, ready) {
        (Some(camera), true) => camera_profiles::profiles_for(camera)
            .into_iter()
            .map(|installed| installed.name)
            .collect(),
        _ => Vec::new(),
    };
    let menu = menu(profile, &installed, embedded);
    let (names, params): (Vec<SharedString>, Vec<SharedString>) = menu.entries.into_iter().unzip();
    set_strings(&state.get_names(), &names, |model| state.set_names(model));
    set_strings(&state.get_params(), &params, |model| {
        state.set_params(model)
    });
    state.set_index(i32::try_from(menu.index).unwrap_or_default());
    state.set_has_profile(menu.summary.is_some());
    state.set_summary(menu.summary.unwrap_or_default().into());
    let note = note(profile, camera);
    state.set_missing(note.is_some());
    state.set_note_calm(note.as_ref().is_some_and(|note| note.kind.calm()));
    state.set_note(note.map(|note| note.text).unwrap_or_default().into());
    state.set_loading(!ready);
}

/// The Profile menu's entries (label, parameters), the selected one and
/// the collapsed heading's summary (`None` with nothing to name).
#[derive(Debug, PartialEq)]
struct Menu {
    entries: Vec<(SharedString, SharedString)>,
    index: usize,
    summary: Option<String>,
}

/// The menu for `profile` among the camera's `installed` profiles. With
/// an `embedded` profile that the file's process renders with, the first
/// entries are "Embedded (<name>)", selected without a choice (#284), and
/// "None", Lysarkiv's own colour (#293); otherwise "None" clears the choice.
fn menu(profile: &ProfileAdjustments, installed: &[String], embedded: Option<&str>) -> Menu {
    let embedded = embedded.map(|name| format!("Embedded ({name})"));
    let mut entries = match &embedded {
        Some(label) => vec![
            entry(label, serde_json::json!({ "name": "embedded" })),
            entry("None", serde_json::json!({ "name": "none" })),
        ],
        None => vec![entry("None", serde_json::json!({ "name": null }))],
    };
    let unnamed = entries.len();
    for name in installed {
        entries.push(entry(name, serde_json::json!({ "name": name })));
    }
    if profile.name.is_empty() {
        let (index, summary) = match embedded {
            Some(label) if profile.allows_embedded() => (0, Some(label)),
            Some(_) => (1, Some("None".to_owned())),
            None => (0, None),
        };
        return Menu {
            entries,
            index,
            summary,
        };
    }
    let index = match entries
        .iter()
        .skip(unnamed)
        .position(|(label, _)| label.as_str() == profile.name)
    {
        Some(found) => found + unnamed,
        None => {
            entries.push(entry(
                &profile.name,
                serde_json::json!({ "name": profile.name }),
            ));
            entries.len() - 1
        }
    };
    Menu {
        entries,
        index,
        summary: Some(profile.name.clone()),
    }
}

/// The section's heading index in `LayoutState.collapsed`.
fn heading_index() -> usize {
    crate::edits::panel_headings()
        .iter()
        .position(|heading| heading.id == crate::edits::PROFILE_HEADING)
        .unwrap_or_default()
}

/// Replaces a string model only when its contents change, so an open menu
/// is not rebuilt under the pointer on every sync.
fn set_strings(
    current: &slint::ModelRc<SharedString>,
    wanted: &[SharedString],
    set: impl FnOnce(slint::ModelRc<SharedString>),
) {
    let same = current.row_count() == wanted.len()
        && current.iter().zip(wanted).all(|(have, want)| have == *want);
    if !same {
        set(Rc::new(VecModel::from(wanted.to_vec())).into());
    }
}

/// How often the folders are checked for profiles installed, removed or
/// replaced (a few hundred `stat`s; read again only when one changed), so
/// installing a missing profile takes effect without a restart.
const FOLDER_RECHECK: std::time::Duration = std::time::Duration::from_secs(10);

/// Starts reading the profile folders in the background and keeps the
/// open photo's profile in step with what the background reads: whenever
/// `camera_profiles::settled` moves (the folders read, a file loaded) the
/// photo's profile is bound again, the panel refreshed and the library's
/// listener told (thumbnails and Survey key on the resolved profile); the
/// folders are checked again every [`FOLDER_RECHECK`]. The menu lists nothing but "None" and the
/// photo's own choice until the folders are read. Keep the timer for as
/// long as the window.
pub fn watch_folders(editor: &Rc<Editor>) -> Rc<slint::Timer> {
    camera_profiles::warm();
    let timer = Rc::new(slint::Timer::default());
    let weak = Rc::downgrade(editor);
    let poll = std::time::Duration::from_millis(200);
    let seen = std::cell::Cell::new(None);
    let refreshed = std::cell::Cell::new(std::time::Instant::now());
    timer.start(slint::TimerMode::Repeated, poll, move || {
        let Some(editor) = weak.upgrade() else {
            return;
        };
        let settled = camera_profiles::settled();
        if seen.replace(Some(settled)) != Some(settled) {
            editor.develop.rebind_profile();
            if let Some(app) = editor.app.upgrade() {
                editor.sync_ui(&app);
            }
            editor.profiles_settled();
        }
        if refreshed.get().elapsed() >= FOLDER_RECHECK {
            refreshed.set(std::time::Instant::now());
            camera_profiles::refresh();
        }
    });
    timer
}

/// A folder of synthetic profiles for "Test Camera X1" ("Lysarkiv Synthetic",
/// "Lysarkiv Synthetic Strong"), written once per test process and made the
/// only profile folder, so tests never read the machine's installed ones.
pub fn synthetic_profiles_for_tests() -> &'static Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "lysarkiv254-desktop-profiles-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("profiles folder");
        for (name, file, strength) in [
            ("Lysarkiv Synthetic", "synthetic.dcp", 1.0),
            ("Lysarkiv Synthetic Strong", "strong.dcp", 2.0),
        ] {
            let parts = camera_profiles::synthetic_parts(name, "Test Camera X1", strength);
            std::fs::write(dir.join(file), camera_profiles::write(&parts)).expect("profile");
        }
        camera_profiles::set_dirs(vec![dir.clone()]);
        dir
    })
}

/// Installs a synthetic profile `name` for `camera` into
/// [`synthetic_profiles_for_tests`]'s folder as `file`, once `name` is
/// settled as missing for it, and waits until a refresh resolves it.
pub fn install_later_for_tests(file: &str, name: &str, camera: &str) {
    let dir = synthetic_profiles_for_tests();
    let choice = image_domain::ProfileChoice::new(name, "");
    let wait = |want: fn(&camera_profiles::Lookup) -> bool, refresh: bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !want(&camera_profiles::try_resolve(choice, camera)) {
            assert!(std::time::Instant::now() < deadline, "{name} never settled");
            if refresh {
                camera_profiles::refresh();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait(|lookup| *lookup == camera_profiles::Lookup::Missing, false);
    let parts = camera_profiles::synthetic_parts(name, camera, 1.0);
    std::fs::write(dir.join(file), camera_profiles::write(&parts)).expect("profile");
    wait(
        |lookup| matches!(lookup, camera_profiles::Lookup::Resolved(_)),
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_missing_when_the_camera_has_none_of_its_name() {
        synthetic_profiles_for_tests();
        let camera = Some("Test Camera X1");
        assert!(camera_profiles::profiles_for("Test Camera X1").len() >= 2);
        assert!(camera_profiles::index_ready());
        // Never waits: missing once the background has looked.
        let settles = |profile: &ProfileAdjustments, camera: Option<&str>| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let choice = profile.choice().expect("chosen");
            while camera_profiles::try_resolve(choice, camera.expect("camera"))
                == camera_profiles::Lookup::Pending
            {
                assert!(std::time::Instant::now() < deadline, "still pending");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            missing(profile, camera)
        };
        let typo = ProfileAdjustments::named("KAdobe Standard");
        assert!(settles(&typo, camera));
        assert_eq!(
            note(&typo, camera),
            Some(Note {
                kind: NoteKind::Adobe,
                text: "Lightroom used Adobe Standard; shown with Lysarkiv colour.".to_owned(),
            })
        );
        assert!(!settles(
            &ProfileAdjustments::named("Lysarkiv Synthetic"),
            camera
        ));
        assert!(settles(&ProfileAdjustments::named("Not Installed"), camera));
        assert!(settles(
            &ProfileAdjustments::named("Lysarkiv Synthetic"),
            Some("Other Camera")
        ));
        let (chosen, _) =
            resolve(ProfileRequest::Named("Lysarkiv Synthetic Strong"), camera).unwrap();
        assert_eq!(chosen.name, "Lysarkiv Synthetic Strong");
        assert_eq!(chosen.hash.len(), 64);
        let error = resolve(ProfileRequest::Named("Absent"), camera).unwrap_err();
        assert!(error.contains("installed: Lysarkiv Synthetic"), "{error}");
        assert_eq!(
            inspect_installed(camera)
                .as_array()
                .map(|installed| installed.len()),
            Some(2)
        );
    }

    #[test]
    fn an_embedded_profile_names_the_unchosen_entry_and_the_summary() {
        let installed = vec!["Adobe Standard".to_owned()];
        let labels = |menu: &Menu| -> Vec<String> {
            menu.entries
                .iter()
                .map(|(label, _)| label.to_string())
                .collect()
        };
        let none = ProfileAdjustments::default();
        let plain = menu(&none, &installed, None);
        assert_eq!(labels(&plain), ["None", "Adobe Standard"]);
        assert_eq!((plain.index, plain.summary), (0, None));

        assert_eq!(plain.entries[0].1, r#"{"name":null}"#);
        // Pasted from a DNG that embeds one: still "None" here.
        for unnamed in [ProfileAdjustments::none(), ProfileAdjustments::embedded()] {
            let plain = menu(&unnamed, &installed, None);
            assert_eq!(labels(&plain), ["None", "Adobe Standard"]);
            assert_eq!((plain.index, plain.summary), (0, None));
        }

        // No choice and Embedded both select the embedded profile; None
        // (#293) is Lysarkiv's own colour.
        let apple = Some("Apple Embedded Color Profile");
        let both = [
            "Embedded (Apple Embedded Color Profile)",
            "None",
            "Adobe Standard",
        ];
        for unnamed in [none.clone(), ProfileAdjustments::embedded()] {
            let embedded = menu(&unnamed, &installed, apple);
            assert_eq!(labels(&embedded), both);
            assert_eq!(embedded.entries[0].1, r#"{"name":"embedded"}"#);
            assert_eq!(embedded.entries[1].1, r#"{"name":"none"}"#);
            assert_eq!(embedded.index, 0);
            assert_eq!(
                embedded.summary.as_deref(),
                Some("Embedded (Apple Embedded Color Profile)")
            );
        }
        let without = menu(&ProfileAdjustments::none(), &installed, apple);
        assert_eq!(labels(&without), both);
        assert_eq!(without.index, 1);
        assert_eq!(without.summary.as_deref(), Some("None"));

        // A chosen profile replaces the embedded one.
        let chosen = menu(
            &ProfileAdjustments::named("Adobe Standard"),
            &installed,
            apple,
        );
        assert_eq!(labels(&chosen), both);
        assert_eq!(chosen.index, 2);
        assert_eq!(chosen.summary.as_deref(), Some("Adobe Standard"));
        let elsewhere = menu(&ProfileAdjustments::named("Elsewhere"), &installed, apple);
        assert_eq!(elsewhere.index, 3);
        assert_eq!(labels(&elsewhere)[3], "Elsewhere");
    }

    #[test]
    fn none_needs_no_camera_and_a_name_needs_one() {
        let (clear, label) = resolve(ProfileRequest::Clear, None).unwrap();
        assert!(clear.is_default());
        assert_eq!(label, "No Profile");
        let (none, label) = resolve(ProfileRequest::None, None).unwrap();
        assert_eq!(none, ProfileAdjustments::none());
        assert_eq!(label, "No Profile");
        let (embedded, label) = resolve(ProfileRequest::Embedded, None).unwrap();
        assert_eq!(embedded, ProfileAdjustments::embedded());
        assert_eq!(label, "Profile: Embedded");
        let error = resolve(ProfileRequest::Named("Adobe Standard"), None).unwrap_err();
        assert!(error.contains("not known"), "{error}");
    }

    #[test]
    fn a_profile_file_is_chosen_by_its_name_and_hash_and_must_fit_the_camera() {
        let dir = std::env::temp_dir().join(format!("lysarkiv254-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("synthetic.dcp");
        let parts = camera_profiles::synthetic_parts("Lysarkiv Synthetic", "Test Camera X1", 1.0);
        std::fs::write(&path, camera_profiles::write(&parts)).unwrap();
        let (chosen, label) =
            resolve(ProfileRequest::File(&path), Some("TEST CAMERA X-1")).unwrap();
        assert_eq!(chosen.name, "Lysarkiv Synthetic");
        assert_eq!(chosen.hash.len(), 64);
        assert_eq!(label, "Profile: Lysarkiv Synthetic");
        let error = resolve(ProfileRequest::File(&path), Some("Other Camera")).unwrap_err();
        assert!(error.contains("Test Camera X1"), "{error}");
        assert!(resolve(ProfileRequest::File(&dir.join("absent.dcp")), None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_missing_without_a_choice_or_a_camera() {
        assert!(!missing(&ProfileAdjustments::default(), Some("Any")));
        assert!(!missing(&ProfileAdjustments::named("Adobe Standard"), None));
        assert_eq!(
            inspect(&ProfileAdjustments::default(), None),
            serde_json::Value::Null
        );
        assert!(!missing(&ProfileAdjustments::none(), Some("Any")));
        assert_eq!(
            inspect(&ProfileAdjustments::none(), Some("Any")),
            serde_json::json!({
                "name": null,
                "hash": null,
                "embedded": false,
                "missing": false,
                "note": null,
            })
        );
    }
}
