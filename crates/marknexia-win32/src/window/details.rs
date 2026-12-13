//! Document statistics in the status bar and the Document details dialog.
//!
//! The facts are computed on the render worker (`documents::build_document_full`)
//! and arrive with the render result; the page reports how far it is scrolled
//! (`scrollChanged` and `viewportChanged`, `chrome/links.rs`). This module
//! keeps them per tab, formats the last-modified time for the user's locale,
//! and shows the dialog. The text rules are in `crate::doc_details`; the
//! decisions are in `compat/decisions/document-statistics-and-details.md`.
//!
//! The status text control is never a tab stop (A11Y-1): this module only
//! changes the text it shows.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{FILETIME, HWND, SYSTEMTIME},
        Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    },
    core::PCWSTR,
};

use super::{AppState, app_state_handle, dialogs, refresh_status};
use crate::doc_details::{
    DocumentDetails, ReadProgress, detail_text, status_text, status_visible_text,
};

/// 100-nanosecond ticks between 1601-01-01 (FILETIME) and 1970-01-01.
const FILETIME_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// Shown when the active tab has no document facts (the start page, a
/// failed open).
const NOT_AVAILABLE_NOTICE: &str = "Document details are not available for this tab.";

/// The facts of one tab's document, with the dates already formatted.
struct TabFacts {
    details: DocumentDetails,
    modified_date: Option<String>,
    modified_date_time: Option<String>,
    progress: Option<ReadProgress>,
}

/// The facts of every tab that shows a rendered file.
#[derive(Default)]
pub(super) struct DetailsState {
    tabs: BTreeMap<u64, TabFacts>,
}

impl DetailsState {
    /// The status bar text for `tab`, when it has facts: (the status
    /// control's text, its accessible name, with the percent read; the
    /// painted text, without it: the percent is painted next to the meter,
    /// UI-32).
    pub(super) fn status_text(&self, tab: u64) -> Option<(String, String)> {
        let facts = self.tabs.get(&tab)?;
        let modified = facts.modified_date.as_deref();
        Some((
            status_text(&facts.details, facts.progress, modified),
            status_visible_text(&facts.details, modified),
        ))
    }

    /// The last scroll report of `tab` (the status bar meter and the
    /// document header's hairline).
    pub(super) fn progress(&self, tab: u64) -> Option<ReadProgress> {
        self.tabs.get(&tab)?.progress
    }

    /// The dialog text for `tab` and the file name for its label.
    fn dialog_text(&self, tab: u64) -> Option<(String, String)> {
        let facts = self.tabs.get(&tab)?;
        Some((
            facts.details.file_name.clone(),
            detail_text(
                &facts.details,
                facts.progress,
                facts.modified_date_time.as_deref(),
            ),
        ))
    }

    /// Replaces the facts of `tab` (a new document: no scroll report yet) or
    /// removes them, and forgets tabs that are no longer open. `open` is
    /// `None` when the set of open tabs is not known: no tab is forgotten
    /// then, because dropping the facts of a tab that is still open would be
    /// worse than keeping those of a closed one until the next render.
    fn replace(
        &mut self,
        tab: u64,
        details: Option<DocumentDetails>,
        open: Option<&BTreeSet<u64>>,
    ) {
        if let Some(open) = open {
            self.tabs.retain(|id, _| open.contains(id));
        }
        match details {
            Some(details) => {
                let (modified_date, modified_date_time) =
                    details.modified.map_or((None, None), format_modified);
                self.tabs.insert(
                    tab,
                    TabFacts {
                        details,
                        modified_date,
                        modified_date_time,
                        progress: None,
                    },
                );
            }
            None => {
                self.tabs.remove(&tab);
            }
        }
    }

    /// Records a scroll report. Returns whether the shown value changed.
    /// A report without a range keeps the last range (none yet: nothing to
    /// show).
    fn set_progress(&mut self, tab: u64, top: u32, max_top: Option<u32>) -> bool {
        let Some(facts) = self.tabs.get_mut(&tab) else {
            return false;
        };
        let Some(max_top) = max_top.or_else(|| facts.progress.map(|progress| progress.max_top))
        else {
            return false;
        };
        let next = Some(ReadProgress { top, max_top });
        // The percentage (status text and meter) or whether the page is
        // scrolled at all (the document header's hairline, spec 5.6).
        let shown = |progress: Option<ReadProgress>| {
            progress.map(|progress| (progress.percent(), progress.top > 0))
        };
        let changed = shown(facts.progress) != shown(next);
        facts.progress = next;
        changed
    }
}

/// `apply_render_outcome`: the render result of `tab`. `details` is `None`
/// for a failed render or a page the shell wrote itself.
pub(super) fn store(state: &Rc<RefCell<AppState>>, tab: u64, details: Option<DocumentDetails>) {
    // `None` when a borrow fails: the open tabs are then unknown and the
    // other tabs' facts are kept.
    let open: Option<BTreeSet<u64>> = state.try_borrow().ok().and_then(|state| {
        state
            .portable
            .try_borrow()
            .ok()
            .map(|app| app.tabs().tabs().iter().map(|tab| tab.id().get()).collect())
    });
    if let Ok(mut state) = state.try_borrow_mut() {
        state.details.replace(tab, details, open.as_ref());
    }
}

/// The page's scroll report for `tab`, already checked against the tab's
/// current document. The status bar follows when the percentage changed.
pub(super) fn set_progress(
    state: &Rc<RefCell<AppState>>,
    tab: u64,
    top: u32,
    max_top: Option<u32>,
) {
    let changed = state
        .try_borrow_mut()
        .is_ok_and(|mut state| state.details.set_progress(tab, top, max_top));
    if changed {
        refresh_status(state);
    }
}

