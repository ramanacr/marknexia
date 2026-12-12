//! Library folders and interface zoom (Rust edition only). Decision record:
//! `compat/decisions/library-and-interface-zoom.md` (LIB-1 to LIB-12,
//! ZOOM-1 to ZOOM-7).
//!
//! The library is a list of folders that the sidebar shows as separate
//! top-level roots. Each folder is scanned on its own worker thread. A folder
//! that is missing, not a folder or not readable shows as unavailable and
//! can be tried again. The scans never block start-up.
//!
//! The list and the zoom live in `rust-shell.json` next to the settings file
//! (`marknexia_files::shell_store`). Nothing here widens a path sandbox: a
//! document's link root is the library folder that holds the document, as
//! the open repository is today, and the web view never sees a library
//! folder (see `ChromeState::link_root`).
//!
//! Like the rest of the chrome, the functions here copy data out of the
//! state before they touch a control, and no state borrow is held while a
//! menu or a dialog runs.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
};

use marknexia_core::contracts::DiagnosticSeverity;
use marknexia_files::{
    path::GatedPath,
    repository::{ScanLimits, build_repository_tree},
    shell_store::{
        LibraryError, MAX_LIBRARY_ROOTS, ShellPrefs, ShellStore, deepest_root, normalize_root,
        same_root, shell_path_for, zoom_in, zoom_out,
    },
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, EnableMenuItem, HMENU, MF_BYCOMMAND,
            MF_ENABLED, MF_GRAYED, MF_STRING, PostMessageW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
            TrackPopupMenu, WM_COMMAND,
        },
    },
    core::w,
};

use super::{
    ChromeState, MENU_LIBRARY_ADD, MENU_LIBRARY_DOWN, MENU_LIBRARY_REMOVE, MENU_LIBRARY_RETRY,
    MENU_LIBRARY_UP, WorkerResult, dialogs, relayout, sidebar, state_of, sync_ui, with_chrome,
};
use crate::{
    chrome_model::{
        ChromeCommand, LIBRARY_NOTHING_TO_RETRY, LIBRARY_SELECT_NOTICE, LibraryRootState,
        LibraryRootView, REPOSITORY_INCOMPLETE_NOTICE, SidebarMode, TreeArena,
        library_added_notice, library_refused_notice, library_removed_notice,
        library_unavailable_notice, root_folder_name, zoom_notice,
    },
    zoom,
};

/// What one library folder holds right now.
pub(super) enum SlotState {
    Scanning,
    Ready(Arc<TreeArena>),
    Unavailable,
}

/// One library folder with its scan.
pub(super) struct LibrarySlot {
    /// Names the scan result; a result for another id is stale.
    id: u64,
    path: PathBuf,
    state: SlotState,
    cancel: Option<Arc<AtomicBool>>,
}

impl ChromeState {
    /// True when the library has folders. The sidebar then shows them
    /// instead of the single repository.
    pub(super) fn library_active(&self) -> bool {
        !self.library.is_empty()
    }

    /// Builds the slots from the stored list. No scan starts here
    /// ([`Self::start_library_scans`] does that after the window shows).
    pub(super) fn init_library(&mut self, prefs: &ShellPrefs) {
        self.library.clear();
        for root in &prefs.library_roots {
            let id = self.next_library_id();
            self.library.push(LibrarySlot {
                id,
                path: PathBuf::from(root),
                state: SlotState::Scanning,
                cancel: None,
            });
        }
    }

    fn next_library_id(&mut self) -> u64 {
        self.library_ids = self.library_ids.wrapping_add(1);
        self.library_ids
    }

    /// Starts the scan of every slot that has none. The sidebar shows the
    /// folders as "scanning" until each result arrives.
    pub(super) fn start_library_scans(&mut self) {
        for position in 0..self.library.len() {
            if matches!(self.library[position].state, SlotState::Scanning)
                && self.library[position].cancel.is_none()
            {
                self.spawn_library_scan(position);
            }
        }
        self.rebuild_library_tree();
    }

