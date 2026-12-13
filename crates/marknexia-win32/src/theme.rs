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

impl ColorSpec {
    /// `tone` laid over `self` at `percent` (0 to 100) opacity, as one
    /// opaque colour (the diagnostics card: tone at 10 % over the sheet,
    /// its border at 35 %; spec 5.8). A system colour is never blended:
    /// high contrast keeps `self`.
    #[must_use]
    pub fn mix(self, tone: Self, percent: u32) -> Self {
        let (Self::Rgb(base), Self::Rgb(tone)) = (self, tone) else {
            return self;
        };
        let percent = percent.min(100);
        let channel = |shift: u32| {
            let base = (base >> shift) & 0xff;
            let tone = (tone >> shift) & 0xff;
            ((base * (100 - percent) + tone * percent + 50) / 100) << shift
        };
        Self::Rgb(channel(16) | channel(8) | channel(0))
    }
}

/// The colour roles of the "Thread" design (`compat/decisions/ui-revamp.md`,
/// UI-1). The chrome is two layers: the `deck` (command bar, sidebar,
/// status bar, title band) and the `sheet` (the document column, find bar,
/// dialog content). `primary` is the only action colour; `thread` (the
/// symbol's cyan line) marks "where you are" and nothing else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Palette {
    /// Base layer: title band, command bar, sidebar, status bar.
    pub deck: ColorSpec,
    /// Hover fill on the deck (buttons, rows, tabs).
    pub deck_hover: ColorSpec,
    /// Pressed fill on the deck.
    pub deck_pressed: ColorSpec,
    /// Document column, find bar, dialog content, popups.
    pub sheet: ColorSpec,
    /// Code blocks, table headers, dialog footer band, input fields.
    pub sheet_subtle: ColorSpec,
    /// Selected tab, selected segment, tooltip.
    pub raised: ColorSpec,
    /// Dividers and edges (decorative, no contrast floor).
    pub hairline: ColorSpec,
    /// Input and control borders (at least 3:1 against their background).
    pub stroke_strong: ColorSpec,
    /// Primary text (at least 4.5:1).
    pub text: ColorSpec,
    /// Captions, inactive tabs, metadata (at least 4.5:1).
    pub text_secondary: ColorSpec,
    /// Disabled text and placeholders (no contrast floor).
    pub text_tertiary: ColorSpec,
    /// Links, focus ring, selected-state marks (text and marks).
    pub primary: ColorSpec,
    /// Primary button fill (differs from `primary` only in dark themes).
    pub primary_fill: ColorSpec,
    pub primary_hover: ColorSpec,
    pub primary_pressed: ColorSpec,
    /// Text on `primary_fill`.
    pub on_primary: ColorSpec,
    /// Selected list row fill.
    pub selection: ColorSpec,
    /// The thread line and its nodes (at least 3:1 against deck and sheet).
    pub thread: ColorSpec,
    pub success: ColorSpec,
    pub warning: ColorSpec,
    pub danger: ColorSpec,
    pub info: ColorSpec,
    pub important: ColorSpec,
}

