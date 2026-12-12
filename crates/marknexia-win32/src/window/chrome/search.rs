//! View > Search documents (Ctrl+Shift+F, Rust edition only). Decision
//! record: `compat/decisions/full-text-search.md` (FTS-1 to FTS-12).
//!
//! A system dialog box from an in-memory template, like Reading
//! preferences: native keyboard handling (Tab and Shift+Tab through every
//! control, access keys, Enter, Esc), UI Automation names from the label
//! before each control and from the button and check box texts, system
//! colors (high contrast included) and the system focus rectangle.
//!
//! Searching never blocks the UI thread: the index refresh and the search
//! run on a worker thread, which posts its progress and its result to the
//! dialog. A new search cancels the one before; closing the dialog cancels
//! the running one. The index (`marknexia_core::full_text::FullTextIndex`)
//! lives for the process and is only ever locked by worker threads, so a
//! later search reads only the files that changed.
//!
//! Enter in the query box (or the Search button) searches; Enter or a
//! double-click on a result (or the Open button) opens the document at the
//! result's heading. File text appears only in native controls; the only
//! value passed on to the web view is the heading anchor.

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use marknexia_core::{
    full_text::{
        FullTextIndex, MAX_QUERY_CHARS, Query, SearchOptions, SearchOutcome, SearchResult,
    },
    search_history::SearchHistory,
};
use marknexia_files::{
    full_text_walk::{RefreshReport, WalkLimits, refresh_index},
    search_history_store,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        UI::{
            Controls::{
                ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
                LIST_VIEW_ITEM_FLAGS, LIST_VIEW_ITEM_STATE_FLAGS, LVCOLUMNW, LVCOLUMNW_MASK,
                LVITEMW, NMHDR,
            },
            Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus},
            WindowsAndMessaging::{
                EndDialog, GWLP_USERDATA, GetClientRect, GetDlgItem, GetWindowLongPtrW,
                GetWindowTextLengthW, GetWindowTextW, PostMessageW, SendMessageW,
                SetWindowLongPtrW, SetWindowTextW, WM_APP, WM_COMMAND, WM_DESTROY, WM_INITDIALOG,
                WM_NOTIFY,
            },
        },
    },
    core::{HSTRING, PWSTR},
};

use super::{
    dialogs::{
        BUTTON, BUTTON_HEIGHT, CLASS_BUTTON, CLASS_STATIC, DEFAULT_BUTTON, Template, WS_CHILD,
        WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    },
    open_at, state_of,
};
use crate::library_search::{
    EMPTY_QUERY_TEXT, NO_FOLDERS_TEXT, SEARCH_TITLE, ScopeChoice, SearchContext, indexing_text,
    outcome_text, result_columns, result_fragment,
};

/// Control ids; the AutomationId of a dialog control is its id. Enter
/// sends the default button's id, 1 (`IDOK`); Esc sends 2 (`IDCANCEL`).
pub(super) const ID_SEARCH: u16 = 1;
pub(super) const ID_CLOSE: u16 = 2;
pub(super) const ID_QUERY: u16 = 401;
pub(super) const ID_SCOPE: u16 = 402;
pub(super) const ID_HEADINGS: u16 = 403;
pub(super) const ID_WHOLE_WORDS: u16 = 404;
pub(super) const ID_MATCH_CASE: u16 = 405;
pub(super) const ID_STATUS: u16 = 406;
pub(super) const ID_RESULTS: u16 = 407;
pub(super) const ID_OPEN: u16 = 408;

/// A worker posted progress or a result to the dialog.
const WM_SEARCH_JOB: u32 = WM_APP + 0x51;

