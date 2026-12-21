//! The Library header's messages (#411): problems that stay until they are
//! dismissed or fixed, behind a button with a count, instead of raw error
//! text in the header's status line. A folder a scan could not read is
//! one message; scanning it again replaces it, or drops it once it reads.
//! A dismissed message does not come back this session.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use library_index::{ACCESS_HINT, FolderProblem};
use serde_json::{Value, json};
use slint::{Model, VecModel};

use super::LibraryController;
use crate::{LibraryMessage, LibraryState};

/// The most messages kept; the oldest go first.
const LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq)]
struct Message {
    title: String,
    detail: String,
    hint: String,
    /// The folder a scan could not read.
    folder: Option<PathBuf>,
}

/// `folder` from the scanned folder's name on (`Trip/Locked`), so the
/// part that names it isn't elided away.
fn shown(folder: &Path, root: &Path) -> String {
    let from = root.parent().unwrap_or(root);
    folder
        .strip_prefix(from)
        .unwrap_or(folder)
        .display()
        .to_string()
}

impl Message {
    /// A folder's message is keyed by its full path, as its detail is
    /// shortened.
    fn key(&self) -> (String, String) {
        let detail = self.folder.as_ref().map_or_else(
            || self.detail.clone(),
            |folder| folder.display().to_string(),
        );
        (self.title.clone(), detail)
    }
}

#[derive(Default)]
pub(super) struct Messages {
    /// Newest first.
    list: Vec<Message>,
    dismissed: HashSet<(String, String)>,
}

impl Messages {
    fn add(&mut self, message: Message) {
        if self.dismissed.contains(&message.key()) {
            return;
        }
        self.list.retain(|known| known.key() != message.key());
        self.list.insert(0, message);
        self.list.truncate(LIMIT);
    }

    /// A scan of `root` finished: its folders' messages are replaced by
    /// the folders it could not read.
    fn folder_problems(&mut self, root: &Path, problems: &[FolderProblem]) {
        self.list.retain(|message| {
            !message
                .folder
                .as_ref()
                .is_some_and(|folder| folder.starts_with(root))
        });
        for problem in problems.iter().rev() {
            let (title, hint) = if problem.no_access {
                (
                    "Photo Workflow Lab isn't allowed to read this folder".to_owned(),
                    format!("Give it access in {ACCESS_HINT}."),
                )
            } else {
                (
                    format!("This folder couldn't be read: {}", plain(&problem.reason)),
                    "Check that you can open it in Finder, then open the folder again.".to_owned(),
                )
            };
            self.add(Message {
                title,
                detail: shown(&problem.folder, root),
                hint,
                folder: Some(problem.folder.clone()),
            });
        }
    }

    /// A scan of `root` finished as `outcome`: its unreadable folders
    /// become messages, and a folder refused before the walk is one too,
    /// as is a scan that failed outside the walk, with its `message`.
    fn scan(
        &mut self,
        root: &Path,
        outcome: catalog_sqlite::ScanOutcome,
        message: Option<&str>,
        mut problems: Vec<FolderProblem>,
    ) {
        if problems.is_empty() && outcome == catalog_sqlite::ScanOutcome::NoAccess {
            problems.push(FolderProblem {
                folder: root.to_path_buf(),
                reason: String::new(),
                no_access: true,
            });
        }
        let failed = problems.is_empty() && outcome == catalog_sqlite::ScanOutcome::Failed;
        self.folder_problems(root, &problems);
        if let Some(reason) = message.filter(|_| failed) {
            self.add(Message {
                title: format!("This folder couldn't be indexed: {}", plain(reason)),
                detail: shown(root, root),
                hint: "Open the folder again to try once more. If it keeps failing, quit and reopen Photo Workflow Lab.".to_owned(),
                folder: Some(root.to_path_buf()),
            });
        }
    }
}

/// "Operation not permitted (os error 1)" → "Operation not permitted".
fn plain(reason: &str) -> &str {
    reason
        .rsplit_once(" (os error ")
        .map_or(reason, |(plain, _)| plain)
}

