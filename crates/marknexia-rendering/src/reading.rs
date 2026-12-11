//! The reading style of a page (Rust edition only, RP-2 to RP-6 in
//! `compat/decisions/reading-preferences.md`).
//!
//! The bundled stylesheet reads the body font, size, line height, spacing
//! and column width from `--marknexia-reading-*` custom properties, with the
//! .NET values as fallbacks. This module writes the declarations for a
//! [`ReadingPreferences`] value: nothing for the defaults, so a default page
//! is byte-identical to the .NET template. The same text goes into the page
//! template (a `<style id="marknexia-reading">` element) and, through
//! [`reading_style_script`], into an open page, so a change applies without
//! a reload.
//!
//! Every value comes from a closed set of font stacks or from clamped
//! integers, so no settings text reaches the CSS or the script.

use std::fmt::Write as _;

use marknexia_core::reading::{
    DEFAULT_LINE_SPACING, DEFAULT_TEXT_SIZE_PERCENT, ReadingFont, ReadingPreferences, ReadingWidth,
};

/// The `id` of the page's reading style element.
pub const READING_STYLE_ID: &str = "marknexia-reading";

/// The template body size in pixels (`github-markdown.css`).
const BASE_FONT_PIXELS: u32 = 16;

/// Installed Windows fonts only; nothing is downloaded (`font-src 'none'`).
fn font_stack(font: ReadingFont) -> Option<&'static str> {
    match font {
        ReadingFont::System => None,
        ReadingFont::Serif => Some("Georgia, Cambria, \"Times New Roman\", serif"),
        ReadingFont::Spaced => Some("Verdana, \"Segoe UI\", Tahoma, sans-serif"),
    }
}

fn width_value(width: ReadingWidth) -> Option<&'static str> {
    match width {
        ReadingWidth::Narrow => Some("60ch"),
        ReadingWidth::Medium => Some("75ch"),
        ReadingWidth::Standard => None,
        ReadingWidth::Full => Some("none"),
    }
}

/// `value / 100` without trailing zeros: 175 is `1.75`, 130 is `1.3`, 200
/// is `2`.
fn hundredths(value: u32) -> String {
    let whole = value / 100;
    let fraction = value % 100;
    if fraction == 0 {
        whole.to_string()
    } else if fraction.is_multiple_of(10) {
        format!("{whole}.{}", fraction / 10)
    } else {
        format!("{whole}.{fraction:02}")
    }
}

/// The custom property declarations for `preferences`, in a fixed order.
/// Empty for the defaults (other than reduced motion, which has no
/// property of its own).
#[must_use]
pub fn reading_variables(preferences: &ReadingPreferences) -> Vec<(&'static str, String)> {
    let preferences = preferences.normalized();
    let mut variables = Vec::new();
    if let Some(stack) = font_stack(preferences.font) {
        variables.push(("--marknexia-reading-font", stack.to_owned()));
    }
    if preferences.font == ReadingFont::Spaced {
        variables.push(("--marknexia-reading-letter-spacing", "0.04em".to_owned()));
        variables.push(("--marknexia-reading-word-spacing", "0.16em".to_owned()));
    }
    if preferences.text_size_percent != DEFAULT_TEXT_SIZE_PERCENT {
        let pixels = BASE_FONT_PIXELS * u32::from(preferences.text_size_percent);
        variables.push((
            "--marknexia-reading-size",
            format!("{}px", hundredths(pixels)),
        ));
    }
    if preferences.line_spacing != DEFAULT_LINE_SPACING {
        variables.push((
            "--marknexia-reading-line-height",
            hundredths(u32::from(preferences.line_spacing)),
        ));
    }
    if let Some(width) = width_value(preferences.width) {
        variables.push(("--marknexia-reading-width", width.to_owned()));
    }
    if preferences.reduce_motion {
        // Read by the bridge before a smooth scroll.
        variables.push(("--marknexia-reduce-motion", "1".to_owned()));
    }
    variables
}

/// Stops transitions, animations and smooth scrolling in the document.
const REDUCED_MOTION_CSS: &str = "html {\n  scroll-behavior: auto !important;\n}\n*, *::before, *::after {\n  animation-duration: 0s !important;\n  animation-iteration-count: 1 !important;\n  transition-duration: 0s !important;\n  transition-delay: 0s !important;\n  scroll-behavior: auto !important;\n}\n";

/// The reading style sheet for `preferences`; empty for the defaults.
#[must_use]
pub fn reading_css(preferences: &ReadingPreferences) -> String {
    let variables = reading_variables(preferences);
    if variables.is_empty() {
        return String::new();
    }
    let mut css = String::from(":root {\n");
    for (name, value) in &variables {
        let _ = writeln!(css, "  {name}: {value};");
    }
    css.push_str("}\n");
    if preferences.reduce_motion {
        css.push_str(REDUCED_MOTION_CSS);
    }
    css
}