const CLASS_COMBOBOX: u16 = 0x0085;
const CBS_DROPDOWN: u32 = 0x2;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CBS_AUTOHSCROLL: u32 = 0x40;
const BS_AUTOCHECKBOX: u32 = 0x3;
const SS_NOPREFIX: u32 = 0x80;
const WS_BORDER: u32 = 0x0080_0000;
const WS_DISABLED: u32 = 0x0800_0000;
/// A label keeps its `&` access key: Alt plus the key focuses the control
/// after it.
const LABEL: u32 = WS_CHILD | WS_VISIBLE;
const STATUS: u32 = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
const QUERY_BOX: u32 =
    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWN | CBS_AUTOHSCROLL;
const LIST: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST;
const CHECK_BOX: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX;
const LVS_REPORT: u32 = 0x1;
const LVS_SINGLESEL: u32 = 0x4;
const LVS_SHOWSELALWAYS: u32 = 0x8;
const RESULTS: u32 =
    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS;

const CB_LIMITTEXT: u32 = 0x0141;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_RESETCONTENT: u32 = 0x014B;
const CB_SETCURSEL: u32 = 0x014E;
const CBN_SELCHANGE: usize = 1;
const BN_CLICKED: usize = 0;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: isize = 1;
const WM_SETREDRAW: u32 = 0x000B;
const WM_CHANGEUISTATE: u32 = 0x0127;
const UIS_CLEAR: usize = 2;
const UISF_HIDEFOCUS: usize = 1;
const UISF_HIDEACCEL: usize = 2;
const LVM_DELETEALLITEMS: u32 = 0x1009;
const LVM_GETNEXTITEM: u32 = 0x100C;
const LVM_SETCOLUMNWIDTH: u32 = 0x101E;
const LVM_SETITEMSTATE: u32 = 0x102B;
const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = 0x1036;
const LVM_INSERTITEMW: u32 = 0x104D;
const LVM_INSERTCOLUMNW: u32 = 0x1061;
const LVM_SETITEMTEXTW: u32 = 0x1074;
const LVS_EX_FULLROWSELECT: isize = 0x20;
const LVS_EX_LABELTIP: isize = 0x4000;
const LVS_EX_DOUBLEBUFFER: isize = 0x0001_0000;
const LVNI_SELECTED: isize = 0x2;
const LVN_ITEMCHANGED: u32 = (-101_i32) as u32;
const LVN_ITEMACTIVATE: u32 = (-114_i32) as u32;
const LVCF_WIDTH: u32 = 0x2;
const LVCF_TEXT: u32 = 0x4;
const LVCF_SUBITEM: u32 = 0x8;
const LVIF_TEXT: u32 = 0x1;
const LVIS_FOCUSED: u32 = 0x1;
const LVIS_SELECTED: u32 = 0x2;
const LVSCW_AUTOSIZE_USEHEADER: isize = -2;

/// The result columns, with their share of the list width in percent.
const COLUMNS: [(&str, i32); 3] = [("Document", 28), ("Heading", 24), ("Match", 48)];

/// What the dialog remembers between openings in this session.
#[derive(Clone, Debug, Default)]
struct Remembered {
    query: String,
    options: SearchOptions,
    scope: String,
}

/// The history and where it is saved.
struct HistoryFile {
    history: SearchHistory,
    path: Option<PathBuf>,
    writable: bool,
}

thread_local! {
    static REMEMBERED: RefCell<Remembered> = RefCell::new(Remembered::default());
    static HISTORY: RefCell<Option<HistoryFile>> = const { RefCell::new(None) };
}

/// The process-wide index. Only worker threads lock it.
fn index() -> Arc<Mutex<FullTextIndex>> {
    static INDEX: OnceLock<Arc<Mutex<FullTextIndex>>> = OnceLock::new();
    Arc::clone(INDEX.get_or_init(|| Arc::new(Mutex::new(FullTextIndex::default()))))
}

enum JobMessage {
    Progress(usize),
    Done(Box<(SearchOutcome, RefreshReport)>),
    Failed,
}

/// The dialog's data, shared by reference with the dialog procedure. The
/// procedure only borrows it briefly and never across a control message.
struct Dialog {
    state: RefCell<DialogState>,
}

