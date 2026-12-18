//! The breadcrumb path above the document: pure model and width planning.
//!
//! A document inside the open repository shows
//! `Repository › folder › subfolder › document`. Every folder segment is a
//! button that reveals the folder in the repository tree. A document outside
//! the repository, or without one, shows only its file name. Decision
//! record: `compat/decisions/sidebar-filter-breadcrumb.md`.

/// The most folder buttons the row has: the repository root, an ellipsis
/// button for hidden parent folders, and the last five folders.
pub const MAX_CRUMBS: usize = 7;
/// The label of the first segment.
pub const ROOT_LABEL: &str = "Repository";
/// The label of the segment that stands for hidden parent folders.
pub const ELLIPSIS_LABEL: &str = "\u{2026}";
/// The most folders shown by name; more than this many get an ellipsis.
const MAX_FOLDERS: usize = MAX_CRUMBS - 2;

/// One folder button.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Crumb {
    /// The visible text.
    pub label: String,
    /// The accessible name: the label and what the button does.
    pub name: String,
    /// The folder as names below the repository root; empty for the root.
    pub folder: Vec<String>,
}

/// The path row for one document.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Breadcrumb {
    /// Folder buttons from the repository root down. Empty for a document
    /// outside the repository.
    pub crumbs: Vec<Crumb>,
    /// The document's file name.
    pub document: String,
    /// The root the folders are below (the library folder, or the open
    /// repository). Empty when `crumbs` is empty.
    pub root: String,
}

/// The names of the folders and the file of `path` below `root`, or `None`
/// when `path` is not inside `root`. Both use `\` or `/` as separators; the
/// match ignores ASCII case like the repository sandbox. The last item is
/// the file name.
#[must_use]
pub fn relative_components(root: &str, path: &str) -> Option<Vec<String>> {
    let root: Vec<&str> = split(root).collect();
    let path: Vec<&str> = split(path).collect();
    if root.is_empty() || path.len() <= root.len() {
        return None;
    }
    root.iter()
        .zip(&path)
        .all(|(left, right)| left.eq_ignore_ascii_case(right))
        .then(|| {
            path[root.len()..]
                .iter()
                .map(|part| (*part).to_owned())
                .collect()
        })
}

fn split(path: &str) -> impl Iterator<Item = &str> {
    path.split(['\\', '/']).filter(|part| !part.is_empty())
}

fn crumb(label: &str, folder: Vec<String>, what: &str) -> Crumb {
    Crumb {
        label: label.to_owned(),
        name: format!("{label} ({what})"),
        folder,
    }
}

/// The path row for `document` when `root` is the open repository.
#[must_use]
pub fn breadcrumb(root: Option<&str>, document: &str) -> Breadcrumb {
    breadcrumb_labelled(root, document, ROOT_LABEL)
}

/// Like [`breadcrumb`], with `root_label` on the first segment. The library
/// uses the library folder's name, so the row shows which folder holds the
/// document.
#[must_use]
pub fn breadcrumb_labelled(root: Option<&str>, document: &str, root_label: &str) -> Breadcrumb {
    let file_name = split(document).last().unwrap_or(document).to_owned();
    let Some(parts) = root.and_then(|root| relative_components(root, document)) else {
        return Breadcrumb {
            crumbs: Vec::new(),
            document: file_name,
            root: String::new(),
        };
    };
    let folders = &parts[..parts.len() - 1];
    let mut crumbs = vec![crumb(root_label, Vec::new(), "reveal in tree")];
    let first_shown = folders.len().saturating_sub(MAX_FOLDERS);
    if first_shown > 0 {
        // The ellipsis reveals the nearest folder that has no button.
        crumbs.push(crumb(
            ELLIPSIS_LABEL,
            folders[..first_shown].to_vec(),
            "reveal hidden parent folder in tree",
        ));
    }
    for end in first_shown + 1..=folders.len() {
        crumbs.push(crumb(
            &folders[end - 1],
            folders[..end].to_vec(),
            "reveal in tree",
        ));
    }
    Breadcrumb {
        crumbs,
        document: file_name,
        root: root.unwrap_or_default().to_owned(),
    }
}

/// Where one segment goes inside the row, in pixels from the row's left
/// edge. A zero width means the segment does not fit and stays hidden.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slot {
    pub x: u32,
    pub width: u32,
}

/// The widths of the folder buttons and the document name in a row
/// `available` pixels wide.
///
/// Segments keep their natural widths while they fit. Otherwise the document
/// name shrinks first, to `min_document`, then the widest folder buttons
/// shrink to a common width, down to `min_crumb`. When even the minimum
/// widths do not fit, the last segments are cut off at the row's edge.
/// `inset` is the space before the first segment.
#[must_use]
pub fn plan_slots(
    natural: &[u32],
    document: u32,
    available: u32,
    inset: u32,
    min_crumb: u32,
    min_document: u32,
) -> (Vec<Slot>, Slot) {
    let room = available.saturating_sub(inset);
    let crumbs_total: u32 = natural
        .iter()
        .fold(0, |sum, width| sum.saturating_add(*width));
    let mut document_width = document;
    if crumbs_total.saturating_add(document_width) > room {
        // The document name shrinks first.
        let spare = room.saturating_sub(crumbs_total);
        document_width = document.min(spare.max(min_document));
    }
    let crumb_room = room.saturating_sub(document_width);
    let widths = shrink_to_fit(natural, crumb_room, min_crumb);
    let mut x = inset;
    let mut place = |width: u32| {
        let slot = Slot {
            x,
            width: width.min(available.saturating_sub(x)),
        };
        x = x.saturating_add(width);
        slot
    };
    let crumbs = widths.into_iter().map(&mut place).collect();
    let document = place(document_width);
    (crumbs, document)
}

/// The header toggles at the right end of the row (UI revamp D-5, UI-57):
/// "Favorite document" and "Side by side", each a `hit`-pixel target, with
/// `end_gap` pixels after the last one. Returns the room left for the path
/// (pass it to [`plan_slots`] as `available`) and the two slots, in pixels
/// from the row's left edge. In a row too narrow for both, the path gets no
/// room and the toggles keep theirs from the left edge on.
#[must_use]
pub fn header_toggle_slots(row_width: u32, hit: u32, end_gap: u32) -> (u32, [Slot; 2]) {
    let needed = hit.saturating_mul(2).saturating_add(end_gap);
    let first = row_width.saturating_sub(needed);
    let slot = |x: u32| Slot {
        x,
        width: hit.min(row_width.saturating_sub(x)),
    };
    (first, [slot(first), slot(first.saturating_add(hit))])
}

/// Shrinks the widest widths to one common cap until the sum is at most
/// `room`, but never below `minimum` (or below the width itself, if that is
/// smaller than `minimum`).
fn shrink_to_fit(natural: &[u32], room: u32, minimum: u32) -> Vec<u32> {
    let total: u32 = natural
        .iter()
        .fold(0, |sum, width| sum.saturating_add(*width));
    if total <= room {
        return natural.to_vec();
    }
    // The largest cap whose capped sum fits; at least `minimum`.
    let (mut low, mut high) = (minimum, natural.iter().copied().max().unwrap_or(0));
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        let sum: u32 = natural
            .iter()
            .fold(0, |sum, width| sum.saturating_add((*width).min(middle)));
        if sum <= room {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    natural.iter().map(|width| (*width).min(low)).collect()
}
