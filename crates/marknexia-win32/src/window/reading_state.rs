//! Reading progress and session restore (Rust edition only, RS-1 to RS-9 in
//! `compat/decisions/reading-progress-and-session.md`).
//!
//! * Each scroll report of a tab's current document (`chrome/links.rs`)
//!   records its reading position in `marknexia_core::reading_state`.
//! * When a document opens in a tab (a new tab, the start page reused, a
//!   startup path or a restored tab), its saved position is restored once
//!   the page has loaded: the heading anchor first, else the share of the
//!   scroll range.
//! * Changes are saved to `reading-state.json` (next to the settings file)
//!   at most once per [`SAVE_DELAY`] of quiet, at least every
//!   [`SAVE_MAX_DELAY`] while the reader keeps scrolling, and when the
//!   window closes or Windows ends the session.
//! * At exit the open tabs, their order, the active tab and their
//!   positions are saved. At start they are restored: the existence check
//!   runs off the UI thread, with a deadline, so a missing network path
//!   never blocks the start. Missing files are skipped with a notice.
//! * Settings > Restore open tabs at start turns the restore on or off.
//! * Side-by-side reading (SBS-6): the right pane's document, its
//!   position, the divider ratio, synchronized scrolling and the focused
//!   pane are saved with the tabs and restored after them.
//!
//! The model lives in a thread-local, not in `AppState`: recording a scroll
//! report never needs an `AppState` borrow. Every function that borrows the
//! shell state checks `shell_free` first and holds no borrow across
//! `open_document`, WebView calls or other calls that can pump messages.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use marknexia_core::contracts::DiagnosticSeverity;
use marknexia_core::reading_state::{
    ReadingPosition, ReadingState, Session, SessionTab, SplitSession, document_key,
};
use marknexia_files::reading_state_store;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::{
        CheckMenuItem, KillTimer, MF_BYCOMMAND, MF_CHECKED, MF_UNCHECKED, PostMessageW, SetTimer,
        WM_APP, WM_COMMAND, WM_ENDSESSION, WM_TIMER,
    },
};

use super::{AppState, app_state_handle, shell_free};

/// Settings > Restore open tabs at start (a check item).
pub(super) const MENU_RESTORE_TABS: usize = 2123;
/// Posted by the restore check when its result is ready: it only wakes the
/// message loop, whose tail applies the result (`tick`).
const WM_READING_WAKE: u32 = WM_APP + 0x60;
/// The save timer ("MXRS"): it only wakes the message loop.
const SAVE_TIMER: usize = 0x4D58_5253;
/// Quiet time before a save.
const SAVE_DELAY: Duration = Duration::from_secs(2);
/// The longest time a change waits while reports keep coming.
const SAVE_MAX_DELAY: Duration = Duration::from_secs(10);
/// The longest wait for the existence check of the saved tabs. A path that
/// does not answer in time (an unreachable network share) is skipped.
const RESTORE_DEADLINE: Duration = Duration::from_secs(5);

const RESTORE_ON_NOTICE: &str = "Open tabs will be restored at the next start.";
const RESTORE_OFF_NOTICE: &str = "Open tabs will not be restored at the next start.";

/// Where the start-up restore is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Restore {
    /// Not started, or nothing to restore.
    Idle,
    /// The existence check runs; the saved session must not be replaced.
    Checking,
    /// Applied (or skipped).
    Done,
}

