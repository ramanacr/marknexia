//! Favorites, section bookmarks, Collections and the home page (Rust
//! edition only, COL-1 to COL-9 in `compat/decisions/library-and-home.md`).
//!
//! * File > Favorite document (Ctrl+D) marks or unmarks the active
//!   document; the menu check mark follows the active document.
//! * File > Bookmark this section (Ctrl+Shift+D) bookmarks the heading the
//!   reader is in: the anchor of the newest scroll report
//!   (`reading_state::current_anchor`), else the first heading.
//! * File > Collections (Ctrl+L) shows the Collections dialog (`library_page`).
//!   A bookmark opens its document at the heading through the saved-
//!   position restore of `reading_state`.
//! * The start tab shows the home page: action links, the recent documents
//!   and the favorites. Its links are same-page anchors that `links` hands
//!   to [`run_home_link`] instead of scrolling.
//!
//! The lists are saved to `library.json` (`marknexia_files::library_store`)
//! at once after each change: changes come from commands, never from
//! scrolling. The model lives in a thread-local, so no function here needs
//! an `AppState` borrow to read it, and none holds a borrow across a
//! dialog, a WebView2 call or an open.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use marknexia_core::{
    contracts::DiagnosticSeverity, library::Library, reading_state::MAX_DOCUMENTS,
};
use marknexia_files::library_store;
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        CheckMenuItem, EnableMenuItem, HMENU, MF_BYCOMMAND, MF_CHECKED, MF_ENABLED, MF_GRAYED,
        MF_UNCHECKED,
    },
};

use super::{
    AppState, ChromeAction, ChromeCommand, active_tab, open_or_select, queue_action, run_command,
    scroll_tab, select_tab_id, state_of, sync_ui,
};
use crate::{
    documents::{HOME_LIST_LIMIT, HomeLink, document_label, home_markdown},
    window::{
        library_page::{self, LibraryData, Row, Section, Target},
        reading_state,
    },
};

/// File > Favorite document (a check item).
pub(in crate::window) const MENU_FAVORITE: usize = 2105;
/// File > Bookmark this section.
pub(in crate::window) const MENU_BOOKMARK: usize = 2106;
/// File > Collections.
pub(in crate::window) const MENU_COLLECTIONS: usize = 2107;

const NO_DOCUMENT_NOTICE: &str = "Open a document first.";
const NO_HEADING_NOTICE: &str = "This document has no headings to bookmark.";
const SHOW_FAILED_NOTICE: &str = "Collections could not be shown.";

struct Store {
    /// `None`: no settings folder is known; nothing is saved.
    file: Option<PathBuf>,
    /// False when the file must not be replaced (unreadable or newer).
    writable: bool,
    library: Library,
    /// A load problem, shown once the chrome exists.
    load_notice: Option<String>,
    save_failure_shown: bool,
}

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    /// The documents the home page lists, in page order: recent, favorites.
    static HOME: RefCell<(Vec<String>, Vec<String>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn with_store<R>(work: impl FnOnce(&mut Store) -> R) -> Option<R> {
    STORE.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut store| store.as_mut().map(work))
    })
}

/// `run`, next to `reading_state::install`: loads the file, before the
/// start page renders.
pub(in crate::window) fn install() {
    let file = super::settings_bridge::settings_path()
        .map(|settings| library_store::library_path(&settings));
    let loaded = file.as_deref().map(library_store::load);
    let (library, writable, load_notice) = match loaded {
        Some(loaded) => (loaded.library, loaded.writable, loaded.notice),
        None => (Library::new(), false, None),
    };
    let store = Store {
        file,
        writable,
        library,
        load_notice,
        save_failure_shown: false,
    };
    STORE.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = Some(store);
        }
    });
}

/// The end of `initialize`: a load problem goes to the diagnostics bar.
pub(in crate::window) fn after_startup(state: &Rc<RefCell<AppState>>) {
    if let Some(notice) = with_store(|store| store.load_notice.take()).flatten() {
        diagnostic(state, notice, DiagnosticSeverity::Warning);
    }
}