/// Document > Document details (Ctrl+I): the modal read-only dialog for the
/// active tab. No `AppState` borrow is held while it runs.
pub(super) fn show(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window; the helper returns a
    // scoped strong reference and no borrow.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let shown = {
        let Ok(borrowed) = state.try_borrow() else {
            return;
        };
        let Ok(app) = borrowed.portable.try_borrow() else {
            return;
        };
        app.active_tab()
            .and_then(|tab| borrowed.details.dialog_text(tab.get()))
    };
    match shown {
        Some((file_name, text)) => dialogs::show_details(hwnd, &file_name, &text),
        None => {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.notice = Some(NOT_AVAILABLE_NOTICE.to_owned());
            }
            refresh_status(&state);
        }
    }
}

/// The file's last-modified time as a local short date, and as a local
/// short date and time, in the user's locale. `None` when the time cannot
/// be converted (before 1970, or out of range).
fn format_modified(time: SystemTime) -> (Option<String>, Option<String>) {
    let Some(local) = local_system_time(time) else {
        return (None, None);
    };
    let date = format_date(&local);
    let date_time = match (&date, format_time(&local)) {
        (Some(date), Some(time)) => Some(format!("{date} {time}")),
        (Some(date), None) => Some(date.clone()),
        _ => None,
    };
    (format_status_date(&local).or(date), date_time)
}

/// The status bar date: day, abbreviated month and year ("12 Dec 2026",
/// UI-32) with the month name from the user's locale; the dialog keeps the
/// locale's short date and time.
fn format_status_date(time: &SYSTEMTIME) -> Option<String> {
    let picture: Vec<u16> = "d MMM yyyy".encode_utf16().chain(Some(0)).collect();
    let mut buffer = [0_u16; 80];
    // SAFETY: the time, the picture and the buffer outlive the call; the
    // user default locale is the null locale name.
    let written = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            windows::Win32::Globalization::ENUM_DATE_FORMATS_FLAGS(0),
            Some(time),
            PCWSTR::from_raw(picture.as_ptr()),
            Some(&mut buffer),
            PCWSTR::null(),
        )
    };
    text_of(&buffer, written)
}

fn local_system_time(time: SystemTime) -> Option<SYSTEMTIME> {
    let since_unix = time.duration_since(UNIX_EPOCH).ok()?;
    let ticks = since_unix
        .as_secs()
        .checked_mul(10_000_000)?
        .checked_add(u64::from(since_unix.subsec_nanos() / 100))?
        .checked_add(FILETIME_UNIX_EPOCH_TICKS)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut universal = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: both calls read a valid input and write one SYSTEMTIME that
    // lives for the call; no handles are involved.
    unsafe {
        FileTimeToSystemTime(&file_time, &mut universal).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &universal, &mut local).ok()?;
    }
    Some(local)
}

fn format_date(time: &SYSTEMTIME) -> Option<String> {
    let mut buffer = [0_u16; 80];
    // SAFETY: the time and the buffer outlive the call; the user default
    // locale is the null locale name.
    let written = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            DATE_SHORTDATE,
            Some(time),
            PCWSTR::null(),
            Some(&mut buffer),
            PCWSTR::null(),
        )
    };
    text_of(&buffer, written)
}

fn format_time(time: &SYSTEMTIME) -> Option<String> {
    let mut buffer = [0_u16; 80];
    // SAFETY: as in `format_date`.
    let written = unsafe {
        GetTimeFormatEx(
            PCWSTR::null(),
            TIME_NOSECONDS,
            Some(time),
            PCWSTR::null(),
            Some(&mut buffer),
        )
    };
    text_of(&buffer, written)
}

/// The text a format call wrote: `written` counts the terminating NUL, and
/// is 0 on failure.
fn text_of(buffer: &[u16], written: i32) -> Option<String> {
    let length = usize::try_from(written).ok()?.checked_sub(1)?;
    String::from_utf16(buffer.get(..length)?).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use marknexia_markdown::stats::analyze;

    use super::*;

    fn details(name: &str) -> DocumentDetails {
        DocumentDetails::new(
            Path::new(&format!(r"C:\notes\{name}")),
            10,
            None,
            analyze("some words here\n"),
        )
    }

    fn tabs(state: &DetailsState) -> Vec<u64> {
        state.tabs.keys().copied().collect()
    }

    #[test]
    fn a_known_open_set_forgets_closed_tabs() {
        let mut state = DetailsState::default();
        let all = BTreeSet::from([1, 2, 3]);
        for tab in [1, 2, 3] {
            state.replace(tab, Some(details("a.md")), Some(&all));
        }
        // Tab 2 closed; tab 3 renders again.
        let open = BTreeSet::from([1, 3]);
        state.replace(3, Some(details("b.md")), Some(&open));
        assert_eq!(tabs(&state), [1, 3]);
    }

    #[test]
    fn an_unknown_open_set_keeps_the_other_tabs() {
        let mut state = DetailsState::default();
        let all = BTreeSet::from([1, 2, 3]);
        for tab in [1, 2, 3] {
            state.replace(tab, Some(details("a.md")), Some(&all));
        }
        // A failed borrow: nothing is forgotten, the tab is still updated.
        state.replace(2, Some(details("b.md")), None);
        assert_eq!(tabs(&state), [1, 2, 3]);
        assert_eq!(state.tabs[&2].details.file_name, "b.md");
        // A failed render removes only its own tab.
        state.replace(1, None, None);
        assert_eq!(tabs(&state), [2, 3]);
    }
}
