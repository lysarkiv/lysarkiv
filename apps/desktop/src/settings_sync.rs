//! Copy, paste and sync of develop settings (#58), and before/after.
//!
//! - **Copy** (Cmd-Shift-C) takes the current photo's committed settings,
//!   the photo open in Develop or the Library's current photo, after a
//!   checklist of groups. The groups are the registry's sections, so new
//!   sections appear without UI changes. Crop & Rotate is opt-in.
//! - **Paste** (Cmd-Shift-V) applies them to the photo open in Develop (one
//!   step of its history) or to the Library selection.
//! - **Sync** (Cmd-Shift-S) applies the current photo's settings to the rest
//!   of the Library selection, after the same checklist.
//! - **Reset All** (Cmd-Shift-R, #118) returns every develop setting of the
//!   photo open in Develop, or of the Library selection, to a never-edited
//!   photo's: one undo step, with the history kept.
//! - **Update to Current Process** (#140) moves the photo open in Develop,
//!   or the Library selection, to the latest process version, keeping every
//!   adjustment: one undo step, like Reset All.
//!
//! A paste, sync, reset or update onto several photos is one step of the
//! Library's undo stack, saved atomically ([`crate::library::settings`]).
//! The process version is never transferred. The checklist is remembered
//! for the session.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use catalog_sqlite::PhotoId;
use develop_settings::{Adjustments, DevelopSettings, ProcessVersion, Section, SettingsTransfer};
use slint::{ComponentHandle, VecModel};

use crate::library::LibraryController;
use crate::library::settings::{Pasted, RESET_ALL, RESET_GEOMETRY, UPDATE_PROCESS};
use crate::{AppWindow, Editor, LibraryState, SettingsGroup, SettingsSync};

/// What the checklist dialog will do when confirmed.
#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    Copy,
    Sync { targets: Vec<PhotoId> },
}

#[derive(Clone, Debug, PartialEq)]
struct Dialog {
    purpose: Purpose,
    source: Adjustments,
}

/// The copied settings and the checklist, Slint-free.
#[derive(Debug)]
pub struct Clipboard {
    chosen: Vec<Section>,
    copied: Option<SettingsTransfer>,
    dialog: Option<Dialog>,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self {
            chosen: SettingsTransfer::default_sections(),
            copied: None,
            dialog: None,
        }
    }
}

impl Clipboard {
    /// The checklist rows: every section in panel order.
    pub fn groups(&self) -> Vec<(Section, bool)> {
        Section::ALL
            .into_iter()
            .map(|section| (section, self.chosen.contains(&section)))
            .collect()
    }

    pub fn toggle(&mut self, index: usize) {
        let Some(&section) = Section::ALL.get(index) else {
            return;
        };
        if let Some(position) = self.chosen.iter().position(|chosen| *chosen == section) {
            self.chosen.remove(position);
        } else {
            self.chosen.push(section);
        }
    }

    pub fn set_all(&mut self, all: bool) {
        self.chosen = if all {
            Section::ALL.to_vec()
        } else {
            Vec::new()
        };
    }

    /// Opens the checklist for `purpose` with `source`'s settings.
    pub fn begin(&mut self, purpose: Purpose, source: Adjustments) {
        self.dialog = Some(Dialog { purpose, source });
    }

    pub fn purpose(&self) -> Option<&Purpose> {
        self.dialog.as_ref().map(|dialog| &dialog.purpose)
    }

    pub fn cancel(&mut self) {
        self.dialog = None;
    }

    /// Closes the checklist, returning what to do with the chosen groups.
    /// A copy is kept for Paste. `None` with no dialog or no group chosen
    /// (the dialog then stays open).
    pub fn confirm(&mut self) -> Option<(Purpose, SettingsTransfer)> {
        if self.chosen.is_empty() {
            return None;
        }
        let dialog = self.dialog.take()?;
        let transfer = SettingsTransfer::new(dialog.source, self.chosen.iter().copied());
        if dialog.purpose == Purpose::Copy {
            self.copied = Some(transfer.clone());
        }
        Some((dialog.purpose, transfer))
    }