struct DialogState {
    context: SearchContext,
    roots: Vec<PathBuf>,
    choices: Vec<ScopeChoice>,
    results: Vec<SearchResult>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    alive: Arc<AtomicBool>,
    sender: mpsc::Sender<(u64, JobMessage)>,
    receiver: mpsc::Receiver<(u64, JobMessage)>,
    /// The result to open after the dialog closes.
    chosen: Option<SearchResult>,
    remembered: Remembered,
    /// True once a search ran, so option changes search again.
    searched: bool,
}

impl DialogState {
    fn cancel_job(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

/// Opens the dialog. The caller holds no `AppState` borrow (chrome actions
/// run from the message loop); the dialog runs a nested modal loop.
pub(super) fn show(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let (context, settings_path) = {
        let Ok(app) = state.try_borrow() else {
            return;
        };
        let chrome = &app.chrome;
        let document = super::active_tab(&state).and_then(|tab| {
            chrome
                .locations
                .get(&tab)
                .map(|location| location.path().to_path_buf())
        });
        (
            SearchContext {
                library: chrome.library_paths(),
                repository: chrome.repository_root.clone(),
                document,
            },
            chrome
                .store
                .as_ref()
                .map(|store| store.path().to_path_buf()),
        )
    };
    drop(state);
    load_history(settings_path.as_deref());

    let classes = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES,
    };
    // SAFETY: registers the list view class for this process; no pointers
    // are kept.
    let _ = unsafe { InitCommonControlsEx(&classes) };

    let (sender, receiver) = mpsc::channel();
    let roots = context.index_roots();
    let choices = context.scope_choices();
    let dialog = Dialog {
        state: RefCell::new(DialogState {
            context,
            roots,
            choices,
            results: Vec::new(),
            generation: 0,
            cancel: None,
            alive: Arc::new(AtomicBool::new(true)),
            sender,
            receiver,
            chosen: None,
            remembered: REMEMBERED.with(|remembered| remembered.borrow().clone()),
            searched: false,
        }),
    };
    let template = template();
    let parameter = std::ptr::from_ref(&dialog) as isize;
    // SAFETY: `dialog` outlives the modal call; the procedure reads it only
    // during the call (workers hold only the channel and flags).
    let _ = unsafe { template.run_with(hwnd, Some(search_proc), parameter) };
    let mut data = dialog.state.into_inner();
    data.cancel_job();
    data.alive.store(false, Ordering::Release);
    REMEMBERED.with(|remembered| *remembered.borrow_mut() = data.remembered.clone());
    if let Some(result) = data.chosen.take() {
        open_at(hwnd, result.path.clone(), result_fragment(&result));
    }
}

/// Loads the history file once per session (it is small and local, next
/// to the settings file).
fn load_history(settings_path: Option<&std::path::Path>) {
    HISTORY.with(|history| {
        let mut history = history.borrow_mut();
        if history.is_some() {
            return;
        }
        let path = settings_path.map(search_history_store::search_history_path);
        let loaded = path.as_deref().map(search_history_store::load).map_or(
            (SearchHistory::new(), false),
            |loaded| {
                if let Some(notice) = loaded.notice {
                    eprintln!("marknexia: {notice}");
                }
                (loaded.history, loaded.writable)
            },
        );
        *history = Some(HistoryFile {
            history: loaded.0,
            path,
            writable: loaded.1,
        });
    });
}

fn history_entries() -> Vec<String> {
    HISTORY.with(|history| {
        history
            .borrow()
            .as_ref()
            .map(|file| file.history.queries().to_vec())
            .unwrap_or_default()
    })
}

/// Records `query`; returns the file to write and its new contents when
/// the history changed and may be saved.
fn record_history(query: &str) -> Option<(PathBuf, SearchHistory)> {
    HISTORY.with(|history| {
        let mut history = history.borrow_mut();
        let file = history.as_mut()?;
        if !file.history.record(query) || !file.writable {
            return None;
        }
        file.path.clone().map(|path| (path, file.history.clone()))
    })
}

fn template() -> Template {
    // Dialog units.
    let mut template = Template::new(SEARCH_TITLE, 380, 276);
    template.item(LABEL, 7, 9, 62, 10, 0xFFFF, CLASS_STATIC, "Search &for");
    template.item(QUERY_BOX, 72, 7, 301, 140, ID_QUERY, CLASS_COMBOBOX, "");
    template.item(LABEL, 7, 27, 62, 10, 0xFFFF, CLASS_STATIC, "&Look in");
    template.item(LIST, 72, 25, 301, 140, ID_SCOPE, CLASS_COMBOBOX, "");
    template.item(
        CHECK_BOX,
        72,
        43,
        86,
        14,
        ID_HEADINGS,
        CLASS_BUTTON,
        "&Headings only",
    );
    template.item(
        CHECK_BOX,
        162,
        43,
        86,
        14,
        ID_WHOLE_WORDS,
        CLASS_BUTTON,
        "&Whole words",
    );
    template.item(
        CHECK_BOX,
        252,
        43,
        86,
        14,
        ID_MATCH_CASE,
        CLASS_BUTTON,
        "Match &case",
    );
    template.item(
        DEFAULT_BUTTON,
        72,
        61,
        70,
        BUTTON_HEIGHT,
        ID_SEARCH,
        CLASS_BUTTON,
        "&Search",
    );
    template.item(STATUS, 148, 61, 225, 25, ID_STATUS, CLASS_STATIC, "");
    template.item(LABEL, 7, 92, 366, 10, 0xFFFF, CLASS_STATIC, "&Results");
    template.item_named(RESULTS, 7, 104, 366, 134, ID_RESULTS, "SysListView32", "");
    template.item(
        BUTTON | WS_DISABLED,
        233,
        244,
        68,
        BUTTON_HEIGHT,
        ID_OPEN,
        CLASS_BUTTON,
        "&Open",
    );
    template.item(
        BUTTON,
        305,
        244,
        68,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    template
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

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn window_text(window: HWND) -> String {
    // SAFETY: plain text queries on this dialog's control into a buffer
    // that outlives the calls.
    unsafe {
        let length = usize::try_from(GetWindowTextLengthW(window)).unwrap_or(0);
        let mut buffer = vec![0_u16; length + 1];
        let copied = usize::try_from(GetWindowTextW(window, &mut buffer)).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..copied.min(length)])
    }
}

fn set_text(window: HWND, text: &str) {
    // SAFETY: plain text update of this dialog's control.
    let _ = unsafe { SetWindowTextW(window, &HSTRING::from(text)) };
}

fn checked(dialog: HWND, id: u16) -> bool {
    control(dialog, id).is_some_and(|check| send(check, BM_GETCHECK, 0, 0) == BST_CHECKED)
}

fn set_checked(dialog: HWND, id: u16, value: bool) {
    if let Some(check) = control(dialog, id) {
        send(check, BM_SETCHECK, usize::from(value), 0);
    }
}

/// The dialog data stored at `WM_INITDIALOG`.
///
/// # Safety
///
/// Only called on the dialog's own thread while `show` keeps the data
/// alive (the modal call).
unsafe fn data<'a>(dialog: HWND) -> Option<&'a Dialog> {
    // SAFETY: the pointer stored at WM_INITDIALOG, or zero before it.
    unsafe { (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Dialog).as_ref() }
}

fn fill_history(dialog: HWND) {
    let Some(query) = control(dialog, ID_QUERY) else {
        return;
    };
    // Resetting the list clears the edit text: keep it.
    let text = window_text(query);
    send(query, CB_RESETCONTENT, 0, 0);
    for entry in history_entries() {
        let entry = wide(&entry);
        send(query, CB_ADDSTRING, 0, entry.as_ptr() as isize);
    }
    set_text(query, &text);
}

fn init(dialog: HWND, data: &Dialog) {
    let (labels, remembered, has_roots) = {
        let state = data.state.borrow();
        (
            state
                .choices
                .iter()
                .map(|choice| choice.label.clone())
                .collect::<Vec<_>>(),
            state.remembered.clone(),
            !state.roots.is_empty(),
        )
    };
    if let Some(query) = control(dialog, ID_QUERY) {
        send(query, CB_LIMITTEXT, MAX_QUERY_CHARS, 0);
        fill_history(dialog);
        set_text(query, &remembered.query);
    }
    if let Some(scope) = control(dialog, ID_SCOPE) {
        for label in &labels {
            let label = wide(label);
            send(scope, CB_ADDSTRING, 0, label.as_ptr() as isize);
        }
        let position = labels
            .iter()
            .position(|label| *label == remembered.scope)
            .unwrap_or(0);
        send(scope, CB_SETCURSEL, position, 0);
    }
    set_checked(dialog, ID_HEADINGS, remembered.options.headings_only);
    set_checked(dialog, ID_WHOLE_WORDS, remembered.options.whole_words);
    set_checked(dialog, ID_MATCH_CASE, remembered.options.match_case);
    if let Some(list) = control(dialog, ID_RESULTS) {
        let extended = LVS_EX_FULLROWSELECT | LVS_EX_LABELTIP | LVS_EX_DOUBLEBUFFER;
        send(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            extended as usize,
            extended,
        );
        let mut client = RECT::default();
        // SAFETY: plain query of this dialog's control.
        let _ = unsafe { GetClientRect(list, &mut client) };
        let width = (client.right - client.left).max(300);
        for (index, (title, share)) in COLUMNS.iter().enumerate() {
            let mut title = wide(title);
            let column = LVCOLUMNW {
                mask: LVCOLUMNW_MASK(LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM),
                cx: width * share / 100,
                pszText: PWSTR(title.as_mut_ptr()),
                iSubItem: index as i32,
                ..Default::default()
            };
            send(
                list,
                LVM_INSERTCOLUMNW,
                index,
                std::ptr::from_ref(&column) as isize,
            );
        }
    }
    if let Some(status) = control(dialog, ID_STATUS) {
        set_text(
            status,
            if has_roots {
                "Type the text, then press Enter."
            } else {
                NO_FOLDERS_TEXT
            },
        );
    }
    // Focus rectangles and access-key underlines from the start, also when
    // the dialog was opened with the mouse.
    send(
        dialog,
        WM_CHANGEUISTATE,
        UIS_CLEAR | ((UISF_HIDEFOCUS | UISF_HIDEACCEL) << 16),
        0,
    );
    // The last query searches again, so the results are back at once.
    if !remembered.query.is_empty() && has_roots {
        start_search(dialog, data, false);
    }
}

fn read_options(dialog: HWND) -> SearchOptions {
    SearchOptions {
        headings_only: checked(dialog, ID_HEADINGS),
        whole_words: checked(dialog, ID_WHOLE_WORDS),
        match_case: checked(dialog, ID_MATCH_CASE),
    }
}

fn set_status(dialog: HWND, text: &str, announce: bool) {
    if let Some(status) = control(dialog, ID_STATUS) {
        set_text(status, text);
        if announce {
            super::diagnostics::announce(status, text);
        }
    }
}

fn clear_results(dialog: HWND, data: &Dialog) {
    data.state.borrow_mut().results.clear();
    if let Some(list) = control(dialog, ID_RESULTS) {
        send(list, LVM_DELETEALLITEMS, 0, 0);
    }
    enable_open(dialog, false);
}

fn enable_open(dialog: HWND, enabled: bool) {
    if let Some(open) = control(dialog, ID_OPEN) {
        // SAFETY: plain state change of this dialog's button.
        let _ = unsafe { EnableWindow(open, enabled) };
    }
}

/// Starts a search with the dialog's current query, options and scope.
/// `record` adds the query to the history (an explicit search).
fn start_search(dialog: HWND, data: &Dialog, record: bool) {
    let text = control(dialog, ID_QUERY)
        .map(window_text)
        .unwrap_or_default();
    let options = read_options(dialog);
    let scope_position = control(dialog, ID_SCOPE)
        .map(|scope| send(scope, CB_GETCURSEL, 0, 0))
        .and_then(|position| usize::try_from(position).ok())
        .unwrap_or(0);
    let Some(query) = Query::new(&text, options) else {
        clear_results(dialog, data);
        set_status(dialog, EMPTY_QUERY_TEXT, true);
        return;
    };
    let save = if record {
        let save = record_history(query.text());
        fill_history(dialog);
        save
    } else {
        None
    };
    let job = {
        let mut state = data.state.borrow_mut();
        state.cancel_job();
        state.generation += 1;
        state.searched = true;
        let choice = state
            .choices
            .get(scope_position)
            .or_else(|| state.choices.first())
            .cloned();
        state.remembered = Remembered {
            query: query.text().to_owned(),
            options,
            scope: choice
                .as_ref()
                .map(|choice| choice.label.clone())
                .unwrap_or_default(),
        };
        if state.roots.is_empty() {
            None
        } else {
            let cancel = Arc::new(AtomicBool::new(false));
            state.cancel = Some(Arc::clone(&cancel));
            Some(Job {
                generation: state.generation,
                roots: state.roots.clone(),
                scope: choice.map_or(crate::library_search::SearchScope::All, |choice| {
                    choice.scope
                }),
                query,
                cancel,
                alive: Arc::clone(&state.alive),
                sender: state.sender.clone(),
                dialog: dialog.0 as isize,
                save,
            })
        }
    };
    clear_results(dialog, data);
    let Some(job) = job else {
        set_status(dialog, NO_FOLDERS_TEXT, true);
        return;
    };
    set_status(dialog, &indexing_text(0), false);
    let started = std::thread::Builder::new()
        .name("marknexia-search".to_owned())
        .spawn(move || job.run())
        .is_ok();
    if !started {
        set_status(dialog, "The search could not start.", true);
    }
}

/// One search on a worker thread.
struct Job {
    generation: u64,
    roots: Vec<PathBuf>,
    scope: crate::library_search::SearchScope,
    query: Query,
    cancel: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    sender: mpsc::Sender<(u64, JobMessage)>,
    /// The dialog window (an `HWND` is not `Send`).
    dialog: isize,
    /// The history file to write first.
    save: Option<(PathBuf, SearchHistory)>,
}

impl Job {
    fn post(&self, message: JobMessage) {
        if !self.alive.load(Ordering::Acquire) || self.cancel.load(Ordering::Acquire) {
            return;
        }
        if self.sender.send((self.generation, message)).is_ok() {
            // SAFETY: posts to the dialog of this process; no pointers. A
            // closed dialog has cleared `alive` first.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.dialog as *mut core::ffi::c_void)),
                    WM_SEARCH_JOB,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    fn run(self) {
        if let Some((path, history)) = &self.save
            && let Err(error) = search_history_store::save(path, history)
        {
            eprintln!("marknexia: the search history could not be saved: {error}");
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.search()));
        match outcome {
            Ok(Some(result)) => self.post(JobMessage::Done(Box::new(result))),
            Ok(None) => {}
            Err(_) => self.post(JobMessage::Failed),
        }
    }

    fn search(&self) -> Option<(SearchOutcome, RefreshReport)> {
        let index = index();
        let mut guard = match index.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // A worker failed while it held the index: start again.
                let mut guard = poisoned.into_inner();
                *guard = FullTextIndex::default();
                index.clear_poison();
                guard
            }
        };
        let cancelled = || self.cancel.load(Ordering::Acquire);
        if cancelled() {
            return None;
        }
        let mut last = 0;
        let report = refresh_index(
            &mut guard,
            &self.roots,
            &WalkLimits::default(),
            &cancelled,
            &mut |checked| {
                if checked >= last + 200 {
                    last = checked;
                    self.post(JobMessage::Progress(checked));
                }
            },
        );
        if cancelled() {
            return None;
        }
        let outcome = guard.search(&self.query, |path| self.scope.contains(path), &cancelled);
        drop(guard);
        (!cancelled()).then_some((outcome, report))
    }
}

