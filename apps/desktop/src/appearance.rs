//! The colour theme (#94): Graphite, the default, or Warm, chosen in
//! the app Settings window and applied live; and Larger Text (#264), which
//! sets `ui/theme.slint`'s type scale one step up. `ui/theme.slint` holds both
//! palettes; this sets the `Appearance` global that picks between them and
//! the Settings window. The choice is kept app-wide
//! ([`crate::preferences`]); the Develop renderer's surround
//! follows `Palette.surround`. The accent colour (#94) is chosen apart
//! from the theme ([`Accent`]) and never changes the surround.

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

    pub(crate) fn to_slint(self) -> crate::Theme {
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

/// The accent colour (#94): the theme's own, a swatch from `ui/theme.slint`
/// (`Palette.accent-*`), or a custom `#rrggbb`. Kept app-wide as
/// `appearance.accent` ([`crate::preferences`]); it never reaches the
/// surround, the culling and label colours or the photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Theme,
    Blue,
    Amber,
    Lime,
    Aqua,
    Lavender,
    Pink,
    Custom([u8; 3]),
}

/// The least relative luminance a custom accent may have: light enough
/// that, as text or a 2 px border, it reads at 4.5:1 on the lightest
/// surface of either theme (`Palette.hover`), and that
/// `Palette.on-accent-custom` reads on it. The ui_check
/// `custom_accent_floor_reads_on_both_themes` holds this to the palette.
pub const MIN_CUSTOM_LUMINANCE: f64 = 0.31;

impl Accent {
    /// The theme's own and the swatches, as Settings shows them.
    pub const SWATCHES: [Self; 7] = [
        Self::Theme,
        Self::Blue,
        Self::Amber,
        Self::Lime,
        Self::Aqua,
        Self::Lavender,
        Self::Pink,
    ];

    /// The name the preferences file and `appearance.accent` use: a
    /// swatch's, or a custom colour's `#rrggbb`.
    pub fn name(self) -> String {
        match self {
            Self::Theme => "theme".into(),
            Self::Blue => "blue".into(),
            Self::Amber => "amber".into(),
            Self::Lime => "lime".into(),
            Self::Aqua => "aqua".into(),
            Self::Lavender => "lavender".into(),
            Self::Pink => "pink".into(),
            Self::Custom(rgb) => hex(rgb),
        }
    }

    /// A swatch by name, or a custom `#rrggbb` light enough to read.
    pub fn parse(name: &str) -> Result<Self, String> {
        let name = name.trim();
        if let Some(swatch) = Self::SWATCHES
            .into_iter()
            .find(|swatch| swatch.name() == name)
        {
            return Ok(swatch);
        }
        let rgb = parse_hex(name).ok_or_else(|| {
            format!(
                "`{name}` is not an accent: use theme, blue, amber, lime, aqua, lavender, pink \
                 or a colour as #rrggbb"
            )
        })?;
        if luminance(rgb) < MIN_CUSTOM_LUMINANCE {
            return Err(format!(
                "{} is too dark for an accent: it would not read on the dark panels; \
                 choose a lighter colour",
                hex(rgb)
            ));
        }
        Ok(Self::Custom(rgb))
    }

    fn to_slint(self) -> crate::Accent {
        match self {
            Self::Theme => crate::Accent::Theme,
            Self::Blue => crate::Accent::Blue,
            Self::Amber => crate::Accent::Amber,
            Self::Lime => crate::Accent::Lime,
            Self::Aqua => crate::Accent::Aqua,
            Self::Lavender => crate::Accent::Lavender,
            Self::Pink => crate::Accent::Pink,
            Self::Custom(_) => crate::Accent::Custom,
        }
    }

    /// The accent `appearance` shows.
    pub fn of(appearance: &Appearance<'_>) -> Self {
        match appearance.get_accent() {
            crate::Accent::Theme => Self::Theme,
            crate::Accent::Blue => Self::Blue,
            crate::Accent::Amber => Self::Amber,
            crate::Accent::Lime => Self::Lime,
            crate::Accent::Aqua => Self::Aqua,
            crate::Accent::Lavender => Self::Lavender,
            crate::Accent::Pink => Self::Pink,
            crate::Accent::Custom => {
                let colour = appearance.get_custom_accent();
                Self::Custom([colour.red(), colour.green(), colour.blue()])
            }
        }
    }

    /// Shows the accent through `appearance` (the main window's or
    /// Settings'), live.
    pub fn show(self, appearance: &Appearance<'_>) {
        if let Self::Custom([r, g, b]) = self {
            appearance.set_custom_accent(slint::Color::from_rgb_u8(r, g, b));
        }
        appearance.set_accent(self.to_slint());
    }
}

/// Shows `theme` in the main window.
pub fn apply(app: &AppWindow, theme: Theme) {
    let appearance = app.global::<Appearance>();
    appearance.set_theme(theme.to_slint());
}

/// Shows the larger type scale, or the default.
pub fn apply_text_size(app: &AppWindow, larger: bool) {
    let appearance = app.global::<Appearance>();
    appearance.set_larger_text(larger);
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

/// The control channel's `ui.theme {name?, accent?}`: both are checked
/// before either runs, so a bad accent leaves the theme as it was.
pub fn set(
    commands: &crate::commands::Registry,
    name: Option<&str>,
    accent: Option<&str>,
) -> Result<(), String> {
    if let Some(name) = name
        && Theme::from_name(name).is_none()
    {
        return Err(format!("`{name}` is not a theme: use graphite or warm"));
    }
    if let Some(accent) = accent {
        Accent::parse(accent)?;
    }
    if let Some(name) = name {
        commands
            .execute("appearance.theme", &serde_json::json!({ "name": name }))
            .map_err(|error| error.to_string())?;
    }
    if let Some(accent) = accent {
        commands
            .execute("appearance.accent", &serde_json::json!({ "name": accent }))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// `#rrggbb` (either case), surrounding spaces allowed.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// WCAG 2's relative luminance of an sRGB colour, 0 (black) to 1 (white).
pub fn luminance(rgb: [u8; 3]) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

/// WCAG 2's contrast ratio between two colours, 1 to 21.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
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

    #[test]
    fn accents_round_trip_by_name_and_dark_custom_colours_are_refused() {
        for accent in Accent::SWATCHES {
            assert_eq!(Accent::parse(&accent.name()), Ok(accent));
        }
        assert_eq!(Accent::default(), Accent::Theme);
        let custom = Accent::parse(" #D5FF58 ").unwrap();
        assert_eq!(custom, Accent::Custom([0xd5, 0xff, 0x58]));
        assert_eq!(custom.name(), "#d5ff58");
        assert_eq!(Accent::parse(&custom.name()), Ok(custom));
        for bad in ["Lime", "red", "#fff", "#12345g", "d5ff58", ""] {
            assert!(Accent::parse(bad).is_err(), "{bad}");
        }
        let dark = Accent::parse("#333333").unwrap_err();
        assert!(dark.contains("too dark"), "{dark}");
        assert!(Accent::parse("#ffffff").is_ok());
        assert!((contrast([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 1e-9);
        assert!((luminance([255, 255, 255]) - 1.0).abs() < 1e-9);
    }
}
