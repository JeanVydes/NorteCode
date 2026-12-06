//! Color overrides: valid hex wins, invalid values fall back.

use super::{Palette, PaletteConfig};
use ratatui::style::Color;
use terminalui::Theme;

#[test]
fn configured_hex_overrides_the_base() {
    let config = PaletteConfig {
        background: Some("#0a0b0c".to_string()),
        accent: Some("FF00FF".to_string()),
        ..PaletteConfig::default()
    };
    let palette = Palette::from_config(config, &Palette::dark());
    assert_eq!(palette.background, Color::Rgb(10, 11, 12));
    assert_eq!(palette.accent, Color::Rgb(255, 0, 255));
    assert_eq!(palette.foreground, Color::Rgb(229, 225, 219));
}

#[test]
fn invalid_colors_keep_the_current_palette() {
    let config = PaletteConfig {
        background: Some("not a color".to_string()),
        border: Some("#12345".to_string()),
        ring: Some("#gg0000".to_string()),
        ..PaletteConfig::default()
    };
    let palette = Palette::from_config(config, &Palette::dark());
    assert_eq!(palette.background, Color::Rgb(26, 25, 24));
    assert_eq!(palette.border, Color::Rgb(79, 75, 69));
    assert_eq!(palette.ring, Color::Rgb(179, 172, 160));
}

#[test]
fn a_palette_becomes_the_render_theme() {
    let theme = Theme::from(Palette::amoled());
    assert_eq!(theme.background, Color::Rgb(0, 0, 0));
    assert_eq!(theme.accent, Color::Rgb(203, 203, 203));
}

#[test]
fn builtin_theme_text_and_accents_remain_legible_on_both_surfaces() {
    for (name, palette) in [
        ("Dark", Palette::dark()),
        ("Bye Retina", Palette::bye_retina()),
        ("Bone", Palette::bone()),
        ("Amoled", Palette::amoled()),
    ] {
        for surface in [palette.background, palette.secondary] {
            for color in [
                palette.foreground,
                palette.muted,
                palette.accent,
                palette.primary,
                palette.success,
                palette.destructive,
                palette.warning,
            ] {
                let a = luminance(color);
                let b = luminance(surface);
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    contrast >= 4.5,
                    "{name}: {color:?} on {surface:?} has contrast {contrast:.2}"
                );
            }
        }
    }
}

fn luminance(color: Color) -> f64 {
    let Color::Rgb(r, g, b) = color else {
        panic!("built-in palette must provide RGB colors")
    };
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}