    pub fn copied(&self) -> Option<&SettingsTransfer> {
        self.copied.as_ref()
    }
}

/// The groups of a transfer for status text, e.g. "Light, Crop & Rotate".
pub fn group_names(transfer: &SettingsTransfer) -> String {
    transfer
        .sections()
        .iter()
        .map(|section| section.label())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>, editor: &Rc<Editor>) {
    let clipboard = Rc::new(RefCell::new(Clipboard::default()));
    let groups = Rc::new(VecModel::<SettingsGroup>::default());
    let state = app.global::<SettingsSync>();
    state.set_groups(groups.clone().into());
    publish(app, &clipboard.borrow(), &groups);

    let ui = Ui {
        app: app.as_weak(),
        library: Rc::clone(library),
        editor: Rc::clone(editor),
        clipboard,
        groups,
        process_update: RefCell::new(None),
        preview_timer: slint::Timer::default(),
    };
    let ui = Rc::new(ui);

    let handler = Rc::clone(&ui);
    state.on_copy(move || handler.copy());
    let handler = Rc::clone(&ui);
    state.on_sync(move || handler.sync());
    let handler = Rc::clone(&ui);
    state.on_paste(move || handler.paste());
    let handler = Rc::clone(&ui);
    state.on_reset_all(move || handler.reset_all());
    let handler = Rc::clone(&ui);
    state.on_reset_geometry(move || handler.reset_geometry());
    let handler = Rc::clone(&ui);
    state.on_update_process(move || handler.update_process());
    let handler = Rc::clone(&ui);
    state.on_confirm(move || handler.confirm());
    let handler = Rc::clone(&ui);
    state.on_cancel(move || handler.cancel());
    let handler = Rc::clone(&ui);
    state.on_toggle_group(move |index| {
        if let Ok(index) = usize::try_from(index) {
            handler.clipboard.borrow_mut().toggle(index);
            handler.publish();
        }
    });
    let handler = Rc::clone(&ui);
    state.on_set_all(move |all| {
        handler.clipboard.borrow_mut().set_all(all);
        handler.publish();
    });
    crate::commands::output::register_settings(&editor.commands, app);
}

fn publish(app: &AppWindow, clipboard: &Clipboard, groups: &VecModel<SettingsGroup>) {
    let rows: Vec<SettingsGroup> = clipboard
        .groups()
        .into_iter()
        .map(|(section, checked)| SettingsGroup {
            id: section.id().into(),
            label: section.label().into(),
            checked,
        })
        .collect();
    groups.set_vec(rows);
    let state = app.global::<SettingsSync>();
    state.set_can_paste(clipboard.copied().is_some());
    let was_open = state.get_dialog_open();
    match clipboard.purpose() {
        Some(purpose) => {
            let (title, confirm) = match purpose {
                Purpose::Copy => ("Copy Settings", "Copy"),
                Purpose::Sync { .. } => ("Sync Settings", "Synchronize"),
            };
            state.set_dialog_title(title.into());
            state.set_confirm_label(confirm.into());
            state.set_dialog_open(true);
        }
        None => {
            state.set_dialog_open(false);
            if was_open {
                app.invoke_focus_current();
            }
        }
    }
}

struct Ui {
    app: slint::Weak<AppWindow>,
    library: Rc<RefCell<LibraryController>>,
    editor: Rc<Editor>,
    clipboard: Rc<RefCell<Clipboard>>,
    groups: Rc<VecModel<SettingsGroup>>,
    process_update: RefCell<Option<ProcessUpdate>>,
    preview_timer: slint::Timer,
}

enum UpdateTarget {
    Develop(image_domain::ImageId, PreviewInput),
    LibraryPhoto(PhotoId, PreviewInput),
    LibraryBatch { targets: Vec<PhotoId>, count: usize },
}

#[derive(Clone)]
struct PreviewInput {
    path: PathBuf,
    settings: DevelopSettings,
}

struct ProcessUpdate {
    target: UpdateTarget,
    cancel: Arc<AtomicBool>,
}

