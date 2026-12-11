use marknexia_win32::theme::{
    ColorSpec, EffectiveTheme, SystemColorRole, ThemePreference, palette, resolve_theme,
};

#[test]
fn system_preference_follows_windows_but_explicit_modes_do_not() {
    assert_eq!(
        resolve_theme(ThemePreference::System, false, false),
        EffectiveTheme::Light
    );
    assert_eq!(
        resolve_theme(ThemePreference::System, true, false),
        EffectiveTheme::Dark
    );
    assert_eq!(
        resolve_theme(ThemePreference::Light, true, false),
        EffectiveTheme::Light
    );
    assert_eq!(
        resolve_theme(ThemePreference::Dark, false, false),
        EffectiveTheme::Dark
    );
}

#[test]
fn windows_high_contrast_overrides_all_brand_preferences() {
    for preference in [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Dark,
    ] {
        assert_eq!(
            resolve_theme(preference, false, true),
            EffectiveTheme::HighContrast
        );
        assert_eq!(
            resolve_theme(preference, true, true),
            EffectiveTheme::HighContrast
        );
    }
}

#[test]
fn dark_palette_uses_the_approved_metallic_radium_tokens() {
    let colors = palette(EffectiveTheme::Dark);
    assert_eq!(colors.background, ColorSpec::Rgb(0x171A1C));
    assert_eq!(colors.surface, ColorSpec::Rgb(0x24292C));
    assert_eq!(colors.elevated, ColorSpec::Rgb(0x303639));
    assert_eq!(colors.hover, ColorSpec::Rgb(0x383F42));
    assert_eq!(colors.border, ColorSpec::Rgb(0x485054));
    assert_eq!(colors.subtle_border, ColorSpec::Rgb(0x353B3E));
    assert_eq!(colors.text, ColorSpec::Rgb(0xF1F4EF));
    assert_eq!(colors.text_secondary, ColorSpec::Rgb(0xAAB2B0));
    assert_eq!(colors.text_disabled, ColorSpec::Rgb(0x707876));
    assert_eq!(colors.accent, ColorSpec::Rgb(0xB7FF3C));
    assert_eq!(colors.accent_hover, ColorSpec::Rgb(0xC9FF70));
    assert_eq!(colors.accent_pressed, ColorSpec::Rgb(0x8FD622));
    assert_eq!(colors.on_accent, ColorSpec::Rgb(0x172000));
    assert_eq!(colors.success, ColorSpec::Rgb(0x68E875));
    assert_eq!(colors.info, ColorSpec::Rgb(0x62C3FF));
    assert_eq!(colors.warning, ColorSpec::Rgb(0xFFC857));
    assert_eq!(colors.error, ColorSpec::Rgb(0xFF6577));
}

#[test]
fn light_palette_preserves_existing_marknexia_tokens() {
    let colors = palette(EffectiveTheme::Light);
    assert_eq!(colors.background, ColorSpec::Rgb(0xF8FAFC));
    assert_eq!(colors.surface, ColorSpec::Rgb(0xFFFFFF));
    assert_eq!(colors.elevated, ColorSpec::Rgb(0xF1F5F9));
    assert_eq!(colors.hover, ColorSpec::Rgb(0xE2E8F0));
    assert_eq!(colors.border, ColorSpec::Rgb(0xCBD5E1));
    assert_eq!(colors.subtle_border, ColorSpec::Rgb(0xCBD5E1));
    assert_eq!(colors.text, ColorSpec::Rgb(0x0F172A));
    assert_eq!(colors.text_secondary, ColorSpec::Rgb(0x64748B));
    assert_eq!(colors.text_disabled, ColorSpec::Rgb(0x94A3B8));
    assert_eq!(colors.accent, ColorSpec::Rgb(0x06B6D4));
    assert_eq!(colors.accent_hover, ColorSpec::Rgb(0x0891B2));
    assert_eq!(colors.accent_pressed, ColorSpec::Rgb(0x0E7490));
    assert_eq!(colors.on_accent, ColorSpec::Rgb(0x0F172A));
    assert_eq!(colors.success, ColorSpec::Rgb(0x1A7F37));
    assert_eq!(colors.info, ColorSpec::Rgb(0x2563EB));
    assert_eq!(colors.warning, ColorSpec::Rgb(0x9A6700));
    assert_eq!(colors.error, ColorSpec::Rgb(0xCF222E));
}