/// Applies the messages the current worker posted.
fn drain(dialog: HWND, data: &Dialog) {
    let mut progress = None;
    let mut done = None;
    let mut failed = false;
    {
        let state = data.state.borrow();
        while let Ok((generation, message)) = state.receiver.try_recv() {
            if generation != state.generation {
                continue;
            }
            match message {
                JobMessage::Progress(checked) => progress = Some(checked),
                JobMessage::Done(result) => done = Some(*result),
                JobMessage::Failed => failed = true,
            }
        }
    }
    if failed {
        set_status(dialog, "The search failed. Try again.", true);
        return;
    }
    if let Some((outcome, report)) = done {
        show_results(dialog, data, outcome, &report);
    } else if let Some(checked) = progress {
        set_status(dialog, &indexing_text(checked), false);
    }
}

fn show_results(dialog: HWND, data: &Dialog, outcome: SearchOutcome, report: &RefreshReport) {
    let text = outcome_text(&outcome, report);
    let rows: Vec<[String; 3]> = {
        let mut state = data.state.borrow_mut();
        state.cancel = None;
        let rows = outcome
            .results
            .iter()
            .map(|result| result_columns(&state.context, &state.roots, result))
            .collect();
        state.results = outcome.results;
        rows
    };
    if let Some(list) = control(dialog, ID_RESULTS) {
        send(list, WM_SETREDRAW, 0, 0);
        send(list, LVM_DELETEALLITEMS, 0, 0);
        for (row, columns) in rows.iter().enumerate() {
            let mut first = wide(&columns[0]);
            let item = LVITEMW {
                mask: LIST_VIEW_ITEM_FLAGS(LVIF_TEXT),
                iItem: row as i32,
                pszText: PWSTR(first.as_mut_ptr()),
                ..Default::default()
            };
            let inserted = send(list, LVM_INSERTITEMW, 0, std::ptr::from_ref(&item) as isize);
            let Ok(inserted) = usize::try_from(inserted) else {
                continue;
            };
            for (column, text) in columns.iter().enumerate().skip(1) {
                let mut text = wide(text);
                let sub = LVITEMW {
                    iSubItem: column as i32,
                    pszText: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                send(
                    list,
                    LVM_SETITEMTEXTW,
                    inserted,
                    std::ptr::from_ref(&sub) as isize,
                );
            }
        }
        if !rows.is_empty() {
            // The first result is selected, so Tab then Enter opens it.
            let state = LVITEMW {
                state: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED | LVIS_FOCUSED),
                stateMask: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED | LVIS_FOCUSED),
                ..Default::default()
            };
            send(
                list,
                LVM_SETITEMSTATE,
                0,
                std::ptr::from_ref(&state) as isize,
            );
        }
        // The last column takes the rest of the width.
        send(list, LVM_SETCOLUMNWIDTH, 2, LVSCW_AUTOSIZE_USEHEADER);
        send(list, WM_SETREDRAW, 1, 0);
        // SAFETY: repaint request for this dialog's control.
        let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(list), None, true) };
    }
    enable_open(dialog, !rows.is_empty());
    set_status(dialog, &text, true);
}

