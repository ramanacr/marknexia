//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the parts of the editor that do
//! not need a window. `window::chrome::editing` owns the edit control, the
//! dialogs and the Recycle Bin.

use std::path::Path;

use crate::layout::{Dip, PixelRect};

/// Below this document area width the source pane goes above the preview
/// instead of beside it.
pub const SIDE_BY_SIDE_MIN_WIDTH: Dip = Dip(560);
/// The gap between the source pane and the preview.
pub const PANE_GAP: Dip = Dip(4);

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

/// What the File menu can offer now.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EditingMenu {
    pub edit: bool,
    pub save: bool,
    pub new: bool,
    pub rename: bool,
    pub delete: bool,
}

/// The File menu items: all grayed while editing is off (EDIT-1). With it
/// on, Edit, Rename and Delete need an active document inside a library
/// folder; New needs a library folder; Save needs an open source pane.
#[must_use]
pub fn editing_menu(
    enabled: bool,
    active_in_library: bool,
    has_library: bool,
    editor_open: bool,
) -> EditingMenu {
    if !enabled {
        return EditingMenu::default();
    }
    EditingMenu {
        edit: active_in_library || editor_open,
        save: editor_open,
        new: has_library,
        rename: active_in_library,
        delete: active_in_library,
    }
}

/// The text of the Edit item: it closes the source pane when it is open.
#[must_use]
pub fn edit_item_text(editor_open: bool) -> &'static str {
    if editor_open {
        "Close &editor\tCtrl+E"
    } else {
        "&Edit document\tCtrl+E"
    }
}

/// The accessible name of the source pane.
#[must_use]
pub fn source_pane_name(path: &Path) -> String {
    format!(
        "Markdown source of {}",
        path.file_name()
            .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
    )
}

pub const EDITING_OFF_NOTICE: &str =
    "Editing is off. To change documents, turn on Settings > Allow editing.";
pub const EDITING_ON_NOTICE: &str =
    "Editing is on. The File menu can now edit, create, rename and delete documents in your library folders.";
pub const EDITING_TURNED_OFF_NOTICE: &str = "Editing is off. Marknexia is read-only again.";
pub const NO_DOCUMENT_NOTICE: &str = "Open a document first.";
pub const NO_LIBRARY_NOTICE: &str =
    "Add a library folder or open a repository first (File > Library folders > Add folder).";
pub const NOTHING_TO_SAVE_NOTICE: &str = "No document is open in the editor.";

/// The reason a command was refused, for the diagnostics bar.
#[must_use]
pub fn refused_notice(action: &str, reason: &dyn std::fmt::Display) -> String {
    format!("The document was not {action}: {reason}.")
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

#[must_use]
pub fn recycled_notice(name: &str) -> String {
    format!("{name} was moved to the Recycle Bin.")
}

/// The question before a delete (EDIT-5).
#[must_use]
pub fn delete_question(name: &str, unsaved: bool) -> String {
    let mut text = format!(
        "Move {name} to the Recycle Bin?\n\nYou can restore it from the Recycle Bin. Marknexia never deletes a file permanently."
    );
    if unsaved {
        text.push_str("\n\nThe changes in the editor that are not saved will be lost.");
    }
    text
}

/// The question before unsaved changes are closed (EDIT-3).
#[must_use]
pub fn unsaved_question(name: &str) -> String {
    format!("{name} has changes that are not saved. Save them now?")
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
    fn nothing_is_offered_while_editing_is_off() {
        for active in [false, true] {
            for library in [false, true] {
                for open in [false, true] {
                    assert_eq!(
                        editing_menu(false, active, library, open),
                        EditingMenu::default()
                    );
                }
            }
        }
        assert_eq!(
            editing_menu(true, true, true, false),
            EditingMenu {
                edit: true,
                save: false,
                new: true,
                rename: true,
                delete: true,
            }
        );
        assert_eq!(
            editing_menu(true, false, false, true),
            EditingMenu {
                edit: true,
                save: true,
                new: false,
                rename: false,
                delete: false,
            }
        );
        assert_eq!(edit_item_text(true), "Close &editor\tCtrl+E");
    }

    #[test]
    fn the_messages_name_the_document() {
        assert_eq!(
            source_pane_name(Path::new(r"C:\docs\Guide.md")),
            "Markdown source of Guide.md"
        );
        assert!(delete_question("a.md", true).contains("not saved"));
        assert!(!delete_question("a.md", false).contains("not saved"));
        assert!(delete_question("a.md", false).contains("Recycle Bin"));
        assert!(conflict_question("a.md").starts_with("a.md"));
        assert_eq!(
            refused_notice("saved", &"the file is read-only"),
            "The document was not saved: the file is read-only."
        );
    }
}
