//! The handbook tab (Rust edition only, HELP-1 to HELP-8 in
//! `compat/decisions/help-and-handbook.md`).
//!
//! The handbook is the shell's own Markdown (`crate::help`), rendered like
//! the home page: through the document pipeline, in a tab that has no file,
//! no recent-file entry and no repository detection. One handbook tab
//! exists; a second request selects it and shows the new page in it. The
//! tab follows a change of the theme (`rerender_shell_pages`).
//!
//! Only the page links of `crate::help` work in the tab (`links`): every
//! other link, and every navigation the page tries, is ignored.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use windows::Win32::Foundation::HWND;

use super::{
    AppState, app_state_handle, queue_render, refresh_tabs, select_tab_id, select_webview,
};
use crate::help::{HANDBOOK_TITLE, HelpPage};

/// The page the handbook shows in `tab`; `None` when `tab` is not the
/// handbook tab.
pub(super) fn page_of(state: &AppState, tab: u64) -> Option<HelpPage> {
    state
        .handbook
        .filter(|(handbook, _)| *handbook == tab)
        .map(|(_, page)| page)
}

/// Shows `page` in the handbook tab: opens the tab when it is not open,
/// selects it, and renders the page. Runs from the message loop, with no
/// `AppState` borrow held.
pub(super) fn open(hwnd: HWND, page: HelpPage) {
    // SAFETY: `hwnd` is this thread's shell window; see `app_state_handle`.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let portable = Rc::clone(&state.borrow().portable);
    let open_tab = state.borrow().handbook.map(|(tab, _)| tab).filter(|tab| {
        portable
            .borrow()
            .tabs()
            .tabs()
            .iter()
            .any(|candidate| candidate.id().get() == *tab)
    });
    if let Some(tab) = open_tab {
        state.borrow_mut().handbook = Some((tab, page));
        // A failed selection leaves the tab where it is; the page still
        // renders into the handbook tab.
        let _ = select_tab_id(hwnd, tab, false);
        render(hwnd, &state, tab, page);
        return;
    }
    let opened = portable.borrow_mut().open_tab(HANDBOOK_TITLE);
    let Ok(tab_id) = opened else {
        state.borrow_mut().notice = Some("No more tabs can be opened.".to_owned());
        super::refresh_status(&state);
        return;
    };
    state.borrow_mut().handbook = Some((tab_id.get(), page));
    render(hwnd, &state, tab_id.get(), page);
    // The new tab has no document yet: hide the previous controller.
    let _ = select_webview(&state, tab_id.get());
    let a11y = state.borrow().accessibility.clone();
    if let Some(a11y) = a11y {
        a11y.notify_children_changed();
    }
    refresh_tabs(&state, Some(tab_id));
}

/// After a change of the theme: the open handbook tab is rendered again. A
/// handbook tab that was closed is forgotten.
pub(super) fn rerender(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let Some((tab, page)) = crate::reentry::read(state, |state| state.handbook).flatten() else {
        return;
    };
    let open = crate::reentry::read(state, |state| {
        crate::reentry::read(&state.portable, |app| {
            app.tabs()
                .tabs()
                .iter()
                .any(|candidate| candidate.id().get() == tab)
        })
    })
    .flatten()
    .unwrap_or(false);
    if open {
        render(hwnd, state, tab, page);
    } else {
        let _ = crate::reentry::write(state, |state| state.handbook = None);
    }
}

fn render(hwnd: HWND, state: &Rc<RefCell<AppState>>, tab: u64, page: HelpPage) {
    queue_render(hwnd, state, tab, PathBuf::new(), Some(page.markdown()));
}