#[test]
fn high_contrast_uses_system_colors_not_fixed_brand_colors() {
    let colors = palette(EffectiveTheme::HighContrast);
    assert_eq!(
        colors.background,
        ColorSpec::System(SystemColorRole::Window)
    );
    assert_eq!(colors.text, ColorSpec::System(SystemColorRole::WindowText));
    assert_eq!(
        colors.surface,
        ColorSpec::System(SystemColorRole::ButtonFace)
    );
    assert_eq!(
        colors.border,
        ColorSpec::System(SystemColorRole::ButtonText)
    );
    assert_eq!(colors.hover, ColorSpec::System(SystemColorRole::Highlight));
    assert_eq!(
        colors.text_disabled,
        ColorSpec::System(SystemColorRole::GrayText)
    );
    assert_eq!(colors.accent, ColorSpec::System(SystemColorRole::Highlight));
    assert_eq!(
        colors.on_accent,
        ColorSpec::System(SystemColorRole::HighlightText)
    );
    assert!(
        colors
            .all()
            .iter()
            .all(|color| matches!(color, ColorSpec::System(_)))
    );
}

/// WCAG relative luminance of a 0xRRGGBB color.
fn luminance(rgb: u32) -> f64 {
    let channel = |shift: u32| {
        let value = f64::from((rgb >> shift) & 0xFF) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

fn contrast(a: ColorSpec, b: ColorSpec) -> f64 {
    let (ColorSpec::Rgb(a), ColorSpec::Rgb(b)) = (a, b) else {
        panic!("brand palettes use fixed colors");
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn reading_themes_resolve_and_yield_to_high_contrast() {
    assert_eq!(
        resolve_theme(ThemePreference::Sepia, true, false),
        EffectiveTheme::Sepia
    );
    assert_eq!(
        resolve_theme(ThemePreference::Dusk, false, false),
        EffectiveTheme::Dusk
    );
    for preference in [ThemePreference::Sepia, ThemePreference::Dusk] {
        for os_dark in [false, true] {
            assert_eq!(
                resolve_theme(preference, os_dark, true),
                EffectiveTheme::HighContrast
            );
        }
    }
    assert!(EffectiveTheme::Dusk.is_dark());
    assert!(!EffectiveTheme::Sepia.is_dark());
    assert!(!EffectiveTheme::HighContrast.paints_controls());
    assert!(!EffectiveTheme::Light.paints_controls());
    for (index, theme) in ThemePreference::ALL.into_iter().enumerate() {
        assert_eq!(theme.index(), index);
        assert_eq!(ThemePreference::from_index(index as isize), theme);
    }
    assert_eq!(ThemePreference::from_index(-1), ThemePreference::System);
    assert_eq!(ThemePreference::from_index(99), ThemePreference::System);
}

#[test]
fn reading_theme_text_keeps_readable_contrast() {
    for theme in [EffectiveTheme::Sepia, EffectiveTheme::Dusk] {
        let colors = palette(theme);
        for surface in [colors.background, colors.surface, colors.elevated] {
            for text in [colors.text, colors.text_secondary] {
                let ratio = contrast(text, surface);
                assert!(
                    ratio >= 4.5,
                    "{theme:?}: {text:?} on {surface:?} is {ratio:.2}"
                );
            }
        }
        let ratio = contrast(colors.on_accent, colors.accent);
        assert!(ratio >= 4.5, "{theme:?}: on-accent is {ratio:.2}");
        let ratio = contrast(colors.accent, colors.background);
        assert!(ratio >= 3.0, "{theme:?}: accent is {ratio:.2}");
    }
    // Dusk is the low-contrast choice: softer than Dark.
    assert!(
        contrast(
            palette(EffectiveTheme::Dusk).text,
            palette(EffectiveTheme::Dusk).background
        ) < contrast(
            palette(EffectiveTheme::Dark).text,
            palette(EffectiveTheme::Dark).background
        )
    );
}

#[test]
fn every_preference_keeps_its_page_theme_also_under_high_contrast() {
    use marknexia_core::contracts::AppTheme;
    // No high-contrast input: forced colors replace the page colors, and the
    // chosen theme returns when high contrast turns off without a re-render.
    let expected = [
        (ThemePreference::System, AppTheme::System),
        (ThemePreference::Light, AppTheme::Light),
        (ThemePreference::Dark, AppTheme::Dark),
        (ThemePreference::Sepia, AppTheme::Sepia),
        (ThemePreference::Dusk, AppTheme::Dusk),
    ];
    for (preference, theme) in expected {
        assert_eq!(preference.document_theme(), theme, "{preference:?}");
        // The chrome still follows high contrast.
        assert_eq!(
            resolve_theme(preference, false, true),
            EffectiveTheme::HighContrast
        );
    }
}
