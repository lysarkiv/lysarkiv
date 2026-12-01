//! The colour theme (#94): Graphite, the default, or Warm, chosen in
//! Settings ▸ Appearance and applied live; and Larger Text (#264), which
//! sets `ui/theme.slint`'s type scale one step up. `ui/theme.slint` holds both
//! palettes; this sets the `Appearance` global that picks between them and
//! the menu items' check marks. The choice is kept with the panel layout
//! next to the catalog ([`crate::layout`]); the Develop renderer's surround
//! follows `Palette.surround`.

use slint::ComponentHandle;

use crate::{AppWindow, Appearance};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Graphite,
    Warm,
}

impl Theme {
    pub const ALL: [Self; 2] = [Self::Graphite, Self::Warm];

    pub fn name(self) -> &'static str {
        match self {
            Self::Graphite => "graphite",
            Self::Warm => "warm",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.name() == name)
    }

    fn to_slint(self) -> crate::Theme {
        match self {
            Self::Graphite => crate::Theme::Graphite,
            Self::Warm => crate::Theme::Warm,
        }
    }

    /// The theme the window shows.
    pub fn of(app: &AppWindow) -> Self {
        match app.global::<Appearance>().get_theme() {
            crate::Theme::Graphite => Self::Graphite,
            crate::Theme::Warm => Self::Warm,
        }
    }
}

/// Shows `theme` and checks its Settings ▸ Appearance item.
pub fn apply(app: &AppWindow, theme: Theme) {
    let appearance = app.global::<Appearance>();
    appearance.set_theme(theme.to_slint());
    appearance.set_graphite_checked(theme == Theme::Graphite);
    appearance.set_warm_checked(theme == Theme::Warm);
}

/// Shows the larger type scale, or the default, and checks Settings ▸
/// Appearance ▸ Larger Text to match.
pub fn apply_text_size(app: &AppWindow, larger: bool) {
    let appearance = app.global::<Appearance>();
    appearance.set_larger_text(larger);
    appearance.set_larger_text_checked(larger);
}

/// The renderer's surround for the window's theme, `Palette.surround`.
pub fn surround(app: &AppWindow) -> [u8; 3] {
    let colour = app.global::<crate::Palette>().get_surround();
    [colour.red(), colour.green(), colour.blue()]
}

/// `#rrggbb`.
pub fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_round_trip_by_name() {
        for theme in Theme::ALL {
            assert_eq!(Theme::from_name(theme.name()), Some(theme));
        }
        assert_eq!(Theme::from_name("Warm"), None);
        assert_eq!(Theme::default(), Theme::Graphite);
        assert_eq!(hex([28, 28, 28]), "#1c1c1c");
    }
}