fn selected_row(dialog: HWND) -> Option<usize> {
    let list = control(dialog, ID_RESULTS)?;
    usize::try_from(send(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED)).ok()
}

/// Opens the selected result: the dialog closes and `show` opens it.
fn open_selected(dialog: HWND, data: &Dialog) {
    let Some(row) = selected_row(dialog) else {
        return;
    };
    let chosen = {
        let mut state = data.state.borrow_mut();
        let chosen = state.results.get(row).cloned();
        state.chosen = chosen.clone();
        chosen
    };
    if chosen.is_some() {
        // SAFETY: ends this modal dialog.
        let _ = unsafe { EndDialog(dialog, ID_OPEN as isize) };
    }
}

fn on_command(dialog: HWND, data: &Dialog, id: u16, code: usize) -> isize {
    match (id, code) {
        (ID_SEARCH, BN_CLICKED) => {
            // Enter on a result opens it; anywhere else it searches.
            // SAFETY: reads this thread's focus.
            let focus = unsafe { GetFocus() };
            if control(dialog, ID_RESULTS) == Some(focus) && selected_row(dialog).is_some() {
                open_selected(dialog, data);
            } else {
                start_search(dialog, data, true);
            }
            1
        }
        (ID_OPEN, BN_CLICKED) => {
            open_selected(dialog, data);
            1
        }
        (ID_CLOSE, BN_CLICKED) => {
            data.state.borrow_mut().cancel_job();
            // SAFETY: ends this modal dialog.
            let _ = unsafe { EndDialog(dialog, ID_CLOSE as isize) };
            1
        }
        (ID_HEADINGS | ID_WHOLE_WORDS | ID_MATCH_CASE, BN_CLICKED) | (ID_SCOPE, CBN_SELCHANGE) => {
            // A changed option or scope searches again once a search ran.
            if data.state.borrow().searched {
                start_search(dialog, data, false);
            }
            1
        }
        _ => 0,
    }
}