    fn spawn_library_scan(&mut self, position: usize) {
        let Some(slot) = self.library.get_mut(position) else {
            return;
        };
        let id = slot.id;
        let path = slot.path.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        slot.cancel = Some(Arc::clone(&cancel));
        slot.state = SlotState::Scanning;
        let started = self.link.spawn("marknexia-library-root", move || {
            // The root passes the lexical gate first; the existence check
            // can block on an offline share, so it runs here. A folder that
            // is missing or not readable gives `None`: "unavailable".
            let text = path.to_string_lossy().into_owned();
            let usable = GatedPath::new(&text).is_ok() && crate::documents::probe_is_dir(&path);
            let tree = usable
                .then(|| {
                    build_repository_tree(&text, &ScanLimits::default(), &|| {
                        cancel.load(Ordering::Acquire)
                    })
                    .ok()
                    .map(TreeArena::from_tree)
                })
                .flatten();
            (!cancel.load(Ordering::Acquire)).then_some(WorkerResult::LibraryRoot { id, tree })
        });
        if !started && let Some(slot) = self.library.get_mut(position) {
            slot.cancel = None;
            slot.state = SlotState::Unavailable;
        }
    }

    /// Takes one scan result. A result for a removed folder is dropped.
    pub(super) fn apply_library_root(&mut self, id: u64, tree: Option<TreeArena>) {
        let Some(slot) = self.library.iter_mut().find(|slot| slot.id == id) else {
            return;
        };
        slot.cancel = None;
        let incomplete = tree.as_ref().is_some_and(TreeArena::incomplete);
        slot.state = match tree {
            Some(arena) => SlotState::Ready(Arc::new(arena)),
            None => SlotState::Unavailable,
        };
        if incomplete {
            self.diagnostics
                .show(REPOSITORY_INCOMPLETE_NOTICE, DiagnosticSeverity::Warning);
        }
        self.rebuild_library_tree();
        let scanning = self
            .library
            .iter()
            .any(|slot| matches!(slot.state, SlotState::Scanning));
        let unavailable = self
            .library
            .iter()
            .filter(|slot| matches!(slot.state, SlotState::Unavailable))
            .count();
        if !scanning && unavailable > 0 {
            self.diagnostic(
                library_unavailable_notice(unavailable),
                DiagnosticSeverity::Warning,
            );
        }
    }

    /// Replaces the sidebar tree with the combined tree of the slots, or,
    /// when the library is empty, with the single repository again.
    pub(super) fn rebuild_library_tree(&mut self) {
        if self.library.is_empty() {
            match self.repository_root.clone() {
                Some(root) => self.start_tree(&root),
                None => {
                    self.tree_generation = self.tree_generation.wrapping_add(1);
                    self.install_tree(TreeArena::default());
                }
            }
            return;
        }
        let arena = {
            let views: Vec<LibraryRootView<'_>> = self
                .library
                .iter()
                .map(|slot| LibraryRootView {
                    path: &slot.path,
                    state: match &slot.state {
                        SlotState::Scanning => LibraryRootState::Scanning,
                        SlotState::Unavailable => LibraryRootState::Unavailable,
                        SlotState::Ready(arena) => LibraryRootState::Ready(arena),
                    },
                })
                .collect();
            TreeArena::from_library(&views)
        };
        // A single repository scan still running is no longer wanted.
        if let Some(cancel) = self.tree_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.tree_generation = self.tree_generation.wrapping_add(1);
        self.install_tree(arena);
    }

    fn persist_library(&mut self, change: impl FnOnce(&mut ShellPrefs)) {
        let Some(store) = self.shell.as_mut() else {
            return;
        };
        if let Err(error) = store.update(change) {
            // A read-only file was reported when it loaded.
            if !matches!(
                error,
                marknexia_files::shell_store::ShellSaveError::ReadOnly(_)
            ) {
                self.diagnostic(
                    format!("The library could not be saved: {error}."),
                    DiagnosticSeverity::Warning,
                );
            }
        }
    }

    /// Adds `folder` to the library and starts its scan.
    pub(super) fn add_library_root(&mut self, folder: &Path) -> Result<usize, LibraryError> {
        let text = folder.to_string_lossy().into_owned();
        let normalized = normalize_root(&text)?;
        if let Some(position) = self
            .library
            .iter()
            .position(|slot| same_root(&slot.path.to_string_lossy(), &normalized))
        {
            return Err(LibraryError::Duplicate(position));
        }
        if self.library.len() >= MAX_LIBRARY_ROOTS {
            return Err(LibraryError::Full);
        }
        self.persist_library(|prefs| {
            let _ = prefs.add_root(&normalized);
        });
        let id = self.next_library_id();
        self.library.push(LibrarySlot {
            id,
            path: PathBuf::from(&normalized),
            state: SlotState::Scanning,
            cancel: None,
        });
        let position = self.library.len() - 1;
        self.spawn_library_scan(position);
        self.rebuild_library_tree();
        Ok(position)
    }

