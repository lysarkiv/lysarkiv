//! Culling commands (#53): flags, star ratings and colour labels, applied
//! to a batch of photos and undone as one step. They run as the `cull.*`
//! commands ([`crate::commands::library`]).
//!
//! Keys (no modifiers, in the grid and in Develop): **P** pick, **X**
//! reject, **U** unflag, **0**–**5** stars, **6**–**9** red, yellow, green
//! and blue labels. Flags and labels toggle: pressing a photo's own flag or
//! label again clears it (#314).
//!
//! The history is separate from each photo's develop history: one session
//! stack of culling steps, each holding the complete before and after
//! state of every photo it changed, so a multi-selection apply is one step.
//! It is not persisted; the culling values themselves are.

use catalog_sqlite::{ColorLabel, Culling, Flag, PhotoId};

/// Steps kept for undo.
pub const HISTORY_LIMIT: usize = 100;

/// One culling decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CullCommand {
    /// Sets a flag, or unflags when every target already has it (#314).
    Flag(Flag),
    /// Sets a flag whatever the targets have: Compare's Pick Active Side.
    SetFlag(Flag),
    /// 0 (clear) to 5 stars.
    Rating(u8),
    /// Sets a label, or clears it when every target already has it.
    Label(ColorLabel),
}

impl CullCommand {
    /// The new state of a photo, given whether the whole batch already has
    /// this command's flag or label (they toggle).
    pub fn apply(self, culling: Culling, batch_has_it: bool) -> Culling {
        let mut next = culling;
        match self {
            Self::Flag(_) if batch_has_it => next.flag = Flag::Unflagged,
            Self::Flag(flag) | Self::SetFlag(flag) => next.flag = flag,
            Self::Rating(rating) => next.rating = rating.min(5),
            Self::Label(_) if batch_has_it => next.color_label = ColorLabel::None,
            Self::Label(label) => next.color_label = label,
        }
        next.reviewed = true;
        next
    }

    /// The new states for a batch: a flag or label clears only when every
    /// photo in the batch already carries it, so the batch ends up alike.
    pub fn apply_to_batch(self, batch: &[(PhotoId, Culling)]) -> Vec<(PhotoId, Culling)> {
        let has_it = !batch.is_empty()
            && batch.iter().all(|(_, culling)| match self {
                Self::Flag(flag) => culling.flag == flag,
                Self::Label(label) => culling.color_label == label,
                Self::SetFlag(_) | Self::Rating(_) => false,
            });
        batch
            .iter()
            .map(|(id, culling)| (id.clone(), self.apply(*culling, has_it)))
            .collect()
    }

    /// A short label for menus and the status line, e.g. "Pick",
    /// "3 Stars" or "Red Label"; `cleared` when a flag or label toggled
    /// off ("Unflag", "Clear Label").
    pub fn label(self, cleared: bool) -> String {
        match self {
            Self::Flag(_) if cleared => "Unflag".to_owned(),
            Self::Flag(Flag::Picked) | Self::SetFlag(Flag::Picked) => "Pick".to_owned(),
            Self::Flag(Flag::Rejected) | Self::SetFlag(Flag::Rejected) => "Reject".to_owned(),
            Self::Flag(Flag::Unflagged) | Self::SetFlag(Flag::Unflagged) => "Unflag".to_owned(),
            Self::Rating(0) => "Clear Rating".to_owned(),
            Self::Rating(1) => "1 Star".to_owned(),
            Self::Rating(stars) => format!("{stars} Stars"),
            Self::Label(_) if cleared => "Clear Label".to_owned(),
            Self::Label(label) => format!("{} Label", label_name(label)),
        }
    }
}

pub fn label_name(label: ColorLabel) -> &'static str {
    match label {
        ColorLabel::None => "No",
        ColorLabel::Red => "Red",
        ColorLabel::Yellow => "Yellow",
        ColorLabel::Green => "Green",
        ColorLabel::Blue => "Blue",
        ColorLabel::Purple => "Purple",
    }
}

/// The Slint representation of a flag: -1 reject, 0 none, 1 pick.
pub fn flag_value(flag: Flag) -> i32 {
    match flag {
        Flag::Rejected => -1,
        Flag::Unflagged => 0,
        Flag::Picked => 1,
    }
}