fn on_notify(dialog: HWND, data: &Dialog, header: &NMHDR) -> isize {
    if header.idFrom != usize::from(ID_RESULTS) {
        return 0;
    }
    match header.code {
        LVN_ITEMACTIVATE => {
            open_selected(dialog, data);
            1
        }
        LVN_ITEMCHANGED => {
            enable_open(dialog, selected_row(dialog).is_some());
            0
        }
        _ => 0,
    }
}

unsafe extern "system" fn search_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    if message == WM_INITDIALOG {
        // SAFETY: keeps the `Dialog` pointer from `show` for the dialog's
        // lifetime (the modal call).
        unsafe { SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0) };
        // SAFETY: lParam is the `Dialog` from `show`, alive for the call.
        if let Some(data) = unsafe { (lparam.0 as *const Dialog).as_ref() } {
            init(dialog, data);
        }
        if let Some(query) = control(dialog, ID_QUERY) {
            // SAFETY: focus moves within this dialog.
            let _ = unsafe { SetFocus(Some(query)) };
        }
        // The focus was set here.
        return 0;
    }
    // SAFETY: the pointer stored at WM_INITDIALOG; `show` keeps the value
    // alive until the modal call returns.
    let Some(data) = (unsafe { data(dialog) }) else {
        return 0;
    };
    match message {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = (wparam.0 >> 16) & 0xFFFF;
            on_command(dialog, data, id, code)
        }
        WM_NOTIFY => {
            // SAFETY: WM_NOTIFY's lParam is an NMHDR for the call.
            match unsafe { (lparam.0 as *const NMHDR).as_ref() } {
                Some(header) => on_notify(dialog, data, header),
                None => 0,
            }
        }
        WM_SEARCH_JOB => {
            drain(dialog, data);
            1
        }
        WM_DESTROY => {
            if let Ok(mut state) = data.state.try_borrow_mut() {
                state.cancel_job();
                state.alive.store(false, Ordering::Release);
            }
            0
        }
        _ => 0,
    }
}