    /// Removes the folder at `position`; the files stay on disk.
    pub(super) fn remove_library_root(&mut self, position: usize) -> Option<String> {
        if position >= self.library.len() {
            return None;
        }
        let slot = self.library.remove(position);
        if let Some(cancel) = slot.cancel {
            cancel.store(true, Ordering::Release);
        }
        self.persist_library(|prefs| {
            prefs.remove_root(position);
        });
        self.rebuild_library_tree();
        Some(root_folder_name(&slot.path))
    }

    /// Moves the folder one place up or down. Returns its new position.
    pub(super) fn move_library_root(&mut self, position: usize, up: bool) -> Option<usize> {
        let target = if up {
            position.checked_sub(1)?
        } else {
            let next = position + 1;
            (next < self.library.len()).then_some(next)?
        };
        self.library.swap(position, target);
        self.persist_library(|prefs| {
            prefs.move_root(position, up);
        });
        self.rebuild_library_tree();
        Some(target)
    }

    /// Scans the unavailable folders again. Returns how many.
    pub(super) fn retry_library(&mut self) -> usize {
        let retry: Vec<usize> = self
            .library
            .iter()
            .enumerate()
            .filter(|(_, slot)| matches!(slot.state, SlotState::Unavailable))
            .map(|(position, _)| position)
            .collect();
        for position in &retry {
            self.spawn_library_scan(*position);
        }
        if !retry.is_empty() {
            self.rebuild_library_tree();
        }
        retry.len()
    }

    /// The folder that limits the links of `document`: the deepest library
    /// folder that holds it, else the open repository. The link resolver
    /// uses it only when it holds the document, as before.
    pub(super) fn link_root(&self, document: &Path) -> Option<PathBuf> {
        let text = document.to_string_lossy();
        deepest_root(
            self.library
                .iter()
                .map(|slot| slot.path.to_str().unwrap_or("")),
            &text,
        )
        .and_then(|position| self.library.get(position))
        .map(|slot| slot.path.clone())
        .or_else(|| self.repository_root.clone())
    }

    /// The position of the library folder that holds the tree item with the
    /// arena index `index`, when the tree shown is the library tree.
    pub(super) fn library_position_of(&self, generation: u32, index: usize) -> Option<usize> {
        (generation == self.tree_shown)
            .then(|| self.tree.library_position_of(index))
            .flatten()
    }

    /// The library folders, in display order (FTS-1: the search covers
    /// them, available or not; an unavailable one is reported).
    pub(super) fn library_paths(&self) -> Vec<PathBuf> {
        self.library.iter().map(|slot| slot.path.clone()).collect()
    }

    /// The shell store for `install`: next to the settings file.
    pub(super) fn open_shell_store(
        &mut self,
        settings_path: Option<&Path>,
    ) -> Option<marknexia_files::shell_store::ShellNotice> {
        let path = shell_path_for(settings_path?);
        let (store, notice) = ShellStore::open(path);
        let prefs = store.current().clone();
        self.shell = Some(store);
        zoom::set_percent(prefs.interface_zoom);
        self.init_library(&prefs);
        notice
    }

    /// Stores the interface zoom.
    pub(super) fn save_zoom(&mut self, percent: u32) {
        self.persist_library(|prefs| prefs.interface_zoom = percent);
    }
}

// ---------------------------------------------------------------------------
// Menus.
// ---------------------------------------------------------------------------

/// Adds the library commands to `menu`: the File > Library folders submenu
/// and the context menu of the tree.
pub(in crate::window) fn append_library_items(menu: HMENU) {
    // SAFETY: menu items are added on the UI thread to a live popup menu.
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, MENU_LIBRARY_ADD, w!("&Add folder..."));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_LIBRARY_REMOVE,
            w!("&Remove folder\tDel"),
        );
        let _ = AppendMenuW(menu, MF_STRING, MENU_LIBRARY_UP, w!("Move &up\tAlt+Up"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_LIBRARY_DOWN,
            w!("Move &down\tAlt+Down"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_LIBRARY_RETRY,
            w!("Re&try unavailable folders"),
        );
    }
}

/// What the library commands may do now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LibraryMenuState {
    pub remove: bool,
    pub up: bool,
    pub down: bool,
    pub retry: bool,
}