struct Shell {
    window: isize,
    /// `None`: no settings folder is known; nothing is saved.
    file: Option<PathBuf>,
    /// False when the file must not be replaced (unreadable or newer).
    writable: bool,
    state: ReadingState,
    /// A load problem, shown once the chrome exists.
    load_notice: Option<String>,
    /// When the first unsaved change happened.
    dirty_since: Option<Instant>,
    last_change: Instant,
    timer: bool,
    save_failure_shown: bool,
    /// The newest position of each tab, with the key of its document.
    tabs: BTreeMap<u64, (String, ReadingPosition)>,
    /// Positions to restore once the tab's document has loaded.
    resume: BTreeMap<u64, ReadingPosition>,
    /// Positions of the restored tabs, by document key, used once.
    session_positions: BTreeMap<String, ReadingPosition>,
    restore: Restore,
    /// The update health check: no restore, and the saved session is kept.
    health: bool,
    /// The command-line documents (RS-7).
    startup_paths: Vec<PathBuf>,
    /// The existence check's answer: one flag per saved tab.
    restore_result: Option<mpsc::Receiver<Vec<bool>>>,
    /// A bookmark to show once its document opens (COL-4), by document
    /// key, with the time of the request.
    anchors: BTreeMap<String, (String, Instant)>,
    /// The saved position of the restored right pane (SBS-6), used once.
    pane_position: Option<ReadingPosition>,
}

/// A bookmark request older than this is not applied: its document did not
/// open (missing file, failed render).
const ANCHOR_REQUEST_LIFETIME: Duration = Duration::from_secs(30);

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Runs `work` on the reading state; `None` before `install` or while
/// another call uses it (never the case: no function here calls out while
/// it holds the cell).
fn with_shell<R>(work: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut shell| shell.as_mut().map(work))
    })
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// `run`, after the window exists and before `initialize`: loads the file.
/// `health` is the update health check; `startup_paths` the command-line
/// documents.
pub(super) fn install(hwnd: HWND, health: bool, startup_paths: &[PathBuf]) {
    let file = super::settings_bridge::settings_path()
        .map(|settings| reading_state_store::reading_state_path(&settings));
    let loaded = file.as_deref().map(reading_state_store::load);
    let (state, writable, load_notice) = match loaded {
        Some(loaded) => (loaded.state, loaded.writable, loaded.notice),
        None => (ReadingState::new(), false, None),
    };
    let shell = Shell {
        window: hwnd.0 as isize,
        file,
        writable,
        state,
        load_notice,
        dirty_since: None,
        last_change: Instant::now(),
        timer: false,
        save_failure_shown: false,
        tabs: BTreeMap::new(),
        resume: BTreeMap::new(),
        session_positions: BTreeMap::new(),
        restore: Restore::Idle,
        health,
        startup_paths: startup_paths.to_vec(),
        restore_result: None,
        anchors: BTreeMap::new(),
        pane_position: None,
    };
    SHELL.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = Some(shell);
        }
    });
}

/// The end of `initialize`: the menu check, a load notice, and the restore
/// of the saved tabs (off the UI thread).
pub(super) fn start_restore(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    sync_menu(hwnd);
    if let Some(notice) = with_shell(|shell| shell.load_notice.take()).flatten() {
        diagnostic(state, notice, DiagnosticSeverity::Warning);
    }
    let paths = with_shell(|shell| {
        if shell.health || !shell.state.restore_tabs() || shell.state.session().is_empty() {
            shell.restore = Restore::Done;
            return None;
        }
        shell.restore = Restore::Checking;
        let session = shell.state.session();
        // The right pane's document is checked last (SBS-6).
        Some(
            session
                .tabs()
                .iter()
                .map(|tab| PathBuf::from(tab.path()))
                .chain(session.split().map(|split| PathBuf::from(split.path())))
                .collect::<Vec<_>>(),
        )
    })
    .flatten();
    let Some(paths) = paths else {
        return;
    };
    let (sender, receiver) = mpsc::channel();
    let window = hwnd.0 as isize;
    let started = std::thread::Builder::new()
        .name("marknexia-session-check".to_owned())
        .spawn(move || {
            let _ = sender.send(check_paths(&paths));
            // SAFETY: a post without pointers; after the window is gone the
            // post just fails.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut std::ffi::c_void)),
                    WM_READING_WAKE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        })
        .is_ok();
    with_shell(|shell| {
        if started {
            shell.restore_result = Some(receiver);
        } else {
            shell.restore = Restore::Done;
        }
    });
}