impl Palette {
    pub fn all(self) -> [ColorSpec; 23] {
        [
            self.deck,
            self.deck_hover,
            self.deck_pressed,
            self.sheet,
            self.sheet_subtle,
            self.raised,
            self.hairline,
            self.stroke_strong,
            self.text,
            self.text_secondary,
            self.text_tertiary,
            self.primary,
            self.primary_fill,
            self.primary_hover,
            self.primary_pressed,
            self.on_primary,
            self.selection,
            self.thread,
            self.success,
            self.warning,
            self.danger,
            self.info,
            self.important,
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
        // "Ink": blue-ink navy from the brand Dark colour (UI-1, owner
        // decision D-1 replaces the former lime-on-near-black palette).
        EffectiveTheme::Dark => Palette {
            deck: Rgb(0x0C1320),
            deck_hover: Rgb(0x18212F),
            deck_pressed: Rgb(0x1E2838),
            sheet: Rgb(0x111A29),
            sheet_subtle: Rgb(0x172234),
            raised: Rgb(0x1C2739),
            hairline: Rgb(0x233047),
            stroke_strong: Rgb(0x62728D),
            text: Rgb(0xE6ECF4),
            text_secondary: Rgb(0x9DAABD),
            text_tertiary: Rgb(0x66748A),
            primary: Rgb(0x7AAEFF),
            primary_fill: Rgb(0x2563EB),
            primary_hover: Rgb(0x8DB8FF),
            primary_pressed: Rgb(0x5C95F5),
            on_primary: Rgb(0xFFFFFF),
            selection: Rgb(0x1D3357),
            thread: Rgb(0x22D3EE),
            success: Rgb(0x5BD98A),
            warning: Rgb(0xF2C14E),
            danger: Rgb(0xFF7A85),
            info: Rgb(0x7AAEFF),
            important: Rgb(0xB79CFF),
        },
        // "Daylight": blue-grey inks, brand blue as the only action colour.
        EffectiveTheme::Light => Palette {
            deck: Rgb(0xEDF1F6),
            deck_hover: Rgb(0xE1E7EF),
            deck_pressed: Rgb(0xD6DEE8),
            sheet: Rgb(0xFFFFFF),
            sheet_subtle: Rgb(0xF5F7FA),
            raised: Rgb(0xFFFFFF),
            hairline: Rgb(0xD5DCE5),
            stroke_strong: Rgb(0x7A8799),
            text: Rgb(0x0F172A),
            text_secondary: Rgb(0x4B5768),
            text_tertiary: Rgb(0x8A95A5),
            primary: Rgb(0x2563EB),
            primary_fill: Rgb(0x2563EB),
            primary_hover: Rgb(0x1D4ED8),
            primary_pressed: Rgb(0x1E40AF),
            on_primary: Rgb(0xFFFFFF),
            selection: Rgb(0xDCE7FB),
            thread: Rgb(0x0891B2),
            success: Rgb(0x187A35),
            warning: Rgb(0x8F6000),
            danger: Rgb(0xC42B1C),
            info: Rgb(0x2563EB),
            important: Rgb(0x7C3AED),
        },
        // Warm paper: brown ink on cream (RP-1). Every text colour keeps at
        // least 4.5:1 against every fill.
        EffectiveTheme::Sepia => Palette {
            deck: Rgb(0xEFE6D4),
            deck_hover: Rgb(0xE6D9C0),
            deck_pressed: Rgb(0xDED0B4),
            sheet: Rgb(0xFBF6EC),
            sheet_subtle: Rgb(0xF4ECDD),
            raised: Rgb(0xFFFCF5),
            hairline: Rgb(0xDCCDB0),
            stroke_strong: Rgb(0x8C7B60),
            text: Rgb(0x3B2F22),
            text_secondary: Rgb(0x6B5C48),
            text_tertiary: Rgb(0x9C8C74),
            primary: Rgb(0x925418),
            primary_fill: Rgb(0x925418),
            primary_hover: Rgb(0x84491A),
            primary_pressed: Rgb(0x6B3A12),
            on_primary: Rgb(0xFFFFFF),
            selection: Rgb(0xEADBC0),
            thread: Rgb(0x2F7A80),
            success: Rgb(0x3D6B21),
            warning: Rgb(0x855600),
            danger: Rgb(0xA8261E),
            info: Rgb(0x8A4B14),
            important: Rgb(0x7A3E8F),
        },
        // Low-contrast dark: soft grey-blue text on slate, for long reading
        // in a dim room (RP-1). Text still keeps at least 4.5:1.
        EffectiveTheme::Dusk => Palette {
            deck: Rgb(0x1A1E26),
            deck_hover: Rgb(0x262B34),
            deck_pressed: Rgb(0x30353F),
            sheet: Rgb(0x222730),
            sheet_subtle: Rgb(0x2A2F38),
            raised: Rgb(0x2E333D),
            hairline: Rgb(0x363B46),
            stroke_strong: Rgb(0x7A8394),
            text: Rgb(0xC9CDD4),
            text_secondary: Rgb(0x979CA6),
            text_tertiary: Rgb(0x6C717B),
            primary: Rgb(0x8FB8DE),
            primary_fill: Rgb(0x8FB8DE),
            primary_hover: Rgb(0xA6C8E8),
            primary_pressed: Rgb(0x6F9CC6),
            on_primary: Rgb(0x1C2027),
            selection: Rgb(0x283447),
            thread: Rgb(0x7FC8D6),
            success: Rgb(0x8FC79A),
            warning: Rgb(0xD9B46A),
            danger: Rgb(0xE08A8A),
            info: Rgb(0x8FB8DE),
            important: Rgb(0xB9A3E3),
        },
        // System colours only (gate `uia-native-high-contrast`): no brand
        // colour and no thread colour; the thread is a Highlight line.
        EffectiveTheme::HighContrast => Palette {
            deck: System(S::Window),
            deck_hover: System(S::Highlight),
            deck_pressed: System(S::Highlight),
            sheet: System(S::Window),
            sheet_subtle: System(S::Window),
            raised: System(S::ButtonFace),
            hairline: System(S::WindowText),
            stroke_strong: System(S::WindowText),
            text: System(S::WindowText),
            text_secondary: System(S::WindowText),
            text_tertiary: System(S::GrayText),
            primary: System(S::Highlight),
            primary_fill: System(S::Highlight),
            primary_hover: System(S::Highlight),
            primary_pressed: System(S::Highlight),
            on_primary: System(S::HighlightText),
            selection: System(S::Highlight),
            thread: System(S::Highlight),
            success: System(S::WindowText),
            warning: System(S::WindowText),
            danger: System(S::WindowText),
            info: System(S::WindowText),
            important: System(S::WindowText),
        },
    }
}

/// Brand Primary (spec 3.2, `#2563EB`).
pub const BRAND_PRIMARY: ColorSpec = ColorSpec::Rgb(0x2563EB);

/// Opacity in percent of the outline's current-row tint: brand blue over
/// the deck, stronger on the dark decks so the pill stays visible (UI-31).
#[must_use]
pub fn current_row_tint_percent(theme: EffectiveTheme) -> u32 {
    if theme.is_dark() { 28 } else { 14 }
}

/// The fill of the outline's current row (UI-31): brand blue at low
/// opacity over the deck, as one opaque colour. High contrast has no tint:
/// the row is `Highlight` (its text and marks `HighlightText`).
#[must_use]
pub fn current_row_tint(theme: EffectiveTheme) -> ColorSpec {
    if theme == EffectiveTheme::HighContrast {
        return ColorSpec::System(SystemColorRole::Highlight);
    }
    palette(theme)
        .deck
        .mix(BRAND_PRIMARY, current_row_tint_percent(theme))
}

// ---------------------------------------------------------------------------
// Design tokens beyond colour (UI-1). Sizes are DIPs (device-independent
// pixels); code converts them with the window DPI and the interface zoom.
// Phase P0 only defines them: the layout keeps its current metrics until the
// later phases of the revamp adopt these values.
// ---------------------------------------------------------------------------

/// The face family of a type token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TypeFace {
    /// Segoe UI Variable Small (optical size for 12 DIPs and below).
    Small,
    /// Segoe UI Variable Text.
    Text,
    /// Segoe UI Variable Display.
    Display,
    /// Segoe Fluent Icons, else Segoe MDL2 Assets.
    Icons,
}