/// The Slint representation of a label: its index in [`ColorLabel::ALL`].
pub fn label_value(label: ColorLabel) -> i32 {
    ColorLabel::ALL
        .iter()
        .position(|candidate| *candidate == label)
        .unwrap_or(0) as i32
}

/// One undoable culling step: every photo's complete state before and after.
#[derive(Clone, Debug, PartialEq)]
pub struct CullStep {
    pub label: String,
    pub before: Vec<(PhotoId, Culling)>,
    pub after: Vec<(PhotoId, Culling)>,
}

/// A bounded session undo/redo stack of archive steps: culling, and
/// multi-photo settings changes (paste and sync, #58).
#[derive(Debug)]
pub(crate) struct LibraryHistory<T> {
    steps: Vec<T>,
    /// Steps before the cursor are done; after it, undone (redoable).
    cursor: usize,
}

impl<T> Default for LibraryHistory<T> {
    fn default() -> Self {
        Self {
            steps: Vec::new(),
            cursor: 0,
        }
    }
}

impl<T> LibraryHistory<T> {
    /// Records a new step, dropping any redo branch and the oldest step
    /// past [`HISTORY_LIMIT`].
    pub fn record(&mut self, step: T) {
        self.steps.truncate(self.cursor);
        self.steps.push(step);
        let excess = self.steps.len().saturating_sub(HISTORY_LIMIT);
        self.steps.drain(..excess);
        self.cursor = self.steps.len();
    }

    pub fn undo_step(&self) -> Option<&T> {
        self.cursor.checked_sub(1).map(|index| &self.steps[index])
    }

    pub fn redo_step(&self) -> Option<&T> {
        self.steps.get(self.cursor)
    }

    pub fn replace_step(&mut self, redo: bool, step: T) {
        let index = if redo { self.cursor } else { self.cursor - 1 };
        self.steps[index] = step;
    }