/// One flag per path: true when it is an existing file. Each path is
/// checked on its own thread, so one slow path does not hold the others;
/// a path without an answer by [`RESTORE_DEADLINE`] counts as missing (its
/// thread ends on its own later).
fn check_paths(paths: &[PathBuf]) -> Vec<bool> {
    let (sender, answers) = mpsc::channel();
    for (index, path) in paths.iter().enumerate() {
        let sender = sender.clone();
        let path = path.clone();
        let _ = std::thread::Builder::new()
            .name("marknexia-session-probe".to_owned())
            .spawn(move || {
                let _ = sender.send((index, path.is_file()));
            });
    }
    drop(sender);
    let deadline = Instant::now() + RESTORE_DEADLINE;
    let mut exists = vec![false; paths.len()];
    let mut answered = 0;
    while answered < paths.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        match answers.recv_timeout(left) {
            Ok((index, found)) => {
                exists[index] = found;
                answered += 1;
            }
            Err(_) => break,
        }
    }
    exists
}

/// `window_proc`, before the chrome: the menu item, the wake-ups and the
/// end of the Windows session.
pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_COMMAND if wparam.0 & 0xffff == MENU_RESTORE_TABS && (wparam.0 >> 16) & 0xffff == 0 => {
            toggle_restore(hwnd);
            Some(LRESULT(0))
        }
        // Both only wake the loop; `tick` does the work.
        WM_READING_WAKE => Some(LRESULT(0)),
        WM_TIMER if wparam.0 == SAVE_TIMER => Some(LRESULT(0)),
        // Windows ends the session: the process can end without
        // WM_DESTROY, so save now. The default handling still runs.
        WM_ENDSESSION if wparam.0 != 0 => {
            // SAFETY: this thread's own window; a scoped strong handle.
            if let Some(state) = unsafe { app_state_handle(hwnd) } {
                save_on_exit(&state);
            }
            None
        }
        _ => None,
    }
}

/// The tail of the message loop: applies the restore result, restores
/// positions of loaded documents, and saves when a change is due.
pub(super) fn tick(hwnd: HWND) {
    // SAFETY: this thread's own window; a scoped strong handle.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let ready = shell_free(&state) && state.try_borrow().is_ok_and(|s| !s.webview_checked_out);
    if ready {
        let result = with_shell(|shell| {
            let answer = shell.restore_result.as_ref()?.try_recv().ok()?;
            shell.restore_result = None;
            Some(answer)
        })
        .flatten();
        if let Some(exists) = result {
            apply_restore(hwnd, &state, &exists);
        }
        resume_loaded(&state);
    } else if with_shell(|shell| shell.restore_result.is_some()).unwrap_or(false) {
        // Busy: wake the loop again, so a waiting result is not stranded.
        // SAFETY: a post to this thread's own window; no pointers.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_READING_WAKE, WPARAM(0), LPARAM(0)) };
    }
    let failure = with_shell(|shell| {
        let due = shell.dirty_since.is_some_and(|since| {
            shell.last_change.elapsed() >= SAVE_DELAY || since.elapsed() >= SAVE_MAX_DELAY
        });
        let failure = if due { flush(shell) } else { None };
        if shell.dirty_since.is_none() && shell.timer {
            shell.timer = false;
            // SAFETY: stops this thread's own timer.
            let _ = unsafe { KillTimer(Some(hwnd), SAVE_TIMER) };
        }
        failure
    })
    .flatten();
    if let Some(failure) = failure {
        diagnostic(&state, failure, DiagnosticSeverity::Warning);
    }
}