impl LibraryController {
    /// Adds a problem to the messages: `title` says what happened, `detail`
    /// what it is about (a folder or photo, or ""), and `hint` what to do.
    pub(super) fn add_problem(
        &mut self,
        title: impl Into<String>,
        detail: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.messages.add(Message {
            title: title.into(),
            detail: detail.into(),
            hint: hint.into(),
            folder: None,
        });
    }

    /// A scan of `root` finished as `outcome`; see [`Messages::scan`].
    pub(super) fn scan_problems(
        &mut self,
        root: &Path,
        outcome: catalog_sqlite::ScanOutcome,
        message: Option<&str>,
        problems: Vec<FolderProblem>,
    ) {
        self.messages.scan(root, outcome, message, problems);
    }

    /// `library.message.dismiss`: drops the message at `index`, newest
    /// first.
    pub fn dismiss_message(&mut self, index: usize) -> Result<String, String> {
        if index >= self.messages.list.len() {
            return Err(format!("no message {index}"));
        }
        let message = self.messages.list.remove(index);
        self.messages.dismissed.insert(message.key());
        self.update_ui();
        Ok(String::new())
    }

    pub(super) fn publish_messages(&self, state: &LibraryState<'_>) {
        let shown: Vec<LibraryMessage> = self
            .messages
            .list
            .iter()
            .map(|message| LibraryMessage {
                title: message.title.as_str().into(),
                detail: message.detail.as_str().into(),
                hint: message.hint.as_str().into(),
            })
            .collect();
        let current = state.get_messages();
        if current.iter().ne(shown.iter().cloned()) {
            state.set_messages(Rc::new(VecModel::from(shown)).into());
        }
    }

    /// `ui.inspect`'s `messages`.
    pub fn inspect_messages(&self) -> Value {
        json!(
            self.messages
                .list
                .iter()
                .map(|message| json!({
                    "title": message.title,
                    "detail": message.detail,
                    "hint": message.hint,
                }))
                .collect::<Vec<_>>()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_drops_the_os_error_number() {
        assert_eq!(
            plain("Operation not permitted (os error 1)"),
            "Operation not permitted"
        );
        assert_eq!(plain("gone"), "gone");
    }

    #[test]
    fn a_dismissed_message_stays_away_and_repeats_are_one() {
        let mut messages = Messages::default();
        let message = |title: &str| Message {
            title: title.to_owned(),
            detail: "/a".to_owned(),
            hint: String::new(),
            folder: None,
        };
        messages.add(message("one"));
        messages.add(message("two"));
        messages.add(message("one"));
        let titles: Vec<&str> = messages.list.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, ["one", "two"]);
        let first = messages.list.remove(0);
        messages.dismissed.insert(first.key());
        messages.add(message("one"));
        assert_eq!(messages.list.len(), 1);
    }

    #[test]
    fn a_scan_names_its_folders_shortly_and_a_failure_outside_the_walk() {
        use catalog_sqlite::ScanOutcome;
        let root = Path::new("/photos/Trip");
        let mut messages = Messages::default();
        messages.scan(
            root,
            ScanOutcome::Failed,
            Some("the catalog is busy"),
            Vec::new(),
        );
        assert_eq!(messages.list.len(), 1);
        assert_eq!(
            messages.list[0].title,
            "This folder couldn't be indexed: the catalog is busy"
        );
        assert_eq!(messages.list[0].detail, "Trip");
        assert!(messages.list[0].hint.contains("Open the folder again"));

        // Read again, the failure goes and a locked subfolder is named
        // from the folder's name on.
        let locked = FolderProblem {
            folder: root.join("Locked"),
            reason: "Permission denied (os error 13)".to_owned(),
            no_access: false,
        };
        messages.scan(root, ScanOutcome::Partial, None, vec![locked]);
        assert_eq!(messages.list.len(), 1);
        assert_eq!(
            messages.list[0].title,
            "This folder couldn't be read: Permission denied"
        );
        assert_eq!(messages.list[0].detail, "Trip/Locked");
        assert!(messages.list[0].hint.contains("Finder"));

        // A folder the app may not read points to Privacy & Security.
        messages.scan(root, ScanOutcome::NoAccess, None, Vec::new());
        assert!(messages.list[0].hint.contains(ACCESS_HINT));

        messages.scan(root, ScanOutcome::Completed, None, Vec::new());
        assert!(messages.list.is_empty());
    }
}