impl TypeFace {
    /// The preferred face name, then the fallback when it is not installed.
    #[must_use]
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Small => ("Segoe UI Variable Small", "Segoe UI"),
            Self::Text => ("Segoe UI Variable Text", "Segoe UI"),
            Self::Display => ("Segoe UI Variable Display", "Segoe UI"),
            Self::Icons => ("Segoe Fluent Icons", "Segoe MDL2 Assets"),
        }
    }
}

/// One step of the type scale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypeToken {
    pub face: TypeFace,
    /// Font size in DIPs.
    pub size: u32,
    /// Line height in DIPs.
    pub line: u32,
    /// Font weight (400 regular, 600 semibold).
    pub weight: u32,
}

/// The type scale. Sentence case everywhere; no all-caps labels.
pub mod type_scale {
    use super::{TypeFace, TypeToken};

    /// Status bar, secondary row text, shortcut hints.
    pub const CAPTION: TypeToken = TypeToken {
        face: TypeFace::Small,
        size: 12,
        line: 16,
        weight: 400,
    };
    /// Buttons, tabs, lists, inputs.
    pub const BODY: TypeToken = TypeToken {
        face: TypeFace::Text,
        size: 14,
        line: 20,
        weight: 400,
    };
    /// Selected tab, current outline row, dialog labels.
    pub const BODY_STRONG: TypeToken = TypeToken {
        weight: 600,
        ..BODY
    };
    /// Sidebar headings and dialog group headings.
    pub const SECTION: TypeToken = TypeToken {
        face: TypeFace::Text,
        size: 12,
        line: 16,
        weight: 600,
    };
    /// "Marknexia" in the title band.
    pub const WORDMARK: TypeToken = TypeToken {
        face: TypeFace::Display,
        size: 14,
        line: 20,
        weight: 600,
    };
    /// Dialog headline.
    pub const DIALOG_TITLE: TypeToken = TypeToken {
        face: TypeFace::Display,
        size: 20,
        line: 28,
        weight: 600,
    };
    /// Command and row glyphs.
    pub const ICON: TypeToken = TypeToken {
        face: TypeFace::Icons,
        size: 16,
        line: 16,
        weight: 400,
    };
    /// Chevrons and the close-tab glyph.
    pub const ICON_SMALL: TypeToken = TypeToken {
        face: TypeFace::Icons,
        size: 12,
        line: 12,
        weight: 400,
    };
}

