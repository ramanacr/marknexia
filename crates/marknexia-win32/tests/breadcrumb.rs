//! The breadcrumb path model and its width planning.

use marknexia_win32::breadcrumb::{
    ELLIPSIS_LABEL, MAX_CRUMBS, ROOT_LABEL, Slot, breadcrumb, plan_slots, relative_components,
};

#[test]
fn relative_components_split_on_either_separator_and_ignore_case() {
    assert_eq!(
        relative_components(r"C:\Repo", r"c:/repo/Docs\guide.md"),
        Some(vec!["Docs".to_owned(), "guide.md".to_owned()])
    );
    assert_eq!(relative_components(r"C:\Repo", r"C:\Repo"), None);
    assert_eq!(relative_components(r"C:\Repo", r"C:\Repository\a.md"), None);
    assert_eq!(relative_components(r"C:\Repo", r"D:\Repo\a.md"), None);
}

#[test]
fn a_document_outside_the_repository_shows_only_its_name() {
    let outside = breadcrumb(Some(r"C:\Repo"), r"D:\Notes\todo.md");
    assert!(outside.crumbs.is_empty());
    assert_eq!(outside.document, "todo.md");
    let no_repository = breadcrumb(None, r"D:\Notes\todo.md");
    assert!(no_repository.crumbs.is_empty());
    assert_eq!(no_repository.document, "todo.md");
}

#[test]
fn a_document_in_the_root_has_only_the_repository_button() {
    let path = breadcrumb(Some(r"C:\Repo"), r"C:\Repo\README.md");
    assert_eq!(path.document, "README.md");
    assert_eq!(path.crumbs.len(), 1);
    assert_eq!(path.crumbs[0].label, ROOT_LABEL);
    assert_eq!(path.crumbs[0].name, "Repository (reveal in tree)");
    assert!(path.crumbs[0].folder.is_empty());
}

#[test]
fn folders_become_buttons_with_their_path() {
    let path = breadcrumb(Some(r"C:\Repo"), r"C:\Repo\docs\api\ref.md");
    let labels: Vec<&str> = path
        .crumbs
        .iter()
        .map(|crumb| crumb.label.as_str())
        .collect();
    assert_eq!(labels, [ROOT_LABEL, "docs", "api"]);
    assert_eq!(path.crumbs[1].name, "docs (reveal in tree)");
    assert_eq!(path.crumbs[1].folder, ["docs"]);
    assert_eq!(path.crumbs[2].folder, ["docs", "api"]);
}

#[test]
fn deep_paths_get_an_ellipsis_button_for_the_hidden_parents() {
    let path = breadcrumb(Some(r"C:\Repo"), r"C:\Repo\a\b\c\d\e\f\g\doc.md");
    assert_eq!(path.crumbs.len(), MAX_CRUMBS);
    assert_eq!(path.crumbs[0].label, ROOT_LABEL);
    assert_eq!(path.crumbs[1].label, ELLIPSIS_LABEL);
    // The ellipsis reveals the nearest folder without its own button.
    assert_eq!(path.crumbs[1].folder, ["a", "b"]);
    assert_eq!(
        path.crumbs[1].name,
        format!("{ELLIPSIS_LABEL} (reveal hidden parent folder in tree)")
    );
    let shown: Vec<&str> = path.crumbs[2..]
        .iter()
        .map(|crumb| crumb.label.as_str())
        .collect();
    assert_eq!(shown, ["c", "d", "e", "f", "g"]);
    assert_eq!(path.crumbs[6].folder, ["a", "b", "c", "d", "e", "f", "g"]);
    assert_eq!(path.document, "doc.md");
}

#[test]
fn exactly_five_folders_need_no_ellipsis() {
    let path = breadcrumb(Some(r"C:\Repo"), r"C:\Repo\a\b\c\d\e\doc.md");
    assert_eq!(path.crumbs.len(), 6);
    assert!(
        path.crumbs
            .iter()
            .all(|crumb| crumb.label != ELLIPSIS_LABEL)
    );
}

#[test]
fn slots_keep_natural_widths_when_they_fit() {
    let (slots, document) = plan_slots(&[80, 60], 100, 400, 4, 40, 50);
    assert_eq!(slots, [Slot { x: 4, width: 80 }, Slot { x: 84, width: 60 }]);
    assert_eq!(document, Slot { x: 144, width: 100 });
}

#[test]
fn the_document_name_shrinks_first() {
    let (slots, document) = plan_slots(&[80, 60], 300, 300, 4, 40, 50);
    assert_eq!(slots[0].width, 80);
    assert_eq!(slots[1].width, 60);
    assert_eq!(document.x, 144);
    assert_eq!(document.width, 156);
}

#[test]
fn wide_folder_buttons_shrink_after_the_document_reached_its_minimum() {
    let (slots, document) = plan_slots(&[200, 100, 40], 300, 280, 0, 40, 50);
    assert_eq!(document.width, 50);
    let total: u32 = slots.iter().map(|slot| slot.width).sum::<u32>() + document.width;
    assert!(total <= 280);
    // The widest buttons shrink to one cap; the narrow one keeps its width.
    assert_eq!(slots[2].width, 40);
    assert_eq!(slots[0].width, slots[1].width);
    assert!(slots[0].width >= 40);
}

#[test]
fn segments_that_cannot_fit_are_clipped_at_the_row_edge() {
    let (slots, document) = plan_slots(&[60, 60, 60], 80, 100, 0, 40, 50);
    // Minimum widths need 40 * 3 + 50 = 170 pixels; the row has 100.
    assert!(slots.iter().all(|slot| slot.x + slot.width <= 100));
    // The document name has no room: its width is zero, so it stays hidden.
    assert_eq!(document.width, 0);
}

#[test]
fn an_empty_row_plan_is_empty() {
    let (slots, document) = plan_slots(&[], 0, 100, 4, 40, 50);
    assert!(slots.is_empty());
    assert_eq!(document.width, 0);
}

/// UI revamp D-5 (UI-57): the Favorite and Side by side toggles take the
/// row's right end; the path plans its segments in the room left of them.
#[test]
fn the_header_toggles_take_the_right_end_and_the_path_gets_the_rest() {
    use marknexia_win32::breadcrumb::header_toggle_slots;
    let (room, [favorite, side]) = header_toggle_slots(800, 36, 8);
    assert_eq!(room, 800 - 36 * 2 - 8);
    assert_eq!(favorite, Slot { x: room, width: 36 });
    assert_eq!(
        side,
        Slot {
            x: room + 36,
            width: 36
        }
    );
    assert_eq!(side.x + side.width + 8, 800);
    // The path is planned in the room: it never reaches the toggles.
    let (crumbs, document) = plan_slots(&[300, 300], 300, room, 4, 56, 96);
    for slot in crumbs.iter().chain([&document]) {
        assert!(slot.x + slot.width <= room, "{slot:?}");
    }
    // Too narrow: no room for the path, the toggles from the left edge.
    let (room, [favorite, side]) = header_toggle_slots(50, 36, 8);
    assert_eq!(room, 0);
    assert_eq!(favorite, Slot { x: 0, width: 36 });
    assert_eq!(side, Slot { x: 36, width: 14 });
}
