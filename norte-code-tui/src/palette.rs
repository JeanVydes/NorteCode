//! The color palette: the twelve roles the interface paints with.
//!
//! `PaletteConfig` is the partial form in `cli.json`; every missing or
//! invalid color falls back to the base palette. `Palette` is the complete,
//! validated form that becomes the library's render theme.

use ratatui::style::Color;
use serde::Deserialize;
use terminalui::Theme;

/// Color overrides as they appear in the UI config.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub(crate) struct PaletteConfig {
    /// Backdrop of every view.
    #[serde(default)]
    pub(crate) background: Option<String>,
    /// Normal text.
    #[serde(default)]
    pub(crate) foreground: Option<String>,
    /// Primary color.
    #[serde(default)]
    pub(crate) primary: Option<String>,
    /// Raised surfaces.
    #[serde(default)]
    pub(crate) secondary: Option<String>,
    /// De-emphasized text.
    #[serde(default)]
    pub(crate) muted: Option<String>,
    /// Highlights and carets.
    #[serde(default)]
    pub(crate) accent: Option<String>,
    /// Destructive actions and errors.
    #[serde(default)]
    pub(crate) destructive: Option<String>,
    /// Success and confirmation.
    #[serde(default)]
    pub(crate) success: Option<String>,
    /// Warnings.
    #[serde(default)]
    pub(crate) warning: Option<String>,
    /// Panel borders.
    #[serde(default)]
    pub(crate) border: Option<String>,
    /// Focused borders.
    #[serde(default)]
    pub(crate) ring: Option<String>,
    /// Chrome border accents.
    #[serde(default)]
    pub(crate) border_set: Option<String>,
}

/// The twelve colors the interface paints with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Palette {
    /// Backdrop of every view.
    pub(crate) background: Color,
    /// Normal text.
    pub(crate) foreground: Color,
    /// Primary color.
    pub(crate) primary: Color,
    /// Raised surfaces.
    pub(crate) secondary: Color,
    /// De-emphasized text.
    pub(crate) muted: Color,
    /// Highlights and carets.
    pub(crate) accent: Color,
    /// Destructive actions and errors.
    pub(crate) destructive: Color,
    /// Success and confirmation.
    pub(crate) success: Color,
    /// Warnings.
    pub(crate) warning: Color,
    /// Panel borders.
    pub(crate) border: Color,
    /// Focused borders.
    pub(crate) ring: Color,
    /// Chrome border accents.
    pub(crate) border_set: Color,
}

impl Palette {
    /// Built-in graphite, with a soft pearl accent.
    pub(crate) fn dark() -> Self {
        Self {
            background: Color::Rgb(26, 25, 24),
            foreground: Color::Rgb(229, 225, 219),
            primary: Color::Rgb(199, 194, 185),
            secondary: Color::Rgb(36, 35, 33),
            muted: Color::Rgb(163, 157, 148),
            accent: Color::Rgb(211, 204, 192),
            destructive: Color::Rgb(224, 157, 155),
            success: Color::Rgb(156, 188, 158),
            warning: Color::Rgb(208, 173, 147),
            border: Color::Rgb(79, 75, 69),
            ring: Color::Rgb(179, 172, 160),
            border_set: Color::Rgb(79, 75, 69),
        }
    }

    /// Built-in soft white, with a muted plum accent.
    pub(crate) fn bye_retina() -> Self {
        Self {
            background: Color::Rgb(247, 246, 245),
            foreground: Color::Rgb(39, 36, 40),
            primary: Color::Rgb(90, 77, 86),
            secondary: Color::Rgb(237, 234, 233),
            muted: Color::Rgb(101, 95, 100),
            accent: Color::Rgb(81, 65, 78),
            destructive: Color::Rgb(146, 62, 67),
            success: Color::Rgb(56, 100, 72),
            warning: Color::Rgb(121, 80, 57),
            border: Color::Rgb(185, 177, 181),
            ring: Color::Rgb(105, 91, 104),
            border_set: Color::Rgb(185, 177, 181),
        }
    }

    /// Built-in warm paper, with a subdued umber accent.
    pub(crate) fn bone() -> Self {
        Self {
            background: Color::Rgb(241, 235, 226),
            foreground: Color::Rgb(48, 41, 36),
            primary: Color::Rgb(89, 69, 59),
            secondary: Color::Rgb(229, 220, 208),
            muted: Color::Rgb(104, 91, 82),
            accent: Color::Rgb(99, 75, 61),
            destructive: Color::Rgb(136, 63, 65),
            success: Color::Rgb(63, 96, 73),
            warning: Color::Rgb(118, 81, 59),
            border: Color::Rgb(183, 168, 154),
            ring: Color::Rgb(119, 95, 78),
            border_set: Color::Rgb(183, 168, 154),
        }
    }

    /// Built-in OLED black, with a neutral silver accent.
    pub(crate) fn amoled() -> Self {
        Self {
            background: Color::Rgb(0, 0, 0),
            foreground: Color::Rgb(227, 227, 227),
            primary: Color::Rgb(189, 189, 189),
            secondary: Color::Rgb(17, 17, 17),
            muted: Color::Rgb(154, 154, 154),
            accent: Color::Rgb(203, 203, 203),
            destructive: Color::Rgb(215, 142, 145),
            success: Color::Rgb(145, 178, 155),
            warning: Color::Rgb(196, 159, 138),
            border: Color::Rgb(68, 68, 68),
            ring: Color::Rgb(166, 166, 166),
            border_set: Color::Rgb(68, 68, 68),
        }
    }

    /// Overlay the config values onto a base palette.
    pub(crate) fn from_config(config: PaletteConfig, base: &Palette) -> Self {
        let value = |text: Option<String>| text.as_deref().and_then(parse_color);
        Self {
            background: value(config.background).unwrap_or(base.background),
            foreground: value(config.foreground).unwrap_or(base.foreground),
            primary: value(config.primary).unwrap_or(base.primary),
            secondary: value(config.secondary).unwrap_or(base.secondary),
            muted: value(config.muted).unwrap_or(base.muted),
            accent: value(config.accent).unwrap_or(base.accent),
            destructive: value(config.destructive).unwrap_or(base.destructive),
            success: value(config.success).unwrap_or(base.success),
            warning: value(config.warning).unwrap_or(base.warning),
            border: value(config.border).unwrap_or(base.border),
            ring: value(config.ring).unwrap_or(base.ring),
            border_set: value(config.border_set).unwrap_or(base.border_set),
        }
    }
}

impl From<Palette> for Theme {
    fn from(palette: Palette) -> Self {
        Self {
            background: palette.background,
            foreground: palette.foreground,
            primary: palette.primary,
            secondary: palette.secondary,
            muted: palette.muted,
            accent: palette.accent,
            destructive: palette.destructive,
            success: palette.success,
            warning: palette.warning,
            border: palette.border,
            ring: palette.ring,
            border_set: palette.border_set,
        }
    }
}

fn parse_color(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 {
        return None;
    }
    let red = u8::from_str_radix(digits.get(0..2)?, 16).ok()?;
    let green = u8::from_str_radix(digits.get(2..4)?, 16).ok()?;
    let blue = u8::from_str_radix(digits.get(4..6)?, 16).ok()?;
    Some(Color::Rgb(red, green, blue))
}

#[cfg(test)]
#[path = "../tests/unit/palette.rs"]
mod tests;