/// The spacing scale (DIPs, 4-DIP grid with a 2-DIP half step).
pub mod spacing {
    pub const XXS: u32 = 2;
    pub const XS: u32 = 4;
    pub const S: u32 = 8;
    pub const M: u32 = 12;
    pub const L: u32 = 16;
    pub const XL: u32 = 20;
    pub const XXL: u32 = 24;
    pub const XXXL: u32 = 32;
    pub const HUGE: u32 = 40;
    pub const MAX: u32 = 48;
    /// Every step, smallest first.
    pub const SCALE: [u32; 10] = [XXS, XS, S, M, L, XL, XXL, XXXL, HUGE, MAX];
}

/// Corner radii (DIPs).
pub mod radius {
    /// Inputs, check boxes, crumbs.
    pub const CONTROL: u32 = 4;
    /// Buttons, tabs, list-row pills, segments.
    pub const BUTTON: u32 = 6;
    /// Sheet corner, dialogs, cards, code blocks, callouts.
    pub const SURFACE: u32 = 8;

    /// A pill: half the height (progress track, thread nodes).
    #[must_use]
    pub const fn pill(height: u32) -> u32 {
        height / 2
    }
}

/// Target component metrics (DIPs). Owner decision D-3: list rows and
/// dialog buttons are 36; chrome (toolbar) buttons keep the 44-DIP hit area.
pub mod metrics {
    /// Minimum hit area of a chrome button.
    pub const CHROME_TARGET: u32 = 44;
    pub const TITLE_BAND: u32 = 44;
    pub const COMMAND_BAR: u32 = 44;
    /// Command button face (the hit area stays `CHROME_TARGET`).
    pub const BUTTON_FACE: u32 = 32;
    pub const TAB_PILL_HEIGHT: u32 = 32;
    pub const SIDEBAR_WIDTH: u32 = 280;
    /// Sidebar list and tree rows, and dialog list rows (D-3).
    pub const LIST_ROW: u32 = 36;
    /// Two-line list rows (recent files, search results).
    pub const LIST_ROW_TWO_LINE: u32 = 52;
    pub const DOCUMENT_HEADER: u32 = 36;
    pub const FIND_BAR: u32 = 44;
    pub const STATUS_BAR: u32 = 28;
    /// Sidebar splitter hit width: 8, as the side-by-side divider (UI-24;
    /// spec 3.7 gave 6). Invisible at rest; a 2-DIP line under the pointer.
    pub const SPLITTER_HIT: u32 = 8;
    /// Dialog push button face, hit height (D-3) and minimum width.
    pub const DIALOG_BUTTON_FACE: u32 = 32;
    pub const DIALOG_BUTTON_HIT: u32 = 36;
    pub const DIALOG_BUTTON_MIN_WIDTH: u32 = 96;
    /// The thread line width and its end-node diameter.
    pub const THREAD_WIDTH: u32 = 2;
    pub const THREAD_NODE: u32 = 5;
    /// The keyboard focus ring width.
    pub const FOCUS_RING: u32 = 2;
}

/// Motion durations. Motion runs only when Windows client-area animation is
/// on and Reading preferences "Reduce motion" is off; otherwise state changes
/// are instant. No idle or looping animation.
pub mod motion {
    use std::time::Duration;

    /// Hover fill in, pressed.
    pub const FAST: Duration = Duration::from_millis(83);
    /// Thread slide between tabs, segment slide, selection move.
    pub const NORMAL: Duration = Duration::from_millis(167);
    /// Sidebar show and hide, find bar reveal.
    pub const SLOW: Duration = Duration::from_millis(250);
    /// The animation clock period while a transition runs.
    pub const TICK: Duration = Duration::from_millis(15);
    /// Enter curve (cubic Bézier control points): decelerate.
    pub const DECELERATE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    /// Exit curve: accelerate.
    pub const ACCELERATE: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

    /// An exit (hover out, close) runs at 0.6 times its enter duration.
    #[must_use]
    pub fn exit(enter: Duration) -> Duration {
        enter * 3 / 5
    }
}
