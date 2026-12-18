//! File > Collections (Rust edition only, COL-5 in
//! `compat/decisions/library-and-home.md`): one dialog that lists the recent
//! documents, the favorites, the section bookmarks, the reading progress and
//! the search history.
//!
//! A system dialog box from an in-memory template, like Reading
//! preferences: native keyboard handling (Tab and Shift+Tab through every
//! control, access keys, Enter for Open, Esc for Close), UI Automation names
//! from the label before each control and from the button texts, system
//! colors (high contrast included) and the system focus rectangle from the
//! start. The caller holds no `AppState` borrow: the dialog runs a nested
//! modal loop. It only edits the copy of the lists it was given; the caller
//! applies the removals and opens the chosen item after it closes.

use std::path::PathBuf;

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::EnableWindow,
        WindowsAndMessaging::{
            EndDialog, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW, SendMessageW,
            SetWindowLongPtrW, SetWindowTextW, WM_COMMAND, WM_HELP, WM_INITDIALOG,
        },
    },
};
use windows::core::HSTRING;

use super::dialogs::{
    BUTTON, BUTTON_HEIGHT, CLASS_BUTTON, CLASS_STATIC, DEFAULT_BUTTON, ID_HELP, Template, WS_CHILD,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL, request_help,
};
use crate::help::HelpContext;

pub(super) const LIBRARY_TITLE: &str = "Collections";

/// Control ids; the AutomationId of a dialog control is its id.
const ID_OPEN: u16 = 1;
const ID_CLOSE: u16 = 2;
pub(super) const ID_SECTION: u16 = 401;
pub(super) const ID_LIST_NAME: u16 = 402;
pub(super) const ID_ITEMS: u16 = 403;
pub(super) const ID_STATUS: u16 = 404;
pub(super) const ID_REMOVE: u16 = 405;

const CBS_DROPDOWNLIST: u32 = 0x3;
const WS_BORDER: u32 = 0x0080_0000;
const LBS_NOTIFY: u32 = 0x1;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const SS_NOPREFIX: u32 = 0x80;
const CLASS_LISTBOX: u16 = 0x0083;
const CLASS_COMBOBOX: u16 = 0x0085;
/// A label keeps its `&` access key: Alt plus the key moves the focus to
/// the control after it.
const LABEL: u32 = WS_CHILD | WS_VISIBLE;
/// Text from the lists: `&` is shown, never an access key.
const TEXT: u32 = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
const COMBO: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST;
const LIST: u32 =
    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT;

const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const CBN_SELCHANGE: usize = 1;
const LB_ADDSTRING: u32 = 0x0180;
const LB_RESETCONTENT: u32 = 0x0184;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETCURSEL: u32 = 0x0188;
const LB_SETITEMHEIGHT: u32 = 0x01A0;
const LBN_DBLCLK: usize = 2;
const LBN_SELCHANGE: usize = 1;
const WM_CHANGEUISTATE: u32 = 0x0127;
/// Moves the dialog focus to the control in wParam (lParam 1).
const WM_NEXTDLGCTL: u32 = 0x0028;
const UIS_CLEAR: usize = 2;
const UISF_HIDEFOCUS: usize = 1;
const UISF_HIDEACCEL: usize = 2;

/// The lists, in the order of the "Show" list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Section {
    Recent,
    Favorites,
    Bookmarks,
    Progress,
    Searches,
}

impl Section {
    pub(super) const ALL: [Self; 5] = [
        Self::Recent,
        Self::Favorites,
        Self::Bookmarks,
        Self::Progress,
        Self::Searches,
    ];

    /// The "Show" list text; also the accessible name of the item list.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent documents",
            Self::Favorites => "Favorites",
            Self::Bookmarks => "Section bookmarks",
            Self::Progress => "Reading progress",
            Self::Searches => "Search history",
        }
    }

    /// The status line of an empty list: what fills it.
    pub(super) fn empty_text(self) -> &'static str {
        match self {
            Self::Recent => "No documents yet. The documents you open appear here.",
            Self::Favorites => "No favorites yet. Press Ctrl+D in a document to add it.",
            Self::Bookmarks => {
                "No bookmarks yet. Press Ctrl+Shift+D in a document to bookmark its current section."
            }
            Self::Progress => "No reading progress yet. It is saved as you scroll a document.",
            Self::Searches => "No searches yet.",
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|section| *section == self)
            .unwrap_or(0)
    }
}