/// A script for WebView2 `ExecuteScript` that puts [`reading_css`] into the
/// open page: it fills the page's reading style element, or adds one to
/// the head. The page CSP allows inline styles (`style-src
/// 'unsafe-inline'`); the script itself runs as host script, outside the
/// page's script policy, like the shell's scroll scripts.
#[must_use]
pub fn reading_style_script(preferences: &ReadingPreferences) -> String {
    // A JSON string is a valid JavaScript string literal; `<` is escaped too
    // so the text can never close an element.
    let css = reading_css(preferences);
    let mut literal = String::with_capacity(css.len() + 2);
    literal.push('"');
    for character in css.chars() {
        match character {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '<' => literal.push_str("\\u003c"),
            other => literal.push(other),
        }
    }
    literal.push('"');
    format!(
        "(() => {{ let s = document.getElementById('{READING_STYLE_ID}'); if (!s) {{ s = document.createElement('style'); s.id = '{READING_STYLE_ID}'; (document.head || document.documentElement).appendChild(s); }} s.textContent = {literal}; }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_write_nothing() {
        let preferences = ReadingPreferences::default();
        assert!(reading_variables(&preferences).is_empty());
        assert_eq!(reading_css(&preferences), "");
        assert!(reading_style_script(&preferences).contains("s.textContent = \"\";"));
    }

    #[test]
    fn every_choice_maps_to_a_declaration() {
        let preferences = ReadingPreferences {
            font: ReadingFont::Serif,
            text_size_percent: 125,
            width: ReadingWidth::Narrow,
            line_spacing: 175,
            reduce_motion: false,
        };
        assert_eq!(
            reading_css(&preferences),
            ":root {\n  --marknexia-reading-font: Georgia, Cambria, \"Times New Roman\", serif;\n  --marknexia-reading-size: 20px;\n  --marknexia-reading-line-height: 1.75;\n  --marknexia-reading-width: 60ch;\n}\n"
        );
        let spaced = ReadingPreferences {
            font: ReadingFont::Spaced,
            text_size_percent: 110,
            width: ReadingWidth::Full,
            line_spacing: 130,
            reduce_motion: true,
        };
        let variables = reading_variables(&spaced);
        let names: Vec<_> = variables.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "--marknexia-reading-font",
                "--marknexia-reading-letter-spacing",
                "--marknexia-reading-word-spacing",
                "--marknexia-reading-size",
                "--marknexia-reading-line-height",
                "--marknexia-reading-width",
                "--marknexia-reduce-motion",
            ]
        );
        assert_eq!(variables[3].1, "17.6px");
        assert_eq!(variables[4].1, "1.3");
        assert_eq!(variables[5].1, "none");
        let css = reading_css(&spaced);
        assert!(css.contains("transition-duration: 0s !important;"));
        assert!(css.contains("scroll-behavior: auto !important;"));
        let medium = ReadingPreferences {
            width: ReadingWidth::Medium,
            text_size_percent: 90,
            line_spacing: 200,
            ..ReadingPreferences::default()
        };
        assert_eq!(
            reading_variables(&medium),
            [
                ("--marknexia-reading-size", "14.4px".to_owned()),
                ("--marknexia-reading-line-height", "2".to_owned()),
                ("--marknexia-reading-width", "75ch".to_owned()),
            ]
        );
    }

    #[test]
    fn values_outside_the_ranges_are_clamped() {
        let preferences = ReadingPreferences {
            text_size_percent: 1000,
            line_spacing: 1,
            ..ReadingPreferences::default()
        };
        let variables = reading_variables(&preferences);
        assert_eq!(
            variables[0],
            ("--marknexia-reading-size", "32px".to_owned())
        );
        assert_eq!(
            variables[1],
            ("--marknexia-reading-line-height", "1.2".to_owned())
        );
    }

    #[test]
    fn the_script_embeds_the_css_as_a_safe_literal() {
        let preferences = ReadingPreferences {
            font: ReadingFont::Serif,
            reduce_motion: true,
            ..ReadingPreferences::default()
        };
        let script = reading_style_script(&preferences);
        assert!(
            script.starts_with("(() => { let s = document.getElementById('marknexia-reading');")
        );
        assert!(script.contains("\\\"Times New Roman\\\""));
        assert!(!script.contains('\n'));
        assert!(!script.contains('<'));
        // The literal is the CSS, as JSON reads it.
        let start = script.find("s.textContent = ").unwrap() + "s.textContent = ".len();
        let end = script.rfind("; })();").unwrap();
        let decoded: String = serde_json_like_decode(&script[start..end]);
        assert_eq!(decoded, reading_css(&preferences));
    }

    /// Decodes the escapes that `reading_style_script` writes.
    fn serde_json_like_decode(literal: &str) -> String {
        let inner = &literal[1..literal.len() - 1];
        inner
            .replace("\\u003c", "<")
            .replace("\\n", "\n")
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    }
}