/// Writes the state when it changed. Returns a message for the first
/// failure only, so a broken disk does not repeat it every few seconds.
fn flush(shell: &mut Shell) -> Option<String> {
    shell.dirty_since?;
    shell.dirty_since = None;
    let file = shell.file.as_deref().filter(|_| shell.writable)?;
    match reading_state_store::save(file, &shell.state) {
        Ok(()) => {
            shell.save_failure_shown = false;
            None
        }
        Err(error) if !shell.save_failure_shown => {
            shell.save_failure_shown = true;
            Some(format!("Reading progress could not be saved ({error})."))
        }
        Err(_) => None,
    }
}

/// Marks a change and starts the save timer.
fn changed(shell: &mut Shell) {
    let now = Instant::now();
    shell.last_change = now;
    shell.dirty_since.get_or_insert(now);
    if !shell.timer {
        shell.timer = true;
        let window = HWND(shell.window as *mut std::ffi::c_void);
        // SAFETY: a timer on this thread's own window; it only posts
        // WM_TIMER, which wakes the message loop.
        let _ = unsafe {
            SetTimer(
                Some(window),
                SAVE_TIMER,
                u32::try_from(SAVE_DELAY.as_millis()).unwrap_or(2_000),
                None,
            )
        };
    }
}

/// `chrome::filter_render_outcome`: `path` now shows in `tab`. `open` is
/// true for a document opened in the tab (not a followed link, back or
/// forward): its saved position is restored once the page has loaded.
pub(super) fn document_shown(tab: u64, path: &Path, open: bool) {
    let text = path.to_string_lossy();
    with_shell(|shell| {
        if shell.state.record_open(&text, now_seconds()) {
            changed(shell);
        }
        shell.resume.remove(&tab);
        if !open {
            return;
        }
        // The restored right pane resumes where it was (SBS-6).
        if tab == crate::split::PANE_TAB_ID
            && let Some(position) = shell.pane_position.take()
        {
            if !position.is_start() {
                shell.resume.insert(tab, position);
            }
            return;
        }
        let Some(key) = document_key(&text) else {
            return;
        };
        // A bookmark the reader chose comes first (COL-4).
        let bookmark = shell
            .anchors
            .remove(&key)
            .filter(|(_, requested)| requested.elapsed() < ANCHOR_REQUEST_LIFETIME)
            .map(|(anchor, _)| ReadingPosition::new(0, 0, Some(&anchor), 0));
        if let Some(position) = bookmark {
            shell.session_positions.remove(&key);
            shell.resume.insert(tab, position);
            return;
        }
        let position = shell
            .session_positions
            .remove(&key)
            .or_else(|| shell.state.position(&text).cloned())
            .filter(|position| !position.is_start());
        if let Some(position) = position {
            shell.resume.insert(tab, position);
        }
    });
}

/// `chrome/links.rs`: the reader scrolled the current document of `tab`.
pub(super) fn scrolled(tab: u64, path: &Path, position: ReadingPosition) {
    let text = path.to_string_lossy();
    let Some(key) = document_key(&text) else {
        return;
    };
    with_shell(|shell| {
        // The reader moved before the saved position could be applied.
        shell.resume.remove(&tab);
        shell.tabs.insert(tab, (key, position.clone()));
        if shell.state.record_position(&text, position, now_seconds()) {
            changed(shell);
        }
    });
}

/// The library (COL-3, COL-5): up to `limit` documents, the most recently
/// opened first, as (path, share read).
pub(super) fn recent_documents(limit: usize) -> Vec<(String, Option<u8>)> {
    with_shell(|shell| {
        shell
            .state
            .recent_documents(limit)
            .into_iter()
            .map(|record| (record.path().to_owned(), record.progress()))
            .collect()
    })
    .unwrap_or_default()
}