    /// Moves the cursor back after the undo step was written.
    pub fn undone(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// Moves the cursor forward after the redo step was written.
    pub fn redone(&mut self) {
        self.cursor = (self.cursor + 1).min(self.steps.len());
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.steps.len()
    }
}

/// The step's label with the batch size when it is more than one photo.
pub fn step_label(command: CullCommand, after: &[(PhotoId, Culling)]) -> String {
    let cleared = after.first().is_some_and(|(_, culling)| match command {
        CullCommand::Flag(_) => culling.flag == Flag::Unflagged,
        CullCommand::Label(_) => culling.color_label == ColorLabel::None,
        CullCommand::SetFlag(_) | CullCommand::Rating(_) => false,
    });
    let label = command.label(cleared);
    if after.len() > 1 {
        format!("{label} ({} Photos)", after.len())
    } else {
        label
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> PhotoId {
        PhotoId::from_catalog(text)
    }

    #[test]
    fn labels_toggle_only_when_the_whole_batch_has_them() {
        let red = Culling {
            color_label: ColorLabel::Red,
            reviewed: true,
            ..Culling::default()
        };
        let none = Culling::default();
        let command = CullCommand::Label(ColorLabel::Red);
        let mixed = command.apply_to_batch(&[(id("a"), red), (id("b"), none)]);
        assert!(
            mixed
                .iter()
                .all(|(_, culling)| culling.color_label == ColorLabel::Red && culling.reviewed)
        );
        let cleared = command.apply_to_batch(&mixed);
        assert!(
            cleared
                .iter()
                .all(|(_, culling)| culling.color_label == ColorLabel::None && culling.reviewed)
        );
        assert_eq!(step_label(command, &cleared), "Clear Label (2 Photos)");
        assert_eq!(step_label(command, &mixed[..1]), "Red Label");
    }

    #[test]
    fn flags_toggle_only_when_the_whole_batch_has_them() {
        let picked = Culling {
            flag: Flag::Picked,
            rating: 3,
            reviewed: true,
            ..Culling::default()
        };
        let rejected = Culling {
            flag: Flag::Rejected,
            ..picked
        };
        let pick = CullCommand::Flag(Flag::Picked);
        // One photo already picked: P unflags it, keeping its stars.
        let single = pick.apply_to_batch(&[(id("a"), picked)]);
        assert_eq!(
            single[0].1,
            Culling {
                flag: Flag::Unflagged,
                ..picked
            }
        );
        assert_eq!(step_label(pick, &single), "Unflag");
        // A mixed batch is picked; then, all picked, unflagged.
        let mixed = pick.apply_to_batch(&[(id("a"), picked), (id("b"), rejected)]);
        assert!(
            mixed
                .iter()
                .all(|(_, culling)| culling.flag == Flag::Picked)
        );
        assert_eq!(step_label(pick, &mixed), "Pick (2 Photos)");
        let cleared = pick.apply_to_batch(&mixed);
        assert!(
            cleared
                .iter()
                .all(|(_, culling)| culling.flag == Flag::Unflagged && culling.reviewed)
        );
        assert_eq!(step_label(pick, &cleared), "Unflag (2 Photos)");
        // X on a rejected photo unflags; U stays Unflag.
        let reject = CullCommand::Flag(Flag::Rejected);
        let unrejected = reject.apply_to_batch(&[(id("b"), rejected)]);
        assert_eq!(unrejected[0].1.flag, Flag::Unflagged);
        assert_eq!(step_label(reject, &unrejected), "Unflag");
        let unflag = CullCommand::Flag(Flag::Unflagged);
        let still = unflag.apply_to_batch(&unrejected);
        assert_eq!(still[0].1.flag, Flag::Unflagged);
        assert_eq!(step_label(unflag, &still), "Unflag");
        // Compare's winner stays picked.
        let set = CullCommand::SetFlag(Flag::Picked);
        let kept = set.apply_to_batch(&[(id("a"), picked)]);
        assert_eq!(kept[0].1.flag, Flag::Picked);
        assert_eq!(step_label(set, &kept), "Pick");
        // Ratings do not toggle: 3 on a 3-star photo stays 3.
        let rated = CullCommand::Rating(3).apply_to_batch(&[(id("a"), picked)]);
        assert_eq!(rated[0].1.rating, 3);
    }

    #[test]
    fn commands_change_only_their_own_field_and_mark_reviewed() {
        let start = Culling {
            flag: Flag::Picked,
            rating: 2,
            color_label: ColorLabel::Green,
            reviewed: false,
        };
        let rated = CullCommand::Rating(4).apply(start, false);
        assert_eq!(
            rated,
            Culling {
                rating: 4,
                reviewed: true,
                ..start
            }
        );
        let rejected = CullCommand::Flag(Flag::Rejected).apply(rated, false);
        assert_eq!(rejected.flag, Flag::Rejected);
        assert_eq!(rejected.rating, 4);
        assert_eq!(CullCommand::Rating(1).label(false), "1 Star");
        assert_eq!(CullCommand::Rating(0).label(false), "Clear Rating");
        assert_eq!(CullCommand::Flag(Flag::Unflagged).label(false), "Unflag");
    }

    #[test]
    fn history_undoes_redoes_and_drops_the_redo_branch() {
        let step = |label: &str| CullStep {
            label: label.to_owned(),
            before: Vec::new(),
            after: Vec::new(),
        };
        let mut history = LibraryHistory::default();
        assert!(history.undo_step().is_none());
        history.record(step("one"));
        history.record(step("two"));
        assert_eq!(history.undo_step().map(|s| s.label.as_str()), Some("two"));
        history.undone();
        assert_eq!(history.undo_step().map(|s| s.label.as_str()), Some("one"));
        assert_eq!(history.redo_step().map(|s| s.label.as_str()), Some("two"));
        history.record(step("three"));
        assert!(history.redo_step().is_none(), "a new step drops redo");
        assert_eq!(history.len(), 2);
        for index in 0..HISTORY_LIMIT + 10 {
            history.record(step(&index.to_string()));
        }
        assert_eq!(history.len(), HISTORY_LIMIT);
    }

    #[test]
    fn slint_values_match_the_badges() {
        assert_eq!(flag_value(Flag::Rejected), -1);
        assert_eq!(flag_value(Flag::Picked), 1);
        assert_eq!(label_value(ColorLabel::None), 0);
        assert_eq!(label_value(ColorLabel::Blue), 4);
        assert_eq!(label_value(ColorLabel::Purple), 5);
    }
}