/// The enabled state of the library commands for the selected tree row.
fn menu_state(hwnd: HWND) -> LibraryMenuState {
    let selected = selected_position(hwnd);
    let Some(state) = state_of(hwnd) else {
        return LibraryMenuState {
            remove: false,
            up: false,
            down: false,
            retry: false,
        };
    };
    let Ok(state) = state.try_borrow() else {
        return LibraryMenuState {
            remove: false,
            up: false,
            down: false,
            retry: false,
        };
    };
    let count = state.chrome.library.len();
    LibraryMenuState {
        remove: selected.is_some(),
        up: selected.is_some_and(|position| position > 0),
        down: selected.is_some_and(|position| position + 1 < count),
        retry: state
            .chrome
            .library
            .iter()
            .any(|slot| matches!(slot.state, SlotState::Unavailable)),
    }
}

/// Grays out the library commands of `menu` that do not apply. Called when
/// a menu opens (`WM_INITMENUPOPUP`) and for the context menu.
pub(super) fn update_menu(hwnd: HWND, menu: HMENU) {
    let state = menu_state(hwnd);
    for (id, enabled) in [
        (MENU_LIBRARY_REMOVE, state.remove),
        (MENU_LIBRARY_UP, state.up),
        (MENU_LIBRARY_DOWN, state.down),
        (MENU_LIBRARY_RETRY, state.retry),
    ] {
        // SAFETY: changes the state of an item of a live menu; a menu
        // without that item is not changed.
        unsafe {
            let _ = EnableMenuItem(
                menu,
                id as u32,
                MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
            );
        }
    }
}

/// The library position of the selected tree row.
fn selected_position(hwnd: HWND) -> Option<usize> {
    let tree = state_of(hwnd)?
        .try_borrow()
        .ok()?
        .chrome
        .controls
        .map(|controls| controls.sidebar.tree)?;
    let (generation, index) = sidebar::tree_item_index(tree, sidebar::tree_selection(tree))?;
    state_of(hwnd)?
        .try_borrow()
        .ok()?
        .chrome
        .library_position_of(generation, index)
}

/// The context menu of the tree (mouse: `x` and `y` of the click, keyboard:
/// `None`). Runs from the action queue with no borrow held.
pub(super) fn show_tree_menu(hwnd: HWND, point: Option<(i32, i32)>) {
    let Some(tree) = state_of(hwnd).and_then(|state| {
        state
            .try_borrow()
            .ok()
            .and_then(|state| state.chrome.controls.map(|controls| controls.sidebar.tree))
    }) else {
        return;
    };
    let (x, y) = match point {
        Some((x, y)) => {
            // A right click selects the row under it, as Explorer does.
            let _ = sidebar::select_item_at_screen_point(tree, x, y);
            (x, y)
        }
        None => match sidebar::selected_item_screen_point(tree) {
            Some(point) => point,
            None => return,
        },
    };
    // SAFETY: a popup menu created, shown and destroyed on this thread.
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        append_library_items(menu);
        update_menu(hwnd, menu);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        chosen.0
    };
    if command > 0 {
        // The chosen command runs like the menu bar's.
        // SAFETY: posts to this thread's own window; no pointers.
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_COMMAND,
                WPARAM(command as usize & 0xffff),
                LPARAM(0),
            )
        };
    }
}

// ---------------------------------------------------------------------------
// Commands (message loop, no borrow held).
// ---------------------------------------------------------------------------