/// The library (COL-5): every document with a reading position, the most
/// recently read first, as (path, share read).
pub(super) fn reading_progress() -> Vec<(String, u8)> {
    with_shell(|shell| {
        let mut records: Vec<_> = shell
            .state
            .documents()
            .iter()
            .filter_map(|record| Some((record.last_read(), record.path(), record.progress()?)))
            .collect();
        records.sort_by_key(|(read, _, _)| std::cmp::Reverse(*read));
        records
            .into_iter()
            .map(|(_, path, progress)| (path.to_owned(), progress))
            .collect()
    })
    .unwrap_or_default()
}

/// The library's Remove (COL-5): forgets the record of `path` (its recent
/// entry and its reading position). Returns whether there was one.
pub(super) fn forget(path: &str) -> bool {
    with_shell(|shell| {
        let forgotten = shell.state.forget(path);
        if forgotten {
            changed(shell);
        }
        forgotten
    })
    .unwrap_or(false)
}

/// The heading the reader is in, in `tab` showing `path` (COL-4): the
/// anchor of the newest scroll report, else of the saved position.
pub(super) fn current_anchor(tab: u64, path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let key = document_key(&text)?;
    with_shell(|shell| {
        shell
            .tabs
            .get(&tab)
            .filter(|(tab_key, _)| *tab_key == key)
            .map(|(_, position)| position.clone())
            .or_else(|| shell.state.position(&text).cloned())
            .and_then(|position| position.anchor().map(str::to_owned))
    })
    .flatten()
}

/// A bookmark jump (COL-4): when `path` next opens in a tab (within
/// [`ANCHOR_REQUEST_LIFETIME`]), it shows `anchor` instead of its saved
/// position, through the same restore as the saved positions.
pub(super) fn request_anchor(path: &Path, anchor: &str) {
    let Some(key) = document_key(&path.to_string_lossy()) else {
        return;
    };
    with_shell(|shell| {
        shell
            .anchors
            .insert(key, (anchor.to_owned(), Instant::now()));
    });
}

/// The request of [`request_anchor`] is not needed: the document was
/// already open and scrolled.
pub(super) fn cancel_anchor(path: &Path) {
    if let Some(key) = document_key(&path.to_string_lossy()) {
        with_shell(|shell| shell.anchors.remove(&key));
    }
}

/// Restores the saved positions of the documents that have loaded.
fn resume_loaded(state: &Rc<RefCell<AppState>>) {
    let pending: Vec<(u64, ReadingPosition)> = with_shell(|shell| {
        shell
            .resume
            .iter()
            .map(|(tab, position)| (*tab, position.clone()))
            .collect()
    })
    .unwrap_or_default();
    if pending.is_empty() {
        return;
    }
    let Some(session) = super::take_session(state) else {
        return;
    };
    let mut done = Vec::new();
    for (tab, position) in pending {
        match session.host(tab) {
            Some(host) if host.document_loaded() => {
                let _ = host.restore_reading_position(
                    position.anchor(),
                    position.anchor_part(),
                    position.ratio(),
                );
                done.push(tab);
            }
            Some(_) => {}
            // The controller is being created for the tab's document.
            None if session.has_document(tab) => {}
            // The tab closed or lost its controller.
            None => done.push(tab),
        }
    }
    super::restore_session(state, session);
    with_shell(|shell| {
        for tab in done {
            shell.resume.remove(&tab);
        }
    });
}

