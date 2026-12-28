//! Render Previews for This Folder (#526) in the Library: starts
//! [`library_index::OfflinePreviews::render_folder`] for the source's
//! folder, shows its progress in a bar along the bottom of the window with
//! Stop, and once it ends what it did, with Dismiss.

use std::path::{Path, PathBuf};

use library_index::{FolderRender, FolderRenderState};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::collections::Source;
use super::folders::Place;
use super::{LibraryController, folder_name, group_digits};
use crate::OfflinePreviewsState;

impl LibraryController {
    /// The folder the source shows, and whether its subfolders count: a
    /// folder as Include Subfolders says, or a whole volume.
    fn render_target(&self) -> Option<(PathBuf, bool)> {
        match self.source()? {
            Source::Folder(folder) => Some((folder.clone(), self.folders.subfolders)),
            Source::Volume(volume) => Some((self.place_path(&Place::Volume(*volume))?, true)),
            _ => None,
        }
    }

    /// Render Previews for This Folder: makes the missing and stale saved
    /// previews of every photo in `folder` (the source's without it), in
    /// the background.
    pub fn render_folder_previews(&mut self, folder: Option<(&Path, bool)>) -> Result<(), String> {
        let (folder, subfolders) = match folder {
            Some((folder, subfolders)) => (folder.to_path_buf(), subfolders),
            None => self
                .render_target()
                .ok_or("the source is not a folder or volume")?,
        };
        let offline = self
            .offline
            .as_ref()
            .ok_or("saved previews are unavailable")?;
        offline.render_folder(&folder, subfolders);
        self.publish_folder_render();
        Ok(())
    }

    /// Stops Render Previews for This Folder; what it made stays.
    pub fn stop_folder_previews(&mut self) -> Result<(), String> {
        let offline = self
            .offline
            .as_ref()
            .ok_or("saved previews are unavailable")?;
        offline.stop_folder_render();
        self.publish_folder_render();
        Ok(())
    }

    /// Hides the bar of a render that has ended.
    pub fn dismiss_folder_previews(&mut self) -> Result<(), String> {
        let offline = self
            .offline
            .as_ref()
            .ok_or("saved previews are unavailable")?;
        offline.dismiss_folder_render();
        self.publish_folder_render();
        Ok(())
    }

    /// Shows the render's progress, or what it did, in its bar.
    pub(super) fn publish_folder_render(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let render = self
            .offline
            .as_ref()
            .and_then(|offline| offline.folder_render());
        let state = app.global::<OfflinePreviewsState>();
        state.set_render_visible(render.is_some());
        let Some(render) = render else {
            return;
        };
        state.set_render_running(render.state == FolderRenderState::Running);
        state.set_render_label(render_label(&render).into());
        state.set_render_progress(if render.total == 0 {
            0.0
        } else {
            render.done as f32 / render.total as f32
        });
    }

    /// `ui.inspect`'s `library.folder_render`.
    pub fn folder_render_report(&self, app: &crate::AppWindow) -> Value {
        let state = app.global::<OfflinePreviewsState>();
        let render = self
            .offline
            .as_ref()
            .and_then(|offline| offline.folder_render());
        json!({
            "visible": state.get_render_visible(),
            "running": state.get_render_running(),
            "label": state.get_render_label().as_str(),
            "progress": state.get_render_progress(),
            "state": render.as_ref().map(|render| render.state.as_str()),
            "folder": render.as_ref().map(|render| render.folder.display().to_string()),
            "photos": render.as_ref().map(|render| render.photos),
            "total": render.as_ref().map(|render| render.total),
            "done": render.as_ref().map(|render| render.done),
            "made": render.as_ref().map(|render| render.made),
            "failed": render.as_ref().map(|render| render.failed),
            "develop_waits": render.as_ref().map(|render| render.develop_waits),
            "develop_waits_given_up": render.as_ref().map(|render| render.develop_waits_given_up),
        })
    }
}

fn count(value: u64) -> String {
    group_digits(usize::try_from(value).unwrap_or(usize::MAX))
}

/// What the bar says: "Rendering previews for 2024: 12 of 80", and once
/// it ends, what it did.
fn render_label(render: &FolderRender) -> String {
    let name = folder_name(&render.folder);
    let previews = |count: u64| if count == 1 { "preview" } else { "previews" };
    match render.state {
        FolderRenderState::Running if render.photos == 0 => {
            format!("Rendering previews for {name}…")
        }
        FolderRenderState::Running => format!(
            "Rendering previews for {name}: {} of {}",
            count(render.done),
            count(render.total)
        ),
        FolderRenderState::Finished if render.total == 0 => {
            format!("The previews for {name} are up to date")
        }
        FolderRenderState::Finished => {
            let mut label = format!(
                "Rendered {} {} for {name}",
                count(render.made),
                previews(render.made)
            );
            if render.failed > 0 {
                label.push_str(&format!(", {} could not be made", count(render.failed)));
            }
            label
        }
        FolderRenderState::Stopped => format!(
            "Stopped rendering previews for {name} after {} of {}",
            count(render.done),
            count(render.total)
        ),
        FolderRenderState::Ended => format!(
            "Previews for {name}: {}",
            render.message.as_deref().unwrap_or("stopped")
        ),
    }
}
