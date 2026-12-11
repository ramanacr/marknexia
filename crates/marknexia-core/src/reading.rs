//! Reading preferences for the rendered document (Rust edition only, RP-1
//! to RP-8 in `compat/decisions/reading-preferences.md`): the body font,
//! the text size, the reading width, the line spacing and reduced motion.
//!
//! This module holds only the model, its limits and the stored names. The
//! renderer turns a [`ReadingPreferences`] value into CSS custom properties
//! (`marknexia_rendering::reading`), and the shell persists it in the
//! settings file (`crate::settings`).

/// The document body font. Every choice uses fonts that Windows installs,
/// so nothing is downloaded or bundled.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ReadingFont {
    /// The template font (`--font-body`: Segoe UI Variable, Segoe UI).
    #[default]
    System,
    /// A book serif: Georgia, then Cambria.
    Serif,
    /// A wide humanist sans (Verdana) with extra letter and word spacing,
    /// for readers who find dense text hard to track.
    Spaced,
}

impl ReadingFont {
    pub const ALL: [Self; 3] = [Self::System, Self::Serif, Self::Spaced];

    /// The stored name (the `ReadingFont` settings property).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Serif => "Serif",
            Self::Spaced => "Spaced",
        }
    }

    /// Reads a stored name; unknown names return `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|font| font.name() == name)
    }

    /// The label in the Preferences dialog.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Sans serif (Segoe UI)",
            Self::Serif => "Serif (Georgia)",
            Self::Spaced => "Spaced sans serif (Verdana, wider spacing)",
        }
    }
}

/// The largest line length of the document column.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ReadingWidth {
    /// About 60 characters per line.
    Narrow,
    /// About 75 characters per line.
    Medium,
    /// The template width (980 pixels).
    #[default]
    Standard,
    /// The full width of the window.
    Full,
}

impl ReadingWidth {
    pub const ALL: [Self; 4] = [Self::Narrow, Self::Medium, Self::Standard, Self::Full];

    /// The stored name (the `ReadingWidth` settings property).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Narrow => "Narrow",
            Self::Medium => "Medium",
            Self::Standard => "Standard",
            Self::Full => "Full",
        }
    }

    /// Reads a stored name; unknown names return `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|width| width.name() == name)
    }

    /// The label in the Preferences dialog.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Narrow => "Narrow (about 60 characters)",
            Self::Medium => "Medium (about 75 characters)",
            Self::Standard => "Standard",
            Self::Full => "Full window width",
        }
    }
}

/// The default text size, in percent of the template size (16 pixels).
pub const DEFAULT_TEXT_SIZE_PERCENT: u16 = 100;
pub const MIN_TEXT_SIZE_PERCENT: u16 = 75;
pub const MAX_TEXT_SIZE_PERCENT: u16 = 200;
/// The sizes that the Preferences dialog offers.
pub const TEXT_SIZE_CHOICES: [u16; 8] = [90, 100, 110, 125, 140, 160, 180, 200];

/// The default line height, in hundredths (150 is the template's 1.5).
pub const DEFAULT_LINE_SPACING: u16 = 150;
pub const MIN_LINE_SPACING: u16 = 120;
pub const MAX_LINE_SPACING: u16 = 250;
/// The line heights that the Preferences dialog offers.
pub const LINE_SPACING_CHOICES: [u16; 5] = [130, 150, 175, 200, 225];

/// How the document text is set. The default value leaves the template
/// exactly as the .NET edition writes it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReadingPreferences {
    pub font: ReadingFont,
    /// Percent of 16 pixels, [`MIN_TEXT_SIZE_PERCENT`] to
    /// [`MAX_TEXT_SIZE_PERCENT`].
    pub text_size_percent: u16,
    pub width: ReadingWidth,
    /// Line height in hundredths, [`MIN_LINE_SPACING`] to
    /// [`MAX_LINE_SPACING`].
    pub line_spacing: u16,
    /// Turn off smooth scrolling, transitions and animations in the
    /// document. The shell also turns them off when Windows "Animation
    /// effects" is off, without changing this stored value.
    pub reduce_motion: bool,
}

impl Default for ReadingPreferences {
    fn default() -> Self {
        Self {
            font: ReadingFont::System,
            text_size_percent: DEFAULT_TEXT_SIZE_PERCENT,
            width: ReadingWidth::Standard,
            line_spacing: DEFAULT_LINE_SPACING,
            reduce_motion: false,
        }
    }
}