/// The existence check finished: opens the saved tabs whose files exist,
/// in their saved order, then selects the right tab (RS-7). The caller
/// checked that the shell is free; no borrow is held across
/// `open_document`.
fn apply_restore(hwnd: HWND, state: &Rc<RefCell<AppState>>, exists: &[bool]) {
    let Some((session, startup_paths)) =
        with_shell(|shell| (shell.state.session().clone(), shell.startup_paths.clone()))
    else {
        return;
    };
    // A document the reader opened while the check ran stays active.
    let reader_tab = {
        let Ok(borrowed) = state.try_borrow() else {
            return;
        };
        let active = borrowed
            .portable
            .try_borrow()
            .ok()
            .and_then(|app| app.active_tab());
        active
            .map(|tab| tab.get())
            .filter(|tab| borrowed.chrome.has_document(*tab))
    };
    let startup_keys: Vec<String> = startup_paths
        .iter()
        .filter_map(|path| document_key(&path.to_string_lossy()))
        .collect();
    let mut missing = 0_usize;
    let mut opened = 0_usize;
    for (index, tab) in session.tabs().iter().enumerate() {
        if !exists.get(index).copied().unwrap_or(false) {
            missing += 1;
            continue;
        }
        let key = document_key(tab.path());
        if key.as_ref().is_some_and(|key| startup_keys.contains(key)) {
            // Already open from the command line.
            continue;
        }
        opened += 1;
        if let (Some(position), Some(key)) = (tab.position(), document_key(tab.path())) {
            let position = position.clone();
            with_shell(|shell| shell.session_positions.insert(key, position));
        }
        super::open_document(hwnd, PathBuf::from(tab.path()));
    }
    let select = startup_paths.first().cloned().or_else(|| {
        if reader_tab.is_some() {
            return None;
        }
        session
            .active()
            .filter(|index| exists.get(*index).copied().unwrap_or(false))
            .and_then(|index| session.tabs().get(index))
            .map(|tab| PathBuf::from(tab.path()))
    });
    // Nothing was restored: leave the active tab and the keyboard focus as
    // they are (the restore finishes late and must not move focus).
    if opened > 0 {
        if let Some(path) = select {
            super::input::select_open_document(hwnd, state, &path);
        } else if let Some(tab) = reader_tab {
            let _ = super::select_tab_id(hwnd, tab, false);
        }
    }
    // The right pane last, so the left pane shows the selected tab (SBS-6).
    if let Some(split) = session.split() {
        if exists.get(session.tabs().len()).copied().unwrap_or(false) {
            let position = split.position().cloned();
            with_shell(|shell| shell.pane_position = position);
            super::split::restore(
                hwnd,
                state,
                Path::new(split.path()),
                split.ratio(),
                split.sync_scroll(),
                split.right_focused(),
            );
        } else {
            missing += 1;
        }
    }
    with_shell(|shell| shell.restore = Restore::Done);
    if missing > 0 {
        diagnostic(state, missing_notice(missing), DiagnosticSeverity::Info);
    }
}

/// The notice for saved tabs that were not restored.
fn missing_notice(missing: usize) -> String {
    if missing == 1 {
        "1 saved tab was not restored: its file is missing or could not be reached.".to_owned()
    } else {
        format!(
            "{missing} saved tabs were not restored: their files are missing or could not be reached."
        )
    }
}

/// Shows `message` in the diagnostics bar, which announces it to assistive
/// technology (UI Automation notification).
fn diagnostic(state: &Rc<RefCell<AppState>>, message: String, severity: DiagnosticSeverity) {
    if let Ok(mut state) = state.try_borrow_mut() {
        state.chrome.diagnostic(message, severity);
    }
}

/// Settings > Restore open tabs at start.
fn toggle_restore(hwnd: HWND) {
    // SAFETY: this thread's own window; a scoped strong handle.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    if !shell_free(&state) {
        // A menu command dispatched inside an outer frame: try again from
        // the message loop.
        let command = WPARAM(MENU_RESTORE_TABS);
        // SAFETY: a post to this thread's own window; no pointers.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_COMMAND, command, LPARAM(0)) };
        return;
    }
    let Some((enabled, failure)) = with_shell(|shell| {
        let enabled = !shell.state.restore_tabs();
        shell.state.set_restore_tabs(enabled);
        if !enabled {
            // Nothing is kept for a restore that is off (RS-8).
            shell.state.set_session(Session::default());
        }
        changed(shell);
        // A choice is saved at once.
        (enabled, flush(shell))
    }) else {
        return;
    };
    sync_menu(hwnd);
    diagnostic(
        &state,
        (if enabled {
            RESTORE_ON_NOTICE
        } else {
            RESTORE_OFF_NOTICE
        })
        .to_owned(),
        DiagnosticSeverity::Info,
    );
    if let Some(failure) = failure {
        diagnostic(&state, failure, DiagnosticSeverity::Warning);
    }
}

