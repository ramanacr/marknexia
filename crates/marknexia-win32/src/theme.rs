//! Pure theme decisions for the native shell.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemePreference {
    System,
    Light,
    Dark,
    /// Warm paper (Rust edition only, RP-1).
    Sepia,
    /// Low-contrast dark (Rust edition only, RP-1).
    Dusk,
}

impl ThemePreference {
    /// The theme selector order (toolbar field and Preferences dialog).
    pub const ALL: [Self; 5] = [
        Self::System,
        Self::Light,
        Self::Dark,
        Self::Sepia,
        Self::Dusk,
    ];

    /// The toolbar field text.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Sepia => "Sepia",
            Self::Dusk => "Dusk",
        }
    }

    /// The position in [`Self::ALL`].
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|theme| *theme == self)
            .unwrap_or(0)
    }

    /// The choice at `index` in [`Self::ALL`]; `System` when out of range.
    #[must_use]
    pub fn from_index(index: isize) -> Self {
        usize::try_from(index)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::System)
    }

    /// The page theme (`data-theme`) for this preference. Windows high
    /// contrast is not a factor: the browser's forced colors mode replaces
    /// the colors of every theme, so a page rendered under high contrast
    /// shows its chosen theme again once high contrast turns off, without a
    /// re-render.
    #[must_use]
    pub fn document_theme(self) -> marknexia_core::contracts::AppTheme {
        use marknexia_core::contracts::AppTheme;
        match self {
            Self::System => AppTheme::System,
            Self::Light => AppTheme::Light,
            Self::Dark => AppTheme::Dark,
            Self::Sepia => AppTheme::Sepia,
            Self::Dusk => AppTheme::Dusk,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectiveTheme {
    Light,
    Dark,
    HighContrast,
    /// Rust edition only (RP-1).
    Sepia,
    /// Rust edition only (RP-1).
    Dusk,
}

impl EffectiveTheme {
    /// Dark window chrome: the dark title bar, dark control styles and the
    /// owner-drawn dark menu bar.
    #[must_use]
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::Dusk)
    }

    /// Standard controls (static texts, edits, lists) get the palette's
    /// colors. Light keeps the system colors, as in .NET; high contrast
    /// keeps the system colors always.
    #[must_use]
    pub fn paints_controls(self) -> bool {
        matches!(self, Self::Dark | Self::Sepia | Self::Dusk)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SystemColorRole {
    Window,
    WindowText,
    Highlight,
    HighlightText,
    ButtonFace,
    ButtonText,
    GrayText,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorSpec {
    Rgb(u32),
    System(SystemColorRole),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Palette {
    pub background: ColorSpec,
    pub surface: ColorSpec,
    pub elevated: ColorSpec,
    pub hover: ColorSpec,
    pub border: ColorSpec,
    pub subtle_border: ColorSpec,
    pub text: ColorSpec,
    pub text_secondary: ColorSpec,
    pub text_disabled: ColorSpec,
    pub accent: ColorSpec,
    pub accent_hover: ColorSpec,
    pub accent_pressed: ColorSpec,
    pub on_accent: ColorSpec,
    pub success: ColorSpec,
    pub info: ColorSpec,
    pub warning: ColorSpec,
    pub error: ColorSpec,
}

impl Palette {
    pub fn all(self) -> [ColorSpec; 17] {
        [
            self.background,
            self.surface,
            self.elevated,
            self.hover,
            self.border,
            self.subtle_border,
            self.text,
            self.text_secondary,
            self.text_disabled,
            self.accent,
            self.accent_hover,
            self.accent_pressed,
            self.on_accent,
            self.success,
            self.info,
            self.warning,
            self.error,
        ]
    }
}

pub fn resolve_theme(
    preference: ThemePreference,
    os_dark: bool,
    high_contrast: bool,
) -> EffectiveTheme {
    if high_contrast {
        return EffectiveTheme::HighContrast;
    }
    match preference {
        ThemePreference::Light => EffectiveTheme::Light,
        ThemePreference::Dark => EffectiveTheme::Dark,
        ThemePreference::Sepia => EffectiveTheme::Sepia,
        ThemePreference::Dusk => EffectiveTheme::Dusk,
        ThemePreference::System if os_dark => EffectiveTheme::Dark,
        ThemePreference::System => EffectiveTheme::Light,
    }
}

pub fn palette(theme: EffectiveTheme) -> Palette {
    use ColorSpec::{Rgb, System};
    use SystemColorRole as S;

    match theme {
        EffectiveTheme::Dark => Palette {
            background: Rgb(0x171A1C),
            surface: Rgb(0x24292C),
            elevated: Rgb(0x303639),
            hover: Rgb(0x383F42),
            border: Rgb(0x485054),
            subtle_border: Rgb(0x353B3E),
            text: Rgb(0xF1F4EF),
            text_secondary: Rgb(0xAAB2B0),
            text_disabled: Rgb(0x707876),
            accent: Rgb(0xB7FF3C),
            accent_hover: Rgb(0xC9FF70),
            accent_pressed: Rgb(0x8FD622),
            on_accent: Rgb(0x172000),
            success: Rgb(0x68E875),
            info: Rgb(0x62C3FF),
            warning: Rgb(0xFFC857),
            error: Rgb(0xFF6577),
        },
        EffectiveTheme::Light => Palette {
            background: Rgb(0xF8FAFC),
            surface: Rgb(0xFFFFFF),
            elevated: Rgb(0xF1F5F9),
            hover: Rgb(0xE2E8F0),
            border: Rgb(0xCBD5E1),
            subtle_border: Rgb(0xCBD5E1),
            text: Rgb(0x0F172A),
            text_secondary: Rgb(0x64748B),
            text_disabled: Rgb(0x94A3B8),
            accent: Rgb(0x06B6D4),
            accent_hover: Rgb(0x0891B2),
            accent_pressed: Rgb(0x0E7490),
            on_accent: Rgb(0x0F172A),
            success: Rgb(0x1A7F37),
            info: Rgb(0x2563EB),
            warning: Rgb(0x9A6700),
            error: Rgb(0xCF222E),
        },
        // Warm paper: brown ink on cream. Every text color keeps at least
        // 4.5:1 against `background` and `surface`.
        EffectiveTheme::Sepia => Palette {
            background: Rgb(0xF4ECDD),
            surface: Rgb(0xFBF6EC),
            elevated: Rgb(0xEFE5D2),
            hover: Rgb(0xE6D9C0),
            border: Rgb(0xCDBB9A),
            subtle_border: Rgb(0xDCCDB0),
            text: Rgb(0x3B2F22),
            text_secondary: Rgb(0x6B5C48),
            text_disabled: Rgb(0x9C8C74),
            accent: Rgb(0x9A5B1E),
            accent_hover: Rgb(0x84491A),
            accent_pressed: Rgb(0x6B3A12),
            on_accent: Rgb(0xFFFFFF),
            success: Rgb(0x3D6B21),
            info: Rgb(0x8A4B14),
            warning: Rgb(0x855600),
            error: Rgb(0xA8261E),
        },
        // Low-contrast dark: soft grey-blue text on slate, for long reading
        // in a dim room. Text still keeps at least 4.5:1.
        EffectiveTheme::Dusk => Palette {
            background: Rgb(0x1F232B),
            surface: Rgb(0x262A33),
            elevated: Rgb(0x2E333D),
            hover: Rgb(0x383E4A),
            border: Rgb(0x4A515E),
            subtle_border: Rgb(0x363B46),
            text: Rgb(0xC9CDD4),
            text_secondary: Rgb(0x979CA6),
            text_disabled: Rgb(0x6C717B),
            accent: Rgb(0x8FB8DE),
            accent_hover: Rgb(0xA6C8E8),
            accent_pressed: Rgb(0x6F9CC6),
            on_accent: Rgb(0x1C2027),
            success: Rgb(0x8FC79A),
            info: Rgb(0x8FB8DE),
            warning: Rgb(0xD9B46A),
            error: Rgb(0xE08A8A),
        },
        EffectiveTheme::HighContrast => Palette {
            background: System(S::Window),
            surface: System(S::ButtonFace),
            elevated: System(S::ButtonFace),
            hover: System(S::Highlight),
            border: System(S::ButtonText),
            subtle_border: System(S::ButtonText),
            text: System(S::WindowText),
            text_secondary: System(S::WindowText),
            text_disabled: System(S::GrayText),
            accent: System(S::Highlight),
            accent_hover: System(S::Highlight),
            accent_pressed: System(S::Highlight),
            on_accent: System(S::HighlightText),
            success: System(S::WindowText),
            info: System(S::WindowText),
            warning: System(S::WindowText),
            error: System(S::WindowText),
        },
    }
}
