use marknexia_win32::theme::{
    BRAND_PRIMARY, ColorSpec, EffectiveTheme, SystemColorRole, ThemePreference, current_row_tint,
    current_row_tint_percent, palette, resolve_theme,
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
/// Owner decision D-1 (UI-1): the "Ink" palette replaces the former
/// lime-on-near-black dark palette.
fn dark_palette_uses_the_thread_ink_tokens() {
    let colors = palette(EffectiveTheme::Dark);
    assert_eq!(colors.deck, ColorSpec::Rgb(0x0C1320));
    assert_eq!(colors.deck_hover, ColorSpec::Rgb(0x18212F));
    assert_eq!(colors.deck_pressed, ColorSpec::Rgb(0x1E2838));
    assert_eq!(colors.sheet, ColorSpec::Rgb(0x111A29));
    assert_eq!(colors.sheet_subtle, ColorSpec::Rgb(0x172234));
    assert_eq!(colors.raised, ColorSpec::Rgb(0x1C2739));
    assert_eq!(colors.hairline, ColorSpec::Rgb(0x233047));
    assert_eq!(colors.stroke_strong, ColorSpec::Rgb(0x62728D));
    assert_eq!(colors.text, ColorSpec::Rgb(0xE6ECF4));
    assert_eq!(colors.text_secondary, ColorSpec::Rgb(0x9DAABD));
    assert_eq!(colors.text_tertiary, ColorSpec::Rgb(0x66748A));
    assert_eq!(colors.primary, ColorSpec::Rgb(0x7AAEFF));
    assert_eq!(colors.primary_fill, ColorSpec::Rgb(0x2563EB));
    assert_eq!(colors.primary_hover, ColorSpec::Rgb(0x8DB8FF));
    assert_eq!(colors.primary_pressed, ColorSpec::Rgb(0x5C95F5));
    assert_eq!(colors.on_primary, ColorSpec::Rgb(0xFFFFFF));
    assert_eq!(colors.selection, ColorSpec::Rgb(0x1D3357));
    assert_eq!(colors.thread, ColorSpec::Rgb(0x22D3EE));
    assert_eq!(colors.success, ColorSpec::Rgb(0x5BD98A));
    assert_eq!(colors.warning, ColorSpec::Rgb(0xF2C14E));
    assert_eq!(colors.danger, ColorSpec::Rgb(0xFF7A85));
    assert_eq!(colors.info, ColorSpec::Rgb(0x7AAEFF));
    assert_eq!(colors.important, ColorSpec::Rgb(0xB79CFF));
}

#[test]
/// UI-1 "Daylight": brand blue is the only action colour; the thread is
/// the darker cyan, so it keeps 3:1 on the deck.
fn light_palette_uses_the_thread_daylight_tokens() {
    let colors = palette(EffectiveTheme::Light);
    assert_eq!(colors.deck, ColorSpec::Rgb(0xEDF1F6));
    assert_eq!(colors.deck_hover, ColorSpec::Rgb(0xE1E7EF));
    assert_eq!(colors.deck_pressed, ColorSpec::Rgb(0xD6DEE8));
    assert_eq!(colors.sheet, ColorSpec::Rgb(0xFFFFFF));
    assert_eq!(colors.sheet_subtle, ColorSpec::Rgb(0xF5F7FA));
    assert_eq!(colors.raised, ColorSpec::Rgb(0xFFFFFF));
    assert_eq!(colors.hairline, ColorSpec::Rgb(0xD5DCE5));
    assert_eq!(colors.stroke_strong, ColorSpec::Rgb(0x7A8799));
    assert_eq!(colors.text, ColorSpec::Rgb(0x0F172A));
    assert_eq!(colors.text_secondary, ColorSpec::Rgb(0x4B5768));
    assert_eq!(colors.text_tertiary, ColorSpec::Rgb(0x8A95A5));
    assert_eq!(colors.primary, ColorSpec::Rgb(0x2563EB));
    assert_eq!(colors.primary_fill, ColorSpec::Rgb(0x2563EB));
    assert_eq!(colors.primary_hover, ColorSpec::Rgb(0x1D4ED8));
    assert_eq!(colors.primary_pressed, ColorSpec::Rgb(0x1E40AF));
    assert_eq!(colors.on_primary, ColorSpec::Rgb(0xFFFFFF));
    assert_eq!(colors.selection, ColorSpec::Rgb(0xDCE7FB));
    assert_eq!(colors.thread, ColorSpec::Rgb(0x0891B2));
    assert_eq!(colors.success, ColorSpec::Rgb(0x187A35));
    assert_eq!(colors.warning, ColorSpec::Rgb(0x8F6000));
    assert_eq!(colors.danger, ColorSpec::Rgb(0xC42B1C));
    assert_eq!(colors.info, ColorSpec::Rgb(0x2563EB));
    assert_eq!(colors.important, ColorSpec::Rgb(0x7C3AED));
}

#[test]
fn high_contrast_uses_system_colors_not_fixed_brand_colors() {
    use SystemColorRole as S;
    let colors = palette(EffectiveTheme::HighContrast);
    for fill in [colors.deck, colors.sheet, colors.sheet_subtle] {
        assert_eq!(fill, ColorSpec::System(S::Window));
    }
    assert_eq!(colors.raised, ColorSpec::System(S::ButtonFace));
    for color in [
        colors.hairline,
        colors.stroke_strong,
        colors.text,
        colors.text_secondary,
    ] {
        assert_eq!(color, ColorSpec::System(S::WindowText));
    }
    assert_eq!(colors.text_tertiary, ColorSpec::System(S::GrayText));
    for color in [
        colors.primary,
        colors.primary_fill,
        colors.thread,
        colors.selection,
    ] {
        assert_eq!(color, ColorSpec::System(S::Highlight));
    }
    assert_eq!(colors.on_primary, ColorSpec::System(S::HighlightText));
    for severity in [
        colors.success,
        colors.warning,
        colors.danger,
        colors.info,
        colors.important,
    ] {
        assert_eq!(severity, ColorSpec::System(S::WindowText));
    }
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

const BRAND_THEMES: [EffectiveTheme; 4] = [
    EffectiveTheme::Light,
    EffectiveTheme::Dark,
    EffectiveTheme::Sepia,
    EffectiveTheme::Dusk,
];

/// UI-1 and the spec's accessibility rule 4: every text colour keeps
/// 4.5:1 on every fill it can sit on, and control borders and state marks
/// (stroke, thread, focus) keep 3:1 (WCAG 2.2 SC 1.4.3 and 1.4.11).
#[test]
fn contrast_floor_holds_for_every_theme() {
    for theme in BRAND_THEMES {
        let c = palette(theme);
        let fills = [
            ("deck", c.deck),
            ("deck_hover", c.deck_hover),
            ("sheet", c.sheet),
            ("sheet_subtle", c.sheet_subtle),
            ("raised", c.raised),
        ];
        let texts = [
            ("text", c.text),
            ("text_secondary", c.text_secondary),
            ("primary", c.primary),
            ("success", c.success),
            ("warning", c.warning),
            ("danger", c.danger),
            ("info", c.info),
            ("important", c.important),
        ];
        for (fill_name, fill) in fills {
            for (text_name, text) in texts {
                // Severity and link colours sit on the deck, the sheet and
                // its subtle fill; only body text sits on hover fills.
                if fill_name == "deck_hover" && !text_name.starts_with("text") {
                    continue;
                }
                let ratio = contrast(text, fill);
                assert!(
                    ratio >= 4.5,
                    "{theme:?}: {text_name} on {fill_name} is {ratio:.2}"
                );
            }
        }
        for (text_name, text) in [("text", c.text), ("text_secondary", c.text_secondary)] {
            let ratio = contrast(text, c.selection);
            assert!(
                ratio >= 4.5,
                "{theme:?}: {text_name} on selection is {ratio:.2}"
            );
        }
        let ratio = contrast(c.on_primary, c.primary_fill);
        assert!(ratio >= 4.5, "{theme:?}: on_primary is {ratio:.2}");
        for (mark_name, mark) in [
            ("stroke_strong", c.stroke_strong),
            ("thread", c.thread),
            ("primary", c.primary),
        ] {
            for (fill_name, fill) in [
                ("deck", c.deck),
                ("sheet", c.sheet),
                ("sheet_subtle", c.sheet_subtle),
                ("raised", c.raised),
            ] {
                let ratio = contrast(mark, fill);
                assert!(
                    ratio >= 3.0,
                    "{theme:?}: {mark_name} on {fill_name} is {ratio:.2}"
                );
            }
        }
    }
    // Dusk is the low-contrast choice: softer than Dark.
    let (dusk, dark) = (palette(EffectiveTheme::Dusk), palette(EffectiveTheme::Dark));
    assert!(contrast(dusk.text, dusk.deck) < contrast(dark.text, dark.deck));
}

#[test]
fn brand_palettes_use_fixed_colors_and_distinct_layers() {
    for theme in BRAND_THEMES {
        let c = palette(theme);
        assert!(
            c.all()
                .iter()
                .all(|color| matches!(color, ColorSpec::Rgb(_)))
        );
        // The deck and the sheet are two visible layers.
        assert_ne!(c.deck, c.sheet, "{theme:?}");
        assert_ne!(c.deck, c.deck_hover, "{theme:?}");
        assert_ne!(c.deck_hover, c.deck_pressed, "{theme:?}");
    }
}

#[test]
fn non_colour_tokens_follow_the_thread_spec() {
    use marknexia_win32::theme::{TypeFace, metrics, motion, radius, spacing, type_scale};
    use std::time::Duration;
    assert_eq!(spacing::SCALE, [2, 4, 8, 12, 16, 20, 24, 32, 40, 48]);
    assert!(spacing::SCALE.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        (radius::CONTROL, radius::BUTTON, radius::SURFACE),
        (4, 6, 8)
    );
    assert_eq!(radius::pill(4), 2);
    assert_eq!((type_scale::BODY.size, type_scale::BODY.line), (14, 20));
    assert_eq!(type_scale::BODY_STRONG.weight, 600);
    assert_eq!(type_scale::CAPTION.face, TypeFace::Small);
    assert_eq!(type_scale::DIALOG_TITLE.size, 20);
    assert_eq!(
        TypeFace::Icons.names(),
        ("Segoe Fluent Icons", "Segoe MDL2 Assets")
    );
    // D-3: list rows and dialog buttons 36; chrome buttons keep 44.
    assert_eq!(metrics::LIST_ROW, 36);
    assert_eq!(metrics::DIALOG_BUTTON_HIT, 36);
    assert_eq!(metrics::CHROME_TARGET, 44);
    assert_eq!(motion::FAST, Duration::from_millis(83));
    assert_eq!(motion::NORMAL, Duration::from_millis(167));
    assert_eq!(motion::SLOW, Duration::from_millis(250));
    assert_eq!(motion::exit(motion::SLOW), Duration::from_millis(150));
    assert!(motion::FAST < motion::NORMAL && motion::NORMAL < motion::SLOW);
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

/// The diagnostics card (spec 5.8, UI-17): the severity tone at 10 % over
/// the sheet; text keeps 4.5:1 and the tone glyph 3:1 on it in every
/// brand theme. High contrast never blends system colours.
#[test]
fn the_diagnostics_card_tint_keeps_text_readable() {
    assert_eq!(
        ColorSpec::Rgb(0xFFFFFF).mix(ColorSpec::Rgb(0x000000), 10),
        ColorSpec::Rgb(0xE6E6E6)
    );
    assert_eq!(
        ColorSpec::Rgb(0x102030).mix(ColorSpec::Rgb(0x102030), 35),
        ColorSpec::Rgb(0x102030)
    );
    assert_eq!(
        ColorSpec::Rgb(0x000000).mix(ColorSpec::Rgb(0xFFFFFF), 100),
        ColorSpec::Rgb(0xFFFFFF)
    );
    let window = ColorSpec::System(SystemColorRole::Window);
    assert_eq!(window.mix(ColorSpec::Rgb(0xFF0000), 10), window);
    for theme in [
        EffectiveTheme::Light,
        EffectiveTheme::Dark,
        EffectiveTheme::Sepia,
        EffectiveTheme::Dusk,
    ] {
        let colors = palette(theme);
        for tone in [colors.info, colors.warning, colors.danger] {
            let card = colors.sheet.mix(tone, 10);
            assert!(
                contrast(colors.text, card) >= 4.5,
                "{theme:?}: text on the {tone:?} card"
            );
            assert!(
                contrast(tone, card) >= 3.0,
                "{theme:?}: the {tone:?} glyph on its card"
            );
        }
    }
}

/// UI-31: the outline's current row is brand blue `#2563EB` at low opacity
/// over the deck (14 % on the light decks, 28 % on the dark ones), and its
/// text keeps 4.5:1 on it. High contrast has no tint: Highlight.
#[test]
fn the_current_outline_row_is_a_brand_tint() {
    assert_eq!(BRAND_PRIMARY, ColorSpec::Rgb(0x2563EB));
    let expected = [
        (EffectiveTheme::Light, 14, 0xD1DDF4),
        (EffectiveTheme::Dark, 28, 0x132959),
        (EffectiveTheme::Sepia, 14, 0xD3D4D7),
        (EffectiveTheme::Dusk, 28, 0x1D315D),
    ];
    for (theme, percent, tint) in expected {
        assert_eq!(current_row_tint_percent(theme), percent, "{theme:?}");
        let fill = current_row_tint(theme);
        assert_eq!(fill, ColorSpec::Rgb(tint), "{theme:?}");
        assert_eq!(
            fill,
            palette(theme).deck.mix(BRAND_PRIMARY, percent),
            "{theme:?}"
        );
        let ratio = contrast(palette(theme).text, fill);
        assert!(ratio >= 4.5, "{theme:?}: text on the tint {ratio:.2}:1");
        assert_ne!(fill, palette(theme).deck, "{theme:?}: the tint must show");
    }
    assert_eq!(
        current_row_tint(EffectiveTheme::HighContrast),
        ColorSpec::System(SystemColorRole::Highlight)
    );
}