impl ReadingPreferences {
    /// Clamps the numeric values into their ranges.
    pub fn normalize(&mut self) {
        self.text_size_percent = self
            .text_size_percent
            .clamp(MIN_TEXT_SIZE_PERCENT, MAX_TEXT_SIZE_PERCENT);
        self.line_spacing = self.line_spacing.clamp(MIN_LINE_SPACING, MAX_LINE_SPACING);
    }

    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }

    /// True when the page needs no reading style: the template's own
    /// values apply.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// These preferences with reduced motion forced on when the system
    /// asks for it (`animations_enabled` is Windows "Animation effects").
    #[must_use]
    pub fn effective(mut self, animations_enabled: bool) -> Self {
        self.reduce_motion |= !animations_enabled;
        self
    }
}

/// The label of a text size choice, for example "125%".
#[must_use]
pub fn text_size_label(percent: u16) -> String {
    if percent == DEFAULT_TEXT_SIZE_PERCENT {
        format!("{percent}% (default)")
    } else {
        format!("{percent}%")
    }
}

/// The label of a line spacing choice, for example "1.75".
#[must_use]
pub fn line_spacing_label(hundredths: u16) -> String {
    let whole = hundredths / 100;
    let fraction = hundredths % 100;
    let mut text = if fraction == 0 {
        format!("{whole}.0")
    } else if fraction.is_multiple_of(10) {
        format!("{whole}.{}", fraction / 10)
    } else {
        format!("{whole}.{fraction:02}")
    };
    if hundredths == DEFAULT_LINE_SPACING {
        text.push_str(" (default)");
    }
    text
}

/// The index of the choice nearest to `value` (the first on a tie), so a
/// stored value that is not in the list still selects a choice.
#[must_use]
pub fn nearest_choice(choices: &[u16], value: u16) -> usize {
    choices
        .iter()
        .enumerate()
        .min_by_key(|(_, choice)| choice.abs_diff(value))
        .map_or(0, |(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_template_values() {
        let preferences = ReadingPreferences::default();
        assert!(preferences.is_default());
        assert_eq!(preferences.font, ReadingFont::System);
        assert_eq!(preferences.text_size_percent, 100);
        assert_eq!(preferences.width, ReadingWidth::Standard);
        assert_eq!(preferences.line_spacing, 150);
        assert!(!preferences.reduce_motion);
    }

    #[test]
    fn names_round_trip_and_unknown_names_are_rejected() {
        for font in ReadingFont::ALL {
            assert_eq!(ReadingFont::from_name(font.name()), Some(font));
        }
        for width in ReadingWidth::ALL {
            assert_eq!(ReadingWidth::from_name(width.name()), Some(width));
        }
        assert_eq!(ReadingFont::from_name("serif"), None);
        assert_eq!(ReadingWidth::from_name(""), None);
    }

    #[test]
    fn normalize_clamps_into_the_ranges() {
        let preferences = ReadingPreferences {
            text_size_percent: 5,
            line_spacing: 900,
            ..ReadingPreferences::default()
        }
        .normalized();
        assert_eq!(preferences.text_size_percent, MIN_TEXT_SIZE_PERCENT);
        assert_eq!(preferences.line_spacing, MAX_LINE_SPACING);
        for choice in TEXT_SIZE_CHOICES {
            assert!((MIN_TEXT_SIZE_PERCENT..=MAX_TEXT_SIZE_PERCENT).contains(&choice));
        }
        for choice in LINE_SPACING_CHOICES {
            assert!((MIN_LINE_SPACING..=MAX_LINE_SPACING).contains(&choice));
        }
        assert!(TEXT_SIZE_CHOICES.contains(&DEFAULT_TEXT_SIZE_PERCENT));
        assert!(LINE_SPACING_CHOICES.contains(&DEFAULT_LINE_SPACING));
    }

    #[test]
    fn the_system_animation_setting_forces_reduced_motion() {
        let preferences = ReadingPreferences::default();
        assert!(!preferences.effective(true).reduce_motion);
        assert!(preferences.effective(false).reduce_motion);
        let chosen = ReadingPreferences {
            reduce_motion: true,
            ..preferences
        };
        assert!(chosen.effective(true).reduce_motion);
    }

    #[test]
    fn labels_and_nearest_choices() {
        assert_eq!(text_size_label(100), "100% (default)");
        assert_eq!(text_size_label(125), "125%");
        assert_eq!(line_spacing_label(150), "1.5 (default)");
        assert_eq!(line_spacing_label(175), "1.75");
        assert_eq!(line_spacing_label(200), "2.0");
        assert_eq!(nearest_choice(&TEXT_SIZE_CHOICES, 100), 1);
        assert_eq!(nearest_choice(&TEXT_SIZE_CHOICES, 130), 3);
        assert_eq!(nearest_choice(&TEXT_SIZE_CHOICES, 75), 0);
        assert_eq!(nearest_choice(&LINE_SPACING_CHOICES, 250), 4);
        assert_eq!(nearest_choice(&[], 1), 0);
    }
}
