//! Lightroom colour label names → this app's colour labels.
//!
//! Lightroom stores a label by its *name* in the label set active when it
//! was applied, so the same colour can arrive under several names. The
//! mapping covers Lightroom's default set (Red, Yellow, Green, Blue,
//! Purple), its "Review Status" set, the Bridge default set, and Danish
//! colour names. Anything else is reported and imported as no label.

use catalog_sqlite::ColorLabel;

/// `(Lightroom name, colour)`, compared case-insensitively.
pub const LABEL_NAMES: [(&str, ColorLabel); 20] = [
    ("Red", ColorLabel::Red),
    ("Yellow", ColorLabel::Yellow),
    ("Green", ColorLabel::Green),
    ("Blue", ColorLabel::Blue),
    ("Purple", ColorLabel::Purple),
    // Lightroom's "Review Status" label set.
    ("To Delete", ColorLabel::Red),
    ("Color Correction Needed", ColorLabel::Yellow),
    ("Good to Use", ColorLabel::Green),
    ("Retouching Needed", ColorLabel::Blue),
    ("To Print", ColorLabel::Purple),
    // Bridge's default label names.
    ("Select", ColorLabel::Red),
    ("Second", ColorLabel::Yellow),
    ("Approved", ColorLabel::Green),
    ("Review", ColorLabel::Blue),
    ("To Do", ColorLabel::Purple),
    // Danish.
    ("Rød", ColorLabel::Red),
    ("Gul", ColorLabel::Yellow),
    ("Grøn", ColorLabel::Green),
    ("Blå", ColorLabel::Blue),
    ("Lilla", ColorLabel::Purple),
];

/// The colour for a Lightroom label name: `Some(None)` for no label,
/// `None` for a name the mapping does not know.
pub fn color_label(name: &str) -> Option<ColorLabel> {
    let name = name.trim();
    if name.is_empty() {
        return Some(ColorLabel::None);
    }
    let lower = name.to_lowercase();
    LABEL_NAMES
        .iter()
        .find(|(known, _)| known.to_lowercase() == lower)
        .map(|(_, color)| *color)
}

/// The colour's English name.
pub const fn color_name(color: ColorLabel) -> &'static str {
    match color {
        ColorLabel::None => "None",
        ColorLabel::Red => "Red",
        ColorLabel::Yellow => "Yellow",
        ColorLabel::Green => "Green",
        ColorLabel::Blue => "Blue",
        ColorLabel::Purple => "Purple",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_case_insensitively_and_unknown_names_are_none() {
        assert_eq!(color_label("red"), Some(ColorLabel::Red));
        assert_eq!(color_label(" Good to use "), Some(ColorLabel::Green));
        assert_eq!(color_label("GRØN"), Some(ColorLabel::Green));
        assert_eq!(color_label(""), Some(ColorLabel::None));
        assert_eq!(color_label("Client A"), None);
    }
}
