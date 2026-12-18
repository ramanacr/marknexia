//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the parts of the editor that do
//! not need a window. `window::editing` owns the edit control, the menu
//! items and the dialogs.

use std::path::Path;

use marknexia_core::reading::{ReadingFont, ReadingPreferences};

use crate::layout::{Dip, PixelRect};

/// Below this document area width the source pane goes above the preview
/// instead of beside it.
pub const SIDE_BY_SIDE_MIN_WIDTH: Dip = Dip(560);
/// The gap between the source pane and the preview.
pub const PANE_GAP: Dip = Dip(4);
/// The quiet time after the last change before the preview renders again
/// (EDIT-7). F5 renders at once.
pub const PREVIEW_DELAY_MS: u32 = 700;
/// The accessible name of the source pane (EDIT-2).
pub const SOURCE_PANE_NAME: &str = "Markdown source";
/// The body text size of a document at 100 % (the template's 16 px).
const BODY_TEXT_PX: u32 = 16;

/// Where the source pane and the preview go in the document area.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EditorLayout {
    pub source: PixelRect,
    pub preview: PixelRect,
}

/// Splits the document area `area`: the source on the left half and the
/// preview on the right, or the source above the preview when the area is
/// narrower than [`SIDE_BY_SIDE_MIN_WIDTH`].
#[must_use]
pub fn split_document_area(area: PixelRect, dpi: u32) -> EditorLayout {
    let gap = PANE_GAP.to_pixels(dpi);
    if area.width >= SIDE_BY_SIDE_MIN_WIDTH.to_pixels(dpi) {
        let source_width = area.width.saturating_sub(gap) / 2;
        let preview_x = area.x + source_width + gap;
        EditorLayout {
            source: PixelRect {
                width: source_width,
                ..area
            },
            preview: PixelRect {
                x: preview_x,
                width: area.right().saturating_sub(preview_x),
                ..area
            },
        }
    } else {
        let source_height = area.height.saturating_sub(gap) / 2;
        let preview_y = area.y + source_height + gap;
        EditorLayout {
            source: PixelRect {
                height: source_height,
                ..area
            },
            preview: PixelRect {
                y: preview_y,
                height: area.bottom().saturating_sub(preview_y),
                ..area
            },
        }
    }
}

/// The Windows font family of the source pane: the reading font (EDIT-2).
#[must_use]
pub fn source_font_face(font: ReadingFont) -> &'static str {
    match font {
        ReadingFont::System => "Segoe UI",
        ReadingFont::Serif => "Georgia",
        ReadingFont::Spaced => "Verdana",
    }
}

/// The source pane's text height in DIPs: the document body size scaled by
/// the reading text size.
#[must_use]
pub fn source_font_dips(reading: &ReadingPreferences) -> u32 {
    (BODY_TEXT_PX * u32::from(reading.text_size_percent)).div_ceil(100)
}

/// The tab header of a document with unsaved changes (EDIT-5): the name,
/// then a bullet, so the mark reads after the name.
#[must_use]
pub fn dirty_tab_title(title: &str) -> String {
    format!("{title} \u{2022}")
}

/// The name of `path` for messages.
#[must_use]
pub fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub const EDITING_OFF_NOTICE: &str = "Editing is off. To edit documents, set EnableEditing to true in settings.json and start Marknexia again.";
pub const NO_DOCUMENT_NOTICE: &str = "Open a Markdown file first.";
pub const NAVIGATION_BLOCKED_NOTICE: &str =
    "Save or close the editor before this tab shows another document.";

/// The reason a command was refused, for the diagnostics bar.
#[must_use]
pub fn refused_notice(action: &str, reason: &dyn std::fmt::Display) -> String {
    format!("The document was not {action}: {reason}.")
}

/// The diagnostics bar text for a file that the editor cannot open
/// (EDIT-11): the file stays read-only.
#[must_use]
pub fn read_only_notice(name: &str, reason: &dyn std::fmt::Display) -> String {
    format!("{name} stays read-only: {reason}.")
}

#[must_use]
pub fn saved_notice(name: &str) -> String {
    format!("{name} was saved.")
}

#[must_use]
pub fn created_notice(name: &str) -> String {
    format!("{name} was created.")
}

#[must_use]
pub fn renamed_notice(old: &str, new: &str) -> String {
    format!("{old} was renamed to {new}.")
}

/// The question before unsaved changes are closed (EDIT-3).
#[must_use]
pub fn unsaved_question(name: &str) -> String {
    format!("{name} has changes that are not saved.\n\nSave the changes before you close it?")
}

/// The question when the file changed on disk after the editor read it
/// (EDIT-4).
#[must_use]
pub fn conflict_question(name: &str) -> String {
    format!(
        "{name} was changed by another program after you started to edit it.\n\nReplace the file on disk with the text in the editor?"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_area_splits_side_by_side() {
        let area = PixelRect {
            x: 300,
            y: 80,
            width: 1000,
            height: 600,
        };
        let split = split_document_area(area, 96);
        assert_eq!(split.source.x, 300);
        assert_eq!(split.source.width, 498);
        assert_eq!(split.preview.x, 802);
        assert_eq!(split.preview.right(), area.right());
        assert_eq!(split.source.height, 600);
        assert_eq!(split.preview.height, 600);
        assert!(split.source.right() < split.preview.x);
    }

    #[test]
    fn a_narrow_area_stacks_and_dpi_scales_the_threshold() {
        let area = PixelRect {
            x: 0,
            y: 50,
            width: 700,
            height: 400,
        };
        // 700 pixels at 192 DPI are 350 DIPs: stacked.
        let split = split_document_area(area, 192);
        assert_eq!(split.source.width, 700);
        assert_eq!(split.source.y, 50);
        assert_eq!(split.source.height, 196);
        assert_eq!(split.preview.y, 254);
        assert_eq!(split.preview.bottom(), area.bottom());
        // At 96 DPI the same area is wide enough.
        assert_eq!(split_document_area(area, 96).source.height, 400);
        // An empty area stays empty.
        let empty = split_document_area(PixelRect::default(), 96);
        assert_eq!(empty.source.width, 0);
        assert_eq!(empty.preview.height, 0);
    }

    #[test]
    fn the_source_pane_uses_the_reading_font() {
        assert_eq!(source_font_face(ReadingFont::System), "Segoe UI");
        assert_eq!(source_font_face(ReadingFont::Serif), "Georgia");
        assert_eq!(source_font_face(ReadingFont::Spaced), "Verdana");
        let mut reading = ReadingPreferences {
            text_size_percent: 100,
            ..ReadingPreferences::default()
        };
        assert_eq!(source_font_dips(&reading), 16);
        reading.text_size_percent = 125;
        assert_eq!(source_font_dips(&reading), 20);
        assert_eq!(SOURCE_PANE_NAME, "Markdown source");
    }

    #[test]
    fn the_messages_name_the_document() {
        assert_eq!(dirty_tab_title("Guide.md"), "Guide.md \u{2022}");
        assert_eq!(display_name(Path::new(r"C:\docs\Guide.md")), "Guide.md");
        assert!(unsaved_question("a.md").starts_with("a.md has changes"));
        assert!(conflict_question("a.md").starts_with("a.md"));
        assert_eq!(
            refused_notice("saved", &"the file is read-only"),
            "The document was not saved: the file is read-only."
        );
        assert!(read_only_notice("big.md", &"too large").contains("read-only"));
    }
}