/// Runs a library or zoom command.
pub(super) fn run_command(hwnd: HWND, command: ChromeCommand) {
    match command {
        ChromeCommand::AddLibraryFolder => match dialogs::pick_folder(hwnd) {
            Ok(Some(folder)) => add_folder(hwnd, &folder),
            Ok(None) => {}
            Err(error) => with_chrome(hwnd, |chrome| {
                chrome.diagnostic(
                    format!("Add folder dialog failed: {error}"),
                    DiagnosticSeverity::Warning,
                );
            }),
        },
        ChromeCommand::RemoveLibraryFolder => {
            let Some(position) = selected_position(hwnd) else {
                with_chrome(hwnd, |chrome| {
                    chrome.diagnostic(LIBRARY_SELECT_NOTICE, DiagnosticSeverity::Info);
                });
                return;
            };
            with_chrome(hwnd, |chrome| {
                if let Some(name) = chrome.remove_library_root(position) {
                    chrome.diagnostic(library_removed_notice(&name), DiagnosticSeverity::Info);
                }
            });
            sync_ui(hwnd);
        }
        ChromeCommand::MoveLibraryFolderUp | ChromeCommand::MoveLibraryFolderDown => {
            let up = command == ChromeCommand::MoveLibraryFolderUp;
            let Some(position) = selected_position(hwnd) else {
                with_chrome(hwnd, |chrome| {
                    chrome.diagnostic(LIBRARY_SELECT_NOTICE, DiagnosticSeverity::Info);
                });
                return;
            };
            let mut moved = None;
            with_chrome(hwnd, |chrome| {
                moved = chrome.move_library_root(position, up)
            });
            sync_ui(hwnd);
            if let Some(target) = moved {
                select_root(hwnd, target);
            }
        }
        ChromeCommand::RetryLibraryFolders => {
            let mut retried = 0;
            with_chrome(hwnd, |chrome| retried = chrome.retry_library());
            if retried == 0 {
                with_chrome(hwnd, |chrome| {
                    chrome.diagnostic(LIBRARY_NOTHING_TO_RETRY, DiagnosticSeverity::Info);
                });
            }
            sync_ui(hwnd);
        }
        ChromeCommand::ZoomIn => set_zoom(hwnd, zoom_in(zoom::percent())),
        ChromeCommand::ZoomOut => set_zoom(hwnd, zoom_out(zoom::percent())),
        ChromeCommand::ZoomReset => set_zoom(hwnd, zoom::DEFAULT_ZOOM),
        ChromeCommand::SetZoom(percent) => set_zoom(hwnd, percent),
        _ => {}
    }
}

/// Adds a folder and shows it: the sidebar opens on the repository view.
pub(super) fn add_folder(hwnd: HWND, folder: &Path) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let result = {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        let chrome = &mut state.chrome;
        let result = chrome.add_library_root(folder);
        match &result {
            Ok(_) => {
                let name = root_folder_name(folder);
                chrome.diagnostic(library_added_notice(&name), DiagnosticSeverity::Info);
                chrome.mode = SidebarMode::Repository;
            }
            Err(LibraryError::Duplicate(_)) => {
                chrome.diagnostic(
                    library_refused_notice(&LibraryError::Duplicate(0)),
                    DiagnosticSeverity::Info,
                );
            }
            Err(error) => {
                chrome.diagnostic(library_refused_notice(error), DiagnosticSeverity::Warning);
            }
        }
        result
    };
    if result.is_ok() {
        show_repository_view(hwnd, &state);
    }
    sync_ui(hwnd);
}

/// Opens the sidebar on the repository view.
fn show_repository_view(hwnd: HWND, state: &std::rc::Rc<std::cell::RefCell<super::AppState>>) {
    let (selector, portable) = {
        let Ok(state) = state.try_borrow() else {
            return;
        };
        (
            state.controls.map(|controls| controls.sidebar),
            std::rc::Rc::clone(&state.portable),
        )
    };
    portable.borrow_mut().set_sidebar_visible(true);
    if let Some(selector) = selector {
        sidebar::select_mode(selector, SidebarMode::Repository);
    }
    relayout(hwnd, state);
}

/// Selects the tree item of the library folder at `position` and keeps the
/// focus where it was.
fn select_root(hwnd: HWND, position: usize) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let (tree, generation, index) = {
        let Ok(state) = state.try_borrow() else {
            return;
        };
        let chrome = &state.chrome;
        (
            chrome.controls.map(|controls| controls.sidebar.tree),
            chrome.tree_shown,
            chrome.tree.library_roots().get(position).copied(),
        )
    };
    if let (Some(tree), Some(index)) = (tree, index) {
        let _ = sidebar::reveal_chain(tree, generation, &[index]);
    }
}

/// Applies an interface zoom step: stores it, then lays the chrome out again
/// at the new scale (`reflow` rebuilds the fonts).
pub(super) fn set_zoom(hwnd: HWND, percent: u32) {
    let step = zoom::snap_zoom(i64::from(percent));
    let previous = zoom::percent();
    zoom::set_percent(step);
    with_chrome(hwnd, |chrome| {
        if step != previous {
            chrome.save_zoom(step);
        }
        chrome.diagnostic(zoom_notice(step), DiagnosticSeverity::Info);
    });
    if step != previous
        && let Some(state) = state_of(hwnd)
    {
        relayout(hwnd, &state);
    }
    sync_ui(hwnd);
}