/// What a row opens or names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Target {
    Document(PathBuf),
    Bookmark { path: PathBuf, anchor: String },
    Search(String),
}

impl Target {
    /// A search query has nothing to open (batch 3 runs it).
    pub(super) fn opens(&self) -> bool {
        !matches!(self, Self::Search(_))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Row {
    pub(super) text: String,
    pub(super) target: Target,
}

/// The dialog's data: the lists in, the removals and the choice out.
#[derive(Debug)]
pub(super) struct LibraryData {
    /// One list per [`Section::ALL`] entry.
    pub(super) rows: [Vec<Row>; 5],
    pub(super) section: Section,
    /// Every row the reader removed, with its list.
    pub(super) removed: Vec<(Section, Target)>,
    /// The row to open after the dialog closes.
    pub(super) chosen: Option<Target>,
}

impl LibraryData {
    pub(super) fn new(rows: [Vec<Row>; 5], section: Section) -> Self {
        Self {
            rows,
            section,
            removed: Vec::new(),
            chosen: None,
        }
    }

    fn current(&self) -> &[Row] {
        &self.rows[self.section.index()]
    }

    /// The status line for the current list.
    pub(super) fn status(&self) -> String {
        match self.current().len() {
            0 => self.section.empty_text().to_owned(),
            1 => "1 item".to_owned(),
            count => format!("{count} items"),
        }
    }

    /// Removes row `index` of the current list. Recent documents and
    /// reading progress come from the same records: a document removed from
    /// one leaves the other too. Returns whether a row was removed.
    pub(super) fn remove(&mut self, index: usize) -> bool {
        let section = self.section;
        let list = &mut self.rows[section.index()];
        if index >= list.len() {
            return false;
        }
        let row = list.remove(index);
        if matches!(section, Section::Recent | Section::Progress) {
            for other in [Section::Recent, Section::Progress] {
                self.rows[other.index()].retain(|kept| kept.target != row.target);
            }
        }
        self.removed.push((section, row.target));
        true
    }
}

/// Shows the dialog on `data`. Returns `false` when it could not be shown.
pub(super) fn show(owner: HWND, data: &mut LibraryData) -> bool {
    // Dialog units.
    let mut template = Template::new(LIBRARY_TITLE, 320, 236);
    template.item(LABEL, 7, 9, 40, 10, 0xFFFF, CLASS_STATIC, "&Show");
    template.item(COMBO, 50, 7, 263, 120, ID_SECTION, CLASS_COMBOBOX, "");
    // The item list takes its accessible name from this label (the name of
    // the list shown), which changes with the "Show" choice.
    template.item(
        TEXT,
        7,
        27,
        306,
        10,
        ID_LIST_NAME,
        CLASS_STATIC,
        data.section.label(),
    );
    template.item(LIST, 7, 39, 306, 148, ID_ITEMS, CLASS_LISTBOX, "");
    template.item(TEXT, 7, 191, 306, 10, ID_STATUS, CLASS_STATIC, "");
    template.item(
        BUTTON,
        7,
        205,
        70,
        BUTTON_HEIGHT,
        ID_REMOVE,
        CLASS_BUTTON,
        "&Remove",
    );
    template.item(
        BUTTON,
        85,
        205,
        70,
        BUTTON_HEIGHT,
        ID_HELP,
        CLASS_BUTTON,
        "&Help",
    );
    template.item(
        DEFAULT_BUTTON,
        165,
        205,
        70,
        BUTTON_HEIGHT,
        ID_OPEN,
        CLASS_BUTTON,
        "&Open",
    );
    template.item(
        BUTTON,
        243,
        205,
        70,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    let parameter = std::ptr::from_mut(data) as isize;
    // SAFETY: `data` outlives the modal call; the procedure reads and writes
    // it only during the call.
    unsafe { template.run_with(owner, Some(library_proc), parameter) }.is_some()
}

fn control(dialog: HWND, id: u16) -> Option<HWND> {
    // SAFETY: plain lookup of a child of this dialog.
    unsafe { GetDlgItem(Some(dialog), i32::from(id)) }.ok()
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: plain messages to this dialog's own controls; pointers passed
    // in lParam outlive the synchronous call.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn set_text(dialog: HWND, id: u16, text: &str) {
    if let Some(window) = control(dialog, id) {
        // SAFETY: a plain text change of this dialog's own control.
        let _ = unsafe { SetWindowTextW(window, &HSTRING::from(text)) };
    }
}

fn enable(dialog: HWND, id: u16, enabled: bool) {
    if let Some(window) = control(dialog, id) {
        // SAFETY: enables or disables this dialog's own control.
        let _ = unsafe { EnableWindow(window, enabled) };
    }
}

/// The data stored at `WM_INITDIALOG`.
///
/// # Safety
///
/// Only during the modal call of [`show`], which keeps the data alive.
unsafe fn data_of<'a>(dialog: HWND) -> Option<&'a mut LibraryData> {
    // SAFETY: the pointer stored at WM_INITDIALOG (see `# Safety`).
    unsafe { (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut LibraryData).as_mut() }
}

/// The selected row of the item list.
fn selected(dialog: HWND) -> Option<usize> {
    let list = control(dialog, ID_ITEMS)?;
    usize::try_from(send(list, LB_GETCURSEL, 0, 0)).ok()
}

/// Fills the item list from the current section and selects `select`
/// (clamped to the list).
fn fill(dialog: HWND, data: &LibraryData, select: usize) {
    set_text(dialog, ID_LIST_NAME, data.section.label());
    let rows = data.current();
    if let Some(list) = control(dialog, ID_ITEMS) {
        send(list, LB_RESETCONTENT, 0, 0);
        for row in rows {
            let text: Vec<u16> = row.text.encode_utf16().chain(std::iter::once(0)).collect();
            send(list, LB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        if !rows.is_empty() {
            send(list, LB_SETCURSEL, select.min(rows.len() - 1), 0);
        }
    }
    set_text(dialog, ID_STATUS, &data.status());
    update_buttons(dialog, data);
}

/// Open needs a row that opens; Remove needs a row.
fn update_buttons(dialog: HWND, data: &LibraryData) {
    let row = selected(dialog).and_then(|index| data.current().get(index));
    enable(dialog, ID_REMOVE, row.is_some());
    enable(dialog, ID_OPEN, row.is_some_and(|row| row.target.opens()));
}

fn open_selected(dialog: HWND) {
    // SAFETY: during the modal call of `show`.
    let Some(data) = (unsafe { data_of(dialog) }) else {
        return;
    };
    let Some(target) = selected(dialog)
        .and_then(|index| data.current().get(index))
        .map(|row| row.target.clone())
        .filter(Target::opens)
    else {
        return;
    };
    data.chosen = Some(target);
    // SAFETY: ends this modal dialog.
    let _ = unsafe { EndDialog(dialog, ID_OPEN as isize) };
}

unsafe extern "system" fn library_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            // SAFETY: keeps the `LibraryData` pointer from `show` for the
            // dialog's lifetime (the modal call).
            unsafe { SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0) };
            if let Some(sections) = control(dialog, ID_SECTION) {
                for section in Section::ALL {
                    let text: Vec<u16> = section
                        .label()
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    send(sections, CB_ADDSTRING, 0, text.as_ptr() as isize);
                }
            }
            if let Some(list) = control(dialog, ID_ITEMS) {
                // SAFETY: plain query for this dialog.
                let dpi = unsafe { GetDpiForWindow(dialog) }.max(96);
                // 36-DIP rows (owner decision D-3, UI-50).
                let height = crate::layout::Dip(crate::theme::metrics::LIST_ROW).to_pixels(dpi);
                send(list, LB_SETITEMHEIGHT, 0, height as isize);
            }
            // SAFETY: during the modal call of `show`.
            if let Some(data) = unsafe { data_of(dialog) } {
                if let Some(sections) = control(dialog, ID_SECTION) {
                    send(sections, CB_SETCURSEL, data.section.index(), 0);
                }
                fill(dialog, data, 0);
            }
            // Focus rectangles and access-key underlines from the start,
            // also when the dialog was opened with the mouse.
            send(
                dialog,
                WM_CHANGEUISTATE,
                UIS_CLEAR | ((UISF_HIDEFOCUS | UISF_HIDEACCEL) << 16),
                0,
            );
            // Focus goes to the first tab stop (the "Show" list).
            1
        }
        // F1: close, then show the page (HELP-3). The removals already made
        // in the dialog still apply; no item is opened.
        WM_HELP => {
            request_help(dialog, HelpContext::Collections, ID_CLOSE as isize);
            1
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = (wparam.0 >> 16) & 0xFFFF;
            match (id, code) {
                (ID_HELP, 0) => {
                    request_help(dialog, HelpContext::Collections, ID_CLOSE as isize);
                    1
                }
                (ID_SECTION, CBN_SELCHANGE) => {
                    let position = control(dialog, ID_SECTION)
                        .map_or(-1, |sections| send(sections, CB_GETCURSEL, 0, 0));
                    // SAFETY: during the modal call of `show`.
                    if let Some(data) = unsafe { data_of(dialog) }
                        && let Some(section) = usize::try_from(position)
                            .ok()
                            .and_then(|index| Section::ALL.get(index))
                    {
                        data.section = *section;
                        fill(dialog, data, 0);
                    }
                    1
                }
                (ID_ITEMS, LBN_SELCHANGE) => {
                    // SAFETY: during the modal call of `show`.
                    if let Some(data) = unsafe { data_of(dialog) } {
                        update_buttons(dialog, data);
                    }
                    1
                }
                (ID_ITEMS, LBN_DBLCLK) | (ID_OPEN, 0) => {
                    open_selected(dialog);
                    1
                }
                (ID_REMOVE, 0) => {
                    let index = selected(dialog);
                    // SAFETY: during the modal call of `show`.
                    if let (Some(index), Some(data)) = (index, unsafe { data_of(dialog) })
                        && data.remove(index)
                    {
                        fill(dialog, data, index);
                        // The focus stays on the list, or moves to it when
                        // the removed row was the last one there.
                        if let Some(list) = control(dialog, ID_ITEMS) {
                            send(dialog, WM_NEXTDLGCTL, list.0 as usize, 1);
                        }
                    }
                    1
                }
                (ID_CLOSE, 0) => {
                    // SAFETY: ends this modal dialog.
                    let _ = unsafe { EndDialog(dialog, ID_CLOSE as isize) };
                    1
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str, target: Target) -> Row {
        Row {
            text: text.to_owned(),
            target,
        }
    }

    fn document(path: &str) -> Target {
        Target::Document(PathBuf::from(path))
    }

    #[test]
    fn removing_a_recent_document_also_removes_its_progress() {
        let mut data = LibraryData::new(
            [
                vec![
                    row("a", document("C:\\a.md")),
                    row("b", document("C:\\b.md")),
                ],
                vec![row("a", document("C:\\a.md"))],
                Vec::new(),
                vec![row("a 40%", document("C:\\a.md"))],
                vec![row("q", Target::Search("q".to_owned()))],
            ],
            Section::Recent,
        );
        assert_eq!(data.status(), "2 items");
        assert!(data.remove(0));
        assert!(!data.remove(5));
        assert_eq!(data.rows[0].len(), 1);
        assert!(data.rows[3].is_empty());
        // A favorite is its own list.
        assert_eq!(data.rows[1].len(), 1);
        assert_eq!(data.removed, [(Section::Recent, document("C:\\a.md"))]);
        data.section = Section::Bookmarks;
        assert_eq!(data.status(), Section::Bookmarks.empty_text());
        data.section = Section::Searches;
        assert_eq!(data.status(), "1 item");
    }

    #[test]
    fn searches_do_not_open_and_labels_are_unique() {
        assert!(!Target::Search("x".to_owned()).opens());
        assert!(document("C:\\a.md").opens());
        let mut labels: Vec<&str> = Section::ALL.iter().map(|section| section.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), Section::ALL.len());
        for section in Section::ALL {
            assert_eq!(Section::ALL[section.index()], section);
            assert!(!section.empty_text().is_empty());
        }
    }
}
