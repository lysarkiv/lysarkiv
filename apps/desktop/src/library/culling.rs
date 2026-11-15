//! Culling commands (#53): flags, star ratings and colour labels, decoded
//! from keys, applied to a batch of photos, and undone as one step.
//!
//! Keys (no modifiers, in the grid and in Develop): **P** pick, **X**
//! reject, **U** unflag, **0**–**5** stars, **6**–**9** red, yellow, green
//! and blue labels (pressing a photo's own label again clears it).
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
    Flag(Flag),
    /// 0 (clear) to 5 stars.
    Rating(u8),
    /// Sets a label, or clears it when every target already has it.
    Label(ColorLabel),
}

impl CullCommand {
    /// Decodes Slint key text. Letters match either case, so Caps Lock and
    /// Shift do not change their meaning.
    pub fn from_key_text(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let key = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(match key.to_ascii_lowercase() {
            'p' => Self::Flag(Flag::Picked),
            'x' => Self::Flag(Flag::Rejected),
            'u' => Self::Flag(Flag::Unflagged),
            digit @ '0'..='5' => Self::Rating(digit as u8 - b'0'),
            '6' => Self::Label(ColorLabel::Red),
            '7' => Self::Label(ColorLabel::Yellow),
            '8' => Self::Label(ColorLabel::Green),
            '9' => Self::Label(ColorLabel::Blue),
            _ => return None,
        })
    }

    /// The new state of a photo, given whether the whole batch already has
    /// this command's label (labels toggle).
    pub fn apply(self, culling: Culling, batch_has_label: bool) -> Culling {
        let mut next = culling;
        match self {
            Self::Flag(flag) => next.flag = flag,
            Self::Rating(rating) => next.rating = rating.min(5),
            Self::Label(_) if batch_has_label => next.color_label = ColorLabel::None,
            Self::Label(label) => next.color_label = label,
        }
        next.reviewed = true;
        next
    }

    /// The new states for a batch: labels clear only when every photo in
    /// the batch already carries the label.
    pub fn apply_to_batch(self, batch: &[(PhotoId, Culling)]) -> Vec<(PhotoId, Culling)> {
        let has_label = match self {
            Self::Label(label) => {
                !batch.is_empty()
                    && batch
                        .iter()
                        .all(|(_, culling)| culling.color_label == label)
            }
            _ => false,
        };
        batch
            .iter()
            .map(|(id, culling)| (id.clone(), self.apply(*culling, has_label)))
            .collect()
    }

    /// A short label for menus and the status line, e.g. "Pick",
    /// "3 Stars" or "Red Label".
    pub fn label(self, cleared: bool) -> String {
        match self {
            Self::Flag(Flag::Picked) => "Pick".to_owned(),
            Self::Flag(Flag::Rejected) => "Reject".to_owned(),
            Self::Flag(Flag::Unflagged) => "Unflag".to_owned(),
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

/// A bounded session undo/redo stack of Library steps: culling, and
/// multi-photo settings changes (paste and sync, #58).
#[derive(Debug)]
pub struct LibraryHistory<T> {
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
    let cleared = matches!(command, CullCommand::Label(_))
        && after
            .first()
            .is_some_and(|(_, culling)| culling.color_label == ColorLabel::None);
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
    fn keys_decode_to_lightroom_like_commands() {
        use CullCommand::*;
        assert_eq!(
            CullCommand::from_key_text("p"),
            Some(Flag(catalog_sqlite::Flag::Picked))
        );
        assert_eq!(
            CullCommand::from_key_text("P"),
            Some(Flag(catalog_sqlite::Flag::Picked)),
            "Caps Lock or Shift"
        );
        assert_eq!(
            CullCommand::from_key_text("x"),
            Some(Flag(catalog_sqlite::Flag::Rejected))
        );
        assert_eq!(
            CullCommand::from_key_text("u"),
            Some(Flag(catalog_sqlite::Flag::Unflagged))
        );
        for stars in 0..=5u8 {
            assert_eq!(
                CullCommand::from_key_text(&stars.to_string()),
                Some(Rating(stars))
            );
        }
        assert_eq!(
            CullCommand::from_key_text("6"),
            Some(Label(ColorLabel::Red))
        );
        assert_eq!(
            CullCommand::from_key_text("7"),
            Some(Label(ColorLabel::Yellow))
        );
        assert_eq!(
            CullCommand::from_key_text("8"),
            Some(Label(ColorLabel::Green))
        );
        assert_eq!(
            CullCommand::from_key_text("9"),
            Some(Label(ColorLabel::Blue))
        );
        for other in ["", "g", "z", "f", "pp", "!", "\u{1b}"] {
            assert_eq!(CullCommand::from_key_text(other), None, "{other:?}");
        }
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