/// Saves the library now. Returns a message for the first failure only.
fn save(store: &mut Store) -> Option<String> {
    let file = store.file.as_deref().filter(|_| store.writable)?;
    match library_store::save(file, &store.library) {
        Ok(()) => {
            store.save_failure_shown = false;
            None
        }
        Err(error) if !store.save_failure_shown => {
            store.save_failure_shown = true;
            Some(format!(
                "Favorites and bookmarks could not be saved ({error})."
            ))
        }
        Err(_) => None,
    }
}

/// Changes the library and saves it; a failure is reported.
fn change<R>(state: &Rc<RefCell<AppState>>, work: impl FnOnce(&mut Library) -> R) -> Option<R> {
    let (result, failure) = with_store(|store| {
        let result = work(&mut store.library);
        (result, save(store))
    })?;
    if let Some(failure) = failure {
        diagnostic(state, failure, DiagnosticSeverity::Warning);
    }
    Some(result)
}

/// The shared search history, newest first (FTS-10: View > Search
/// documents lists and records its queries here).
pub(super) fn search_queries() -> Vec<String> {
    with_store(|store| {
        store
            .library
            .searches()
            .iter()
            .map(|entry| entry.query().to_owned())
            .collect()
    })
    .unwrap_or_default()
}

/// Records a Search documents query in the shared history and saves it.
pub(super) fn record_search(hwnd: HWND, query: &str) {
    if let Some(state) = super::state_of(hwnd) {
        change(&state, |library| {
            library.record_search(query, now_seconds())
        });
    }
}

fn diagnostic(state: &Rc<RefCell<AppState>>, message: String, severity: DiagnosticSeverity) {
    if let Ok(mut state) = state.try_borrow_mut() {
        state.chrome.diagnostic(message, severity);
    }
}

/// The active tab and the path of its document.
fn active_document(state: &Rc<RefCell<AppState>>) -> Option<(u64, PathBuf)> {
    let tab = active_tab(state)?;
    let path = state.try_borrow().ok().and_then(|state| {
        state
            .chrome
            .locations
            .get(&tab)
            .map(|location| location.path().to_path_buf())
    })?;
    Some((tab, path))
}

/// File > Favorite document (Ctrl+D).
pub(super) fn toggle_favorite(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let Some((_, path)) = active_document(&state) else {
        diagnostic(
            &state,
            NO_DOCUMENT_NOTICE.to_owned(),
            DiagnosticSeverity::Info,
        );
        sync_ui(hwnd);
        return;
    };
    let text = path.to_string_lossy().into_owned();
    let now = now_seconds();
    let toggled = change(&state, |library| library.toggle_favorite(&text, now)).flatten();
    let name = crate::documents::tab_title(&path);
    let notice = match toggled {
        Some(true) => format!("{name} was added to your favorites."),
        Some(false) => format!("{name} was removed from your favorites."),
        None => format!("{name} cannot be a favorite: its path is not a local or network path."),
    };
    diagnostic(&state, notice, DiagnosticSeverity::Info);
    sync_ui(hwnd);
}

/// File > Bookmark this section (Ctrl+Shift+D): the heading the reader is
/// in, else the first heading.
pub(super) fn bookmark_section(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let Some((tab, path)) = active_document(&state) else {
        diagnostic(
            &state,
            NO_DOCUMENT_NOTICE.to_owned(),
            DiagnosticSeverity::Info,
        );
        sync_ui(hwnd);
        return;
    };
    let outline = state
        .try_borrow()
        .ok()
        .and_then(|state| {
            state
                .chrome
                .outlines
                .get(&tab)
                .map(|(_, entries)| entries.clone())
        })
        .unwrap_or_default();
    let anchor = reading_state::current_anchor(tab, &path)
        .filter(|anchor| outline.iter().any(|entry| entry.slug == *anchor))
        .or_else(|| outline.first().map(|entry| entry.slug.clone()));
    let Some(anchor) = anchor else {
        diagnostic(
            &state,
            NO_HEADING_NOTICE.to_owned(),
            DiagnosticSeverity::Info,
        );
        sync_ui(hwnd);
        return;
    };
    let title = outline
        .iter()
        .find(|entry| entry.slug == anchor)
        .map(|entry| entry.text.clone());
    let text = path.to_string_lossy().into_owned();
    let now = now_seconds();
    let added = change(&state, |library| {
        library.add_bookmark(&text, &anchor, title.as_deref(), now)
    })
    .unwrap_or(false);
    let name = crate::documents::tab_title(&path);
    let heading = title.unwrap_or_else(|| anchor.clone());
    let notice = if added {
        format!("\"{heading}\" in {name} was bookmarked.")
    } else {
        format!("\"{heading}\" in {name} cannot be bookmarked.")
    };
    diagnostic(&state, notice, DiagnosticSeverity::Info);
    sync_ui(hwnd);
}