/// The check mark of the menu item follows the choice.
fn sync_menu(hwnd: HWND) {
    let enabled = with_shell(|shell| shell.state.restore_tabs()).unwrap_or(true);
    // SAFETY: the menu of this thread's own window.
    unsafe {
        // The menu strip keeps the bar while it is detached (UI-36).
        if let Some(menu) = super::menu_strip::bar_menu(hwnd) {
            let check = if enabled { MF_CHECKED } else { MF_UNCHECKED };
            CheckMenuItem(menu, MENU_RESTORE_TABS as u32, (MF_BYCOMMAND | check).0);
        }
    }
}

/// `close_state` and `WM_ENDSESSION`: records the open tabs (when the
/// restore is on and no restore is still in flight) and saves now.
pub(super) fn save_on_exit(state: &Rc<RefCell<AppState>>) {
    let tabs = capture_tabs(state);
    let split = super::split::snapshot(state);
    let failure = with_shell(|shell| {
        let keep = shell.health || shell.restore == Restore::Checking;
        if !keep && let Some((tabs, active)) = tabs {
            let session = if shell.state.restore_tabs() {
                let tabs: Vec<SessionTab> = tabs
                    .into_iter()
                    .filter_map(|(tab, path)| {
                        let text = path.to_string_lossy();
                        let key = document_key(&text)?;
                        let position = shell
                            .tabs
                            .get(&tab)
                            .filter(|(tab_key, _)| *tab_key == key)
                            .map(|(_, position)| position.clone())
                            .or_else(|| shell.state.position(&text).cloned());
                        SessionTab::new(&text, position)
                    })
                    .collect();
                // The right pane, with its newest position (SBS-6).
                let split = split.and_then(|(path, ratio, sync, right_focused)| {
                    let text = path.to_string_lossy();
                    let key = document_key(&text)?;
                    let position = shell
                        .tabs
                        .get(&crate::split::PANE_TAB_ID)
                        .filter(|(tab_key, _)| *tab_key == key)
                        .map(|(_, position)| position.clone())
                        .or_else(|| shell.state.position(&text).cloned());
                    SplitSession::new(&text, position, ratio, sync, right_focused)
                });
                Session::new(tabs, active).with_split(split)
            } else {
                Session::default()
            };
            if shell.state.set_session(session) {
                changed(shell);
            }
        }
        flush(shell)
    })
    .flatten();
    // The window is closing: a failure can only go to the debug stream.
    if let Some(failure) = failure {
        eprintln!("marknexia: {failure}");
    }
}

/// The document tabs in tab order, as (tab, path), and the index of the
/// active one among them. `None` when the state cannot be read.
#[allow(clippy::type_complexity)]
fn capture_tabs(state: &Rc<RefCell<AppState>>) -> Option<(Vec<(u64, PathBuf)>, Option<usize>)> {
    let borrowed = state.try_borrow().ok()?;
    if borrowed.destroyed {
        return None;
    }
    let app = borrowed.portable.try_borrow().ok()?;
    let paths: BTreeMap<u64, PathBuf> = borrowed.chrome.document_tabs().into_iter().collect();
    let active = app.active_tab().map(|tab| tab.get());
    let mut tabs = Vec::new();
    let mut active_index = None;
    for tab in app.tabs().tabs() {
        let id = tab.id().get();
        if let Some(path) = paths.get(&id) {
            if Some(id) == active {
                active_index = Some(tabs.len());
            }
            tabs.push((id, path.clone()));
        }
    }
    Some((tabs, active_index))
}