impl Drop for ProcessUpdate {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Ui {
    fn publish(&self) {
        if let Some(app) = self.app.upgrade() {
            publish(&app, &self.clipboard.borrow(), &self.groups);
        }
    }

    fn in_library(&self) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.global::<LibraryState>().get_active())
    }

    /// The photo whose settings are copied or synced from: the one open in
    /// Develop, or the Library's current photo.
    fn source(&self) -> Result<(Option<PhotoId>, Adjustments), String> {
        if self.in_library() {
            let id = self
                .library
                .borrow()
                .selected_id()
                .cloned()
                .ok_or("no photo selected")?;
            let settings = self.library.borrow_mut().settings_of(&id)?;
            return Ok((Some(id), settings.adjustments));
        }
        if self.editor.photo().is_none() {
            return Err("no photo open".to_owned());
        }
        self.editor.finish_crop();
        let edits = self.editor.edits.borrow();
        Ok((
            edits.photo_id().cloned(),
            edits.document().committed().adjustments.clone(),
        ))
    }

    fn copy(&self) {
        if self.process_update.borrow().is_some() {
            return;
        }
        match self.source() {
            Ok((_, adjustments)) => {
                self.clipboard
                    .borrow_mut()
                    .begin(Purpose::Copy, adjustments);
                self.set_note("Choose the groups to copy from this photo.".to_owned());
                self.publish();
            }
            Err(error) => self.report(format!("Cannot copy settings: {error}")),
        }
    }

    fn sync(&self) {
        if self.process_update.borrow().is_some() {
            return;
        }
        let (source, adjustments) = match self.source() {
            Ok(source) => source,
            Err(error) => return self.report(format!("Cannot sync settings: {error}")),
        };
        let Some(source) = source else {
            return self.report("Cannot sync settings: this photo is not in the archive".into());
        };
        let targets: Vec<PhotoId> = self
            .library
            .borrow()
            .selection_ids()
            .into_iter()
            .filter(|id| *id != source)
            .collect();
        if targets.is_empty() {
            return self.report(
                "Select the photos to sync to in the Library (Shift- or Cmd-click), \
                 then Sync again"
                    .into(),
            );
        }
        let count = targets.len();
        self.clipboard
            .borrow_mut()
            .begin(Purpose::Sync { targets }, adjustments);
        self.set_note(match count {
            1 => "Apply the chosen groups from the current photo to 1 other selected photo."
                .to_owned(),
            count => format!(
                "Apply the chosen groups from the current photo to {count} other selected photos."
            ),
        });
        self.publish();
    }

    fn confirm(&self) {
        if self.process_update.borrow().is_some() {
            self.confirm_process();
            return;
        }
        let confirmed = self.clipboard.borrow_mut().confirm();
        self.publish();
        let Some((purpose, transfer)) = confirmed else {
            return;
        };
        match purpose {
            Purpose::Copy => self.report(format!("Copied {}", group_names(&transfer))),
            Purpose::Sync { targets } => self.apply_to(&targets, &transfer, "Sync Settings"),
        }
    }

    fn cancel(&self) {
        if self.process_update.borrow_mut().take().is_some() {
            self.close_process_dialog();
        } else {
            self.clipboard.borrow_mut().cancel();
            self.publish();
        }
    }

    fn close_process_dialog(&self) {
        self.preview_timer.stop();
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<SettingsSync>();
            state.set_process_rendering(false);
            state.set_process_update(false);
            state.set_preview_pair(false);
            state.set_preview_before(Default::default());
            state.set_preview_after(Default::default());
        }
        self.publish();
    }

    fn paste(&self) {
        let Some(transfer) = self.clipboard.borrow().copied().cloned() else {
            return self.report("Copy settings first (Photo ▸ Copy Settings…)".into());
        };
        if self.in_library() {
            let targets = self.library.borrow().selection_ids();
            self.apply_to(&targets, &transfer, "Paste Settings");
            return;
        }
        self.editor.finish_crop();
        let change = self
            .editor
            .edits
            .borrow_mut()
            .paste(&transfer, "Paste Settings");
        self.editor.apply(Ok(change));
        if !change.needs_render() {
            self.report("Paste Settings: this photo already has these settings".into());
        }
    }

    /// Reset All (#118): the open photo as one step of its history, or the
    /// Library selection as one Library step.
    fn reset_all(&self) {
        self.editor.finish_crop();
        if self.in_library() {
            let targets = self.library.borrow().selection_ids();
            let reset = self.library.borrow_mut().reset_settings(&targets);
            self.applied(
                reset,
                |label| format!("{label}: every setting is back to its default"),
                || format!("{RESET_ALL}: the photos have no settings to reset"),
            );
            return;
        }
        if self.editor.photo().is_none() {
            return;
        }
        let change = self.editor.edits.borrow_mut().reset_all();
        self.editor.apply(Ok(change));
        if !change.needs_render() {
            self.report(format!("{RESET_ALL}: this photo has no settings to reset"));
        }
    }

    /// Reset Geometry (#169): the open photo's framing as one step of its
    /// history (in the crop tool while it is open, which stays open), or
    /// the Library selection's as one Library step.
    fn reset_geometry(&self) {
        if self.in_library() {
            self.editor.finish_crop();
            let targets = self.library.borrow().selection_ids();
            let reset = self.library.borrow_mut().reset_geometry(&targets);
            self.applied(
                reset,
                |label| format!("{label}: the framing is back to as shot"),
                || format!("{RESET_GEOMETRY}: the photos' framing is already as shot"),
            );
            return;
        }
        if self.editor.photo().is_none() {
            return;
        }
        if !self.editor.reset_geometry() {
            self.report(format!(
                "{RESET_GEOMETRY}: this photo's framing is already as shot"
            ));
        }
    }

    fn update_process(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<SettingsSync>();
        if state.get_dialog_open() {
            return;
        }
        let target = match self.process_target() {
            Ok(target) => target,
            Err(error) => return self.report(format!("{UPDATE_PROCESS}: {error}")),
        };
        let (preview, batch_count) = match &target {
            UpdateTarget::Develop(_, input) | UpdateTarget::LibraryPhoto(_, input) => {
                (Some(input.clone()), 0)
            }
            UpdateTarget::LibraryBatch { count, .. } => (None, *count),
        };
        let latest = ProcessVersion::LATEST.number();
        let cancel = Arc::new(AtomicBool::new(false));
        *self.process_update.borrow_mut() = Some(ProcessUpdate {
            target,
            cancel: Arc::clone(&cancel),
        });
        self.groups.set_vec(Vec::new());
        state.set_process_update(true);
        state.set_dialog_title("Update to Current Process".into());
        state.set_confirm_label("Update".into());
        state.set_preview_pair(preview.is_some());
        state.set_process_rendering(preview.is_some());
        state.set_process_ready(preview.is_none());
        if let Some(PreviewInput { path, settings }) = preview {
            state.set_before_caption(
                format!("Before · Process {}", settings.process_version.number()).into(),
            );
            state.set_after_caption(format!("After · Process {latest}").into());
            state.set_dialog_note("Rendering previews…".into());
            self.render_process_preview(path, settings, cancel);
        } else {
            let photos = if batch_count == 1 { "photo" } else { "photos" };
            state.set_dialog_note(
                format!("Update {batch_count} selected {photos} to process {latest}? Their adjustments will be kept.").into(),
            );
        }
        state.set_dialog_open(true);
    }

    fn render_process_preview(
        self: &Rc<Self>,
        path: PathBuf,
        settings: DevelopSettings,
        cancel: Arc<AtomicBool>,
    ) {
        let (sender, receiver) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("process-preview".into())
            .spawn(move || {
                crate::export::lower_priority();
                let result = crate::process_preview::render(&path, &settings, &cancel);
                let _ = sender.send(result);
            })
        {
            self.show_process_preview(Err(format!("Cannot start the preview: {error}")));
            return;
        }
        let ui = Rc::downgrade(self);
        self.preview_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(30),
            move || {
                let result = match receiver.try_recv() {
                    Ok(result) => {
                        result.map_err(|error| format!("Cannot render the preview: {error}"))
                    }
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err("Cannot render the preview: the worker stopped".into())
                    }
                };
                if let Some(ui) = ui.upgrade() {
                    ui.preview_timer.stop();
                    ui.show_process_preview(result);
                }
            },
        );
    }

    fn show_process_preview(&self, result: Result<crate::process_preview::Preview, String>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<SettingsSync>();
        state.set_process_rendering(false);
        match result {
            Ok(preview) => {
                let (before, after) = preview.images();
                state.set_preview_before(before);
                state.set_preview_after(after);
                state.set_dialog_note(preview.note.into());
                state.set_process_ready(true);
            }
            Err(error) => {
                eprintln!("photo-workflow warning: {error}");
                state.set_dialog_note(error.into());
            }
        }
    }

    fn process_target(&self) -> Result<UpdateTarget, String> {
        let preview = |path, settings: DevelopSettings| {
            if settings.process_version == ProcessVersion::LATEST {
                Err("this photo already uses the current process".to_owned())
            } else {
                Ok(PreviewInput { path, settings })
            }
        };
        if self.in_library() {
            let mut library = self.library.borrow_mut();
            let targets = library.selection_ids();
            let count = library.outdated_in_selection();
            if count == 0 {
                return Err("no selected photos need an update".into());
            }
            let [photo] = targets.as_slice() else {
                return Ok(UpdateTarget::LibraryBatch { targets, count });
            };
            let path = library
                .selected_photos()
                .first()
                .ok_or("the selected photo is unavailable")?
                .path
                .clone();
            let settings = library.settings_of(photo)?;
            Ok(UpdateTarget::LibraryPhoto(
                photo.clone(),
                preview(path, settings)?,
            ))
        } else {
            if self.editor.cropping() {
                return Err("finish cropping before previewing the update".into());
            }
            let path = self.editor.photo().ok_or("no photo open")?;
            let settings = self.editor.edits.borrow().document().committed().clone();
            Ok(UpdateTarget::Develop(
                self.editor.image_id.get(),
                preview(path, settings)?,
            ))
        }
    }

    fn confirm_process(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if !app.global::<SettingsSync>().get_process_ready() {
            return;
        }
        let Some(update) = self.process_update.borrow_mut().take() else {
            return;
        };
        self.close_process_dialog();
        let stale = || {
            self.report(format!(
                "{UPDATE_PROCESS}: the photo or selection changed; open a new preview"
            ))
        };
        match &update.target {
            UpdateTarget::LibraryPhoto(photo, input) => {
                if !self.in_library()
                    || self.library.borrow().selection_ids() != std::slice::from_ref(photo)
                {
                    return stale();
                }
                let current = self.library.borrow_mut().settings_of(photo);
                match current {
                    Ok(current) if current == input.settings => {
                        self.update_library(std::slice::from_ref(photo))
                    }
                    Ok(_) => stale(),
                    Err(error) => self.report(error),
                }
            }
            UpdateTarget::LibraryBatch { targets, count } => {
                if !self.in_library() {
                    return stale();
                }
                let library = self.library.borrow();
                let unchanged = library.selection_ids() == *targets
                    && library.outdated_in_selection() == *count;
                drop(library);
                if unchanged {
                    self.update_library(targets);
                } else {
                    stale();
                }
            }
            UpdateTarget::Develop(id, input) => {
                if self.in_library()
                    || self.editor.image_id.get() != *id
                    || self.editor.cropping()
                    || &input.settings != self.editor.edits.borrow().document().committed()
                {
                    return stale();
                }
                let change = self.editor.edits.borrow_mut().update_process();
                self.editor.apply(Ok(change));
            }
        }
    }

    fn update_library(&self, targets: &[PhotoId]) {
        let latest = ProcessVersion::LATEST.number();
        let updated = self.library.borrow_mut().update_process(targets);
        self.applied(
            updated,
            |label| format!("{label}: now process {latest}, settings kept"),
            || format!("{UPDATE_PROCESS}: the photos are already on process {latest}"),
        );
    }

    /// Paste or sync onto several photos: one Library undo step.
    fn apply_to(&self, targets: &[PhotoId], transfer: &SettingsTransfer, verb: &str) {
        // The open photo's editor must not hold an uncommitted crop.
        self.editor.finish_crop();
        let pasted = self
            .library
            .borrow_mut()
            .paste_settings(targets, transfer, verb);
        self.applied(
            pasted,
            |label| format!("{label}: {}", group_names(transfer)),
            || format!("{verb}: the photos already have these settings"),
        );
    }

    /// Reloads what a Library settings step changed and reports it.
    fn applied(
        &self,
        result: Result<Pasted, String>,
        done: impl FnOnce(&str) -> String,
        unchanged: impl FnOnce() -> String,
    ) {
        match result {
            Ok(pasted) => {
                crate::settings_changed(&self.library, &self.editor, &pasted.photos);
                self.report(match pasted.label {
                    Some(label) => done(&label),
                    None => unchanged(),
                });
            }
            Err(error) => {
                eprintln!("photo-workflow warning: {error}");
                self.report(error);
            }
        }
    }

    fn set_note(&self, note: String) {
        if let Some(app) = self.app.upgrade() {
            app.global::<SettingsSync>().set_dialog_note(note.into());
        }
    }

    fn report(&self, message: String) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.in_library() {
            self.library.borrow_mut().report(message);
        } else {
            app.set_status_label(message.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::CONTROLS;

    fn edited() -> Adjustments {
        let mut adjustments = Adjustments::default();
        for control in CONTROLS {
            control.set(&mut adjustments, control.maximum).expect("set");
        }
        adjustments.geometry.quarter_turns = 1;
        adjustments
    }

    #[test]
    fn the_checklist_lists_every_section_with_crop_spots_and_masks_off_by_default() {
        let clipboard = Clipboard::default();
        let groups = clipboard.groups();
        assert_eq!(groups.len(), Section::ALL.len());
        for (section, checked) in groups {
            let opt_in = matches!(section, Section::Geometry | Section::Spots | Section::Masks);
            assert_eq!(checked, !opt_in, "{section:?}");
        }
    }

    #[test]
    fn copy_keeps_the_chosen_groups_for_paste() {
        let mut clipboard = Clipboard::default();
        assert!(clipboard.confirm().is_none(), "no dialog open");
        clipboard.begin(Purpose::Copy, edited());
        for opt_in in [Section::Geometry, Section::Spots, Section::Masks] {
            let index = Section::ALL
                .iter()
                .position(|section| *section == opt_in)
                .expect("opt-in section");
            clipboard.toggle(index);
        }
        let (purpose, transfer) = clipboard.confirm().expect("copied");
        assert_eq!(purpose, Purpose::Copy);
        let mut sections = transfer.sections().to_vec();
        sections.sort_by_key(|section| Section::ALL.iter().position(|all| all == section));
        assert_eq!(sections, Section::ALL);
        assert_eq!(clipboard.copied(), Some(&transfer));
        assert!(clipboard.purpose().is_none(), "closed");
        assert_eq!(
            transfer.apply_to(&Adjustments::default()),
            edited(),
            "every group was chosen"
        );
    }

    #[test]
    fn nothing_chosen_keeps_the_dialog_open_and_sync_is_not_kept() {
        let mut clipboard = Clipboard::default();
        clipboard.begin(
            Purpose::Sync {
                targets: vec![PhotoId::from_catalog("b")],
            },
            edited(),
        );
        clipboard.set_all(false);
        assert!(clipboard.confirm().is_none());
        assert!(clipboard.purpose().is_some(), "still open");
        clipboard.set_all(true);
        let (purpose, _) = clipboard.confirm().expect("sync");
        assert!(matches!(purpose, Purpose::Sync { .. }));
        assert!(clipboard.copied().is_none(), "sync does not fill Paste");
        clipboard.begin(Purpose::Copy, edited());
        clipboard.cancel();
        assert!(clipboard.purpose().is_none());
        assert!(clipboard.copied().is_none());
    }
}