/// The rows of every library list, in [`Section::ALL`] order.
fn library_rows() -> [Vec<Row>; 5] {
    let document = |path: &str| Target::Document(PathBuf::from(path));
    let recent = reading_state::recent_documents(MAX_DOCUMENTS)
        .into_iter()
        .map(|(path, _)| Row {
            text: document_label(&path),
            target: document(&path),
        })
        .collect();
    let progress = reading_state::reading_progress()
        .into_iter()
        .map(|(path, percent)| Row {
            text: format!("{}, {percent}% read", document_label(&path)),
            target: document(&path),
        })
        .collect();
    let (favorites, bookmarks, searches) = with_store(|store| {
        let favorites = store
            .library
            .favorites()
            .iter()
            .map(|item| Row {
                text: document_label(item.path()),
                target: document(item.path()),
            })
            .collect();
        let bookmarks = store
            .library
            .bookmarks()
            .iter()
            .map(|item| Row {
                text: format!(
                    "{} - {}",
                    item.title().unwrap_or(item.anchor()),
                    document_label(item.path())
                ),
                target: Target::Bookmark {
                    path: PathBuf::from(item.path()),
                    anchor: item.anchor().to_owned(),
                },
            })
            .collect();
        let searches = store
            .library
            .searches()
            .iter()
            .map(|item| Row {
                text: item.query().to_owned(),
                target: Target::Search(item.query().to_owned()),
            })
            .collect();
        (favorites, bookmarks, searches)
    })
    .unwrap_or_default();
    [recent, favorites, bookmarks, progress, searches]
}

/// File > Collections (Ctrl+L), showing `section` first. The caller checked
/// that no other dialog is open; no borrow is held across the dialog.
pub(super) fn show_library(hwnd: HWND, section: Section) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let mut data = LibraryData::new(library_rows(), section);
    if !library_page::show(hwnd, &mut data) {
        diagnostic(
            &state,
            SHOW_FAILED_NOTICE.to_owned(),
            DiagnosticSeverity::Warning,
        );
        sync_ui(hwnd);
        return;
    }
    if !data.removed.is_empty() {
        let removed = std::mem::take(&mut data.removed);
        for (section, target) in &removed {
            if let (Section::Recent | Section::Progress, Target::Document(path)) = (section, target)
            {
                // Recent documents and reading progress: forget the record.
                reading_state::forget(&path.to_string_lossy());
            }
        }
        change(&state, |library| {
            for (section, target) in &removed {
                let _ = match (section, target) {
                    (Section::Favorites, Target::Document(path)) => {
                        library.remove_favorite(&path.to_string_lossy())
                    }
                    (_, Target::Bookmark { path, anchor }) => {
                        library.remove_bookmark(&path.to_string_lossy(), anchor)
                    }
                    (_, Target::Search(query)) => library.remove_search(query),
                    _ => false,
                };
            }
        });
        refresh_home(hwnd);
    }
    match data.chosen {
        Some(Target::Document(path)) => open_or_select(hwnd, path),
        Some(Target::Bookmark { path, anchor }) => open_bookmark(hwnd, path, &anchor),
        Some(Target::Search(_)) | None => {}
    }
    sync_ui(hwnd);
}

/// Opens `path` at the heading `anchor` (COL-4): an open document is
/// selected and scrolled there; otherwise it opens in a new tab and the
/// saved-position restore shows the heading once the page has loaded.
fn open_bookmark(hwnd: HWND, path: PathBuf, anchor: &str) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let open_tabs: Vec<u64> = state
        .try_borrow()
        .ok()
        .and_then(|state| {
            state
                .portable
                .try_borrow()
                .ok()
                .map(|app| app.tabs().tabs().iter().map(|tab| tab.id().get()).collect())
        })
        .unwrap_or_default();
    let existing = state
        .try_borrow()
        .ok()
        .and_then(|state| state.chrome.tab_for_path(&path))
        .filter(|tab| open_tabs.contains(tab));
    let Some(tab) = existing else {
        reading_state::request_anchor(&path, anchor);
        open_or_select(hwnd, path);
        return;
    };
    reading_state::cancel_anchor(&path);
    let _ = select_tab_id(hwnd, tab, false);
    if let Ok(mut state) = state.try_borrow_mut()
        && let Some(location) = state.chrome.locations.get_mut(&tab)
    {
        location.navigate_to_anchor(anchor);
    }
    scroll_tab(&state, tab, Some(anchor));
    sync_ui(hwnd);
}

/// The home page Markdown for the start tab, from the current lists. The
/// listed documents are kept for [`run_home_link`].
pub(in crate::window) fn home_page() -> String {
    let recent = reading_state::recent_documents(HOME_LIST_LIMIT);
    let favorites: Vec<String> = with_store(|store| {
        store
            .library
            .favorites()
            .iter()
            .take(HOME_LIST_LIMIT)
            .map(|item| item.path().to_owned())
            .collect()
    })
    .unwrap_or_default();
    let page = home_markdown(&recent, &favorites);
    HOME.with(|home| {
        if let Ok(mut home) = home.try_borrow_mut() {
            *home = (
                recent.into_iter().map(|(path, _)| path).collect(),
                favorites,
            );
        }
    });
    page
}

/// The start tab follows a change of the lists.
fn refresh_home(hwnd: HWND) {
    super::super::rerender_shell_pages(hwnd);
}

/// `links`: a link of the home page was followed.
pub(in crate::window) fn home_link_followed(link: HomeLink) {
    queue_action(ChromeAction::Home(link));
}

/// Runs a home page link from the message loop.
pub(super) fn run_home_link(hwnd: HWND, link: HomeLink) {
    let listed = |recent: bool, index: usize| {
        HOME.with(|home| {
            home.try_borrow().ok().and_then(|home| {
                let list = if recent { &home.0 } else { &home.1 };
                list.get(index).cloned()
            })
        })
    };
    match link {
        HomeLink::OpenFile => run_command(hwnd, ChromeCommand::OpenFile),
        HomeLink::OpenFolder => run_command(hwnd, ChromeCommand::OpenFolder),
        HomeLink::Library => run_command(hwnd, ChromeCommand::ShowLibrary),
        HomeLink::Handbook => run_command(hwnd, ChromeCommand::ShowHandbook),
        HomeLink::Favorites => super::show_library_at(hwnd, Section::Favorites),
        HomeLink::Recent(index) => {
            if let Some(path) = listed(true, index) {
                open_or_select(hwnd, PathBuf::from(path));
            }
        }
        HomeLink::Favorite(index) => {
            if let Some(path) = listed(false, index) {
                open_or_select(hwnd, PathBuf::from(path));
            }
        }
    }
}

/// Whether the document at `active` is a favorite (the menu check and the
/// header toggle, D-5).
pub(super) fn is_favorite(active: Option<&std::path::Path>) -> bool {
    active.is_some_and(|path| {
        with_store(|store| store.library.is_favorite(&path.to_string_lossy())).unwrap_or(false)
    })
}

/// `sync_ui`: the menu items follow the active document.
pub(super) fn sync_menu(menu: HMENU, active: Option<&std::path::Path>) {
    let favorite = is_favorite(active);
    let enabled = if active.is_some() {
        MF_ENABLED
    } else {
        MF_GRAYED
    };
    let check = if favorite { MF_CHECKED } else { MF_UNCHECKED };
    // SAFETY: the menu of this thread's own window.
    unsafe {
        CheckMenuItem(menu, MENU_FAVORITE as u32, (MF_BYCOMMAND | check).0);
        let _ = EnableMenuItem(menu, MENU_FAVORITE as u32, MF_BYCOMMAND | enabled);
        let _ = EnableMenuItem(menu, MENU_BOOKMARK as u32, MF_BYCOMMAND | enabled);
    }
}
