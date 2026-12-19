//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the native editor.
//!
//! * Off by default (`EnableEditing`, EDIT-1). While it is off nothing here
//!   adds a menu item, a window or a key: every entry point returns at once.
//! * Ctrl+E (File > Edit source) opens the active document in a native
//!   multi-line edit control beside the preview, or above it in a narrow
//!   window (EDIT-2). One editor exists at a time; it belongs to one tab and
//!   shows only while that tab is active.
//! * The preview renders the editor's text through the normal render path
//!   (`RenderJob::edited`): the same renderer, sanitizer and `HostDocument`
//!   as a file (EDIT-7), after [`PREVIEW_DELAY_MS`] without typing, or at
//!   once with F5.
//! * Ctrl+S saves with the file's own encoding, byte order mark and line
//!   ending, atomically, after a check for changes on disk (EDIT-3, EDIT-4,
//!   EDIT-8, EDIT-9). Ctrl+N creates a document and F2 renames one, both in
//!   the folder of the active document (EDIT-10).
//!
//! Every entry point holds no `AppState` borrow across a dialog, `SetFocus`
//! or another call that can pump messages.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use marknexia_core::{
    contracts::DiagnosticSeverity,
    editing::{
        CloseCheck, DecodeError, EditSession, MAX_EDIT_BYTES, SavePlan, decode_document,
        new_document_name, new_document_text, renamed_file_name, stem_of,
    },
};
use marknexia_files::editing::{
    EditError, changed_on_disk, create_document, read_document, rename_document, save_document,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{
            CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
            DeleteObject, FF_DONTCARE, FW_NORMAL, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            LibraryLoader::GetModuleHandleW,
            Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy},
        },
        UI::{
            Accessibility::{
                CAccPropServices, IAccPropServices, Name_Property_GUID, PROPID_ACC_NAME,
            },
            Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT},
            WindowsAndMessaging::{
                CHILDID_SELF, CheckMenuItem, CreateWindowExW, DestroyWindow, GetSubMenu,
                GetWindowTextLengthW, GetWindowTextW, HMENU, InsertMenuW, KillTimer, MF_BYCOMMAND,
                MF_BYPOSITION, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
                OBJID_CLIENT, PostMessageW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
                SendMessageW, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_ENDSESSION, WM_KEYDOWN,
                WM_QUERYENDSESSION, WM_SETFONT, WM_TIMER, WS_CHILD, WS_TABSTOP, WS_VSCROLL,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{
    AppState, app_state_handle, dialogs, open_document, queue_render, reflow, refresh_status,
    refresh_tabs, shell_free,
};
use crate::{
    documents::tab_title,
    editing::{
        NAVIGATION_BLOCKED_NOTICE, NO_DOCUMENT_NOTICE, PREVIEW_DELAY_MS, SOURCE_PANE_NAME,
        conflict_question, created_notice, dirty_tab_title, display_name, read_only_notice,
        refused_notice, renamed_notice, saved_notice, source_font_dips, source_font_face,
        split_document_area, unsaved_question,
    },
    layout::{Dip, PixelRect},
};

/// File > Edit source (a check item while the editor is open).
pub(super) const MENU_EDIT: usize = 2240;
/// File > Save changes.
pub(super) const MENU_SAVE: usize = 2241;
/// File > New document.
pub(super) const MENU_NEW: usize = 2242;
/// File > Rename document.
pub(super) const MENU_RENAME: usize = 2243;
/// The edit control's id (its UIA AutomationId).
pub(super) const ID_SOURCE: usize = 2244;
/// The label before the edit control (see `create_control`).
const ID_SOURCE_LABEL: usize = 2245;
/// The preview debounce timer.
const PREVIEW_TIMER: usize = 0x4D58_4544;
/// Lays the window out again from the message loop.
const WM_EDITING_REFLOW: u32 = WM_APP + 0x140;
/// Asks about unsaved changes after a refused end of session (EDIT-13).
const WM_EDITING_ASK_END: u32 = WM_APP + 0x141;

const VK_E: u16 = 0x45;
const VK_N: u16 = 0x4E;
const VK_S: u16 = 0x53;
const VK_F2: u16 = 0x71;

/// `EN_CHANGE`.
const EN_CHANGE: usize = 0x0300;
/// `ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL | ES_WANTRETURN`.
const EDIT_STYLE: u32 = 0x0004 | 0x0040 | 0x0100 | 0x1000;
/// `EM_SETLIMITTEXT`.
const EM_SETLIMITTEXT: u32 = 0x00C5;
/// `EM_SETMARGINS` with `EC_LEFTMARGIN | EC_RIGHTMARGIN`.
const EM_SETMARGINS: u32 = 0x00D3;
const EC_BOTH: usize = 0x0001 | 0x0002;

/// The open editor.
struct Editor {
    parent: HWND,
    control: HWND,
    /// The label that names the control (see [`create_control`]).
    label: HWND,
    tab: u64,
    path: PathBuf,
    /// The bytes on disk when the editor read or last saved the file
    /// (EDIT-4): a save first compares the file with them.
    baseline: Vec<u8>,
    session: EditSession,
    /// The tab header without the unsaved mark.
    title: String,
    /// A change that `session` has not compared yet.
    unchecked: bool,
    /// The control's text is being set by the shell, not typed.
    loading: bool,
    font: Option<HFONT>,
    /// Keeps the UIA name annotation of the control.
    names: Option<IAccPropServices>,
}

impl Editor {
    fn dirty(&self) -> bool {
        self.unchecked || self.session.is_dirty()
    }
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static MENU_ADDED: Cell<bool> = const { Cell::new(false) };
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
    /// A shutdown block reason is set (EDIT-13).
    static BLOCKING_END: Cell<bool> = const { Cell::new(false) };
}

/// Whether `EnableEditing` is on for this run.
pub(super) fn enabled() -> bool {
    ENABLED.with(Cell::get)
}

/// chrome: called once after the menu bar exists, with the saved setting.
pub(super) fn install(hwnd: HWND, enabled: bool) {
    ENABLED.with(|cell| cell.set(enabled));
    if enabled {
        add_menu_items(hwnd);
    }
}

fn file_menu(hwnd: HWND) -> Option<HMENU> {
    let bar = super::menu_strip::bar_menu(hwnd)?;
    // SAFETY: plain query of this thread's menu.
    let file = unsafe { GetSubMenu(bar, 0) };
    (!file.is_invalid()).then_some(file)
}

/// The File menu items, after Open repository (position 2), only while
/// editing is on: the default menu is unchanged.
fn add_menu_items(hwnd: HWND) {
    if MENU_ADDED.with(Cell::get) {
        return;
    }
    let Some(file) = file_menu(hwnd) else {
        return;
    };
    // SAFETY: menu changes on this thread's own menu; the strings are static.
    unsafe {
        let items: [(usize, PCWSTR); 4] = [
            (MENU_EDIT, w!("&Edit source\tCtrl+E")),
            (MENU_SAVE, w!("Save chan&ges\tCtrl+S")),
            (MENU_NEW, w!("&New document\u{2026}\tCtrl+N")),
            (MENU_RENAME, w!("Rena&me document\u{2026}\tF2")),
        ];
        let _ = InsertMenuW(file, 2, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
        for (offset, (id, text)) in items.into_iter().enumerate() {
            let _ = InsertMenuW(
                file,
                u32::try_from(3 + offset).unwrap_or(u32::MAX),
                MF_BYPOSITION | MF_STRING,
                id,
                text,
            );
        }
    }
    MENU_ADDED.with(|cell| cell.set(true));
    sync_menu(hwnd);
}

/// The check mark of Edit source follows the editor of the active tab.
fn sync_menu(hwnd: HWND) {
    if !MENU_ADDED.with(Cell::get) {
        return;
    }
    let open = active_tab(hwnd).is_some_and(|tab| editor_tab() == Some(tab));
    if let Some(bar) = super::menu_strip::bar_menu(hwnd) {
        // SAFETY: menu change on this thread's own menu.
        unsafe {
            CheckMenuItem(
                bar,
                MENU_EDIT as u32,
                (MF_BYCOMMAND | if open { MF_CHECKED } else { MF_UNCHECKED }).0,
            );
        }
    }
}

fn editor_tab() -> Option<u64> {
    EDITOR.with(|editor| editor.borrow().as_ref().map(|editor| editor.tab))
}

fn active_tab(hwnd: HWND) -> Option<u64> {
    // SAFETY: `hwnd` is this thread's shell window.
    let state = unsafe { app_state_handle(hwnd) }?;
    let portable = crate::reentry::read(&state, |state| Rc::clone(&state.portable))?;
    crate::reentry::read(&portable, |app| {
        app.active_tab().map(crate::tabs::TabId::get)
    })
    .flatten()
}

fn control_text(control: HWND) -> String {
    // SAFETY: synchronous queries of this thread's own edit control; the
    // buffer is writable for its full length.
    unsafe {
        let length = usize::try_from(GetWindowTextLengthW(control)).unwrap_or(0);
        let mut buffer = vec![0_u16; length + 1];
        let copied = usize::try_from(GetWindowTextW(control, &mut buffer)).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..copied.min(length)])
    }
}

fn set_control_text(control: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the buffer outlives the synchronous call.
    let _ = unsafe { SetWindowTextW(control, PCWSTR(wide.as_ptr())) };
}

fn notice(hwnd: HWND, message: impl Into<String>, severity: DiagnosticSeverity) {
    // SAFETY: `hwnd` is this thread's shell window.
    if let Some(state) = unsafe { app_state_handle(hwnd) }
        && let Ok(mut guard) = state.try_borrow_mut()
    {
        guard.chrome.diagnostic(message, severity);
    }
}

/// The document path of `tab`, if it shows a file.
fn tab_path(state: &Rc<RefCell<AppState>>, tab: u64) -> Option<PathBuf> {
    crate::reentry::read(state, |state| state.chrome.tab_path(tab)).flatten()
}

/// Sets the tab header of `tab` (with or without the unsaved mark).
fn set_tab_title(state: &Rc<RefCell<AppState>>, tab: u64, title: String) {
    let Some(portable) = crate::reentry::read(state, |state| Rc::clone(&state.portable)) else {
        return;
    };
    let id = crate::reentry::read(&portable, |app| {
        app.tabs()
            .tabs()
            .iter()
            .find_map(|candidate| (candidate.id().get() == tab).then(|| candidate.id()))
    })
    .flatten();
    if let Some(id) = id
        && let Ok(mut app) = portable.try_borrow_mut()
    {
        app.rename_tab(id, title);
        drop(app);
        refresh_tabs(state, None);
    }
}

/// Shows or removes the unsaved mark of the editor's tab.
fn update_tab_mark(state: &Rc<RefCell<AppState>>) {
    let Some((tab, title, dirty)) = EDITOR.with(|editor| {
        editor
            .borrow()
            .as_ref()
            .map(|editor| (editor.tab, editor.title.clone(), editor.dirty()))
    }) else {
        return;
    };
    let title = if dirty {
        dirty_tab_title(&title)
    } else {
        title
    };
    set_tab_title(state, tab, title);
}

// ---------------------------------------------------------------------------
// Keys and messages
// ---------------------------------------------------------------------------

/// The message loop: Ctrl+E, Ctrl+S, Ctrl+N and F2 while editing is on.
/// With editing off this never handles a key.
pub(super) fn translate(hwnd: HWND, msg: &MSG) -> bool {
    if !enabled() || msg.message != WM_KEYDOWN {
        return false;
    }
    // SAFETY: plain window relationship query.
    if msg.hwnd != hwnd
        && !unsafe { windows::Win32::UI::WindowsAndMessaging::IsChild(hwnd, msg.hwnd) }.as_bool()
    {
        return false;
    }
    // SAFETY: plain keyboard state queries.
    let (ctrl, shift, alt) = unsafe {
        (
            GetKeyState(i32::from(VK_CONTROL.0)) < 0,
            GetKeyState(i32::from(VK_SHIFT.0)) < 0,
            GetKeyState(i32::from(VK_MENU.0)) < 0,
        )
    };
    route_chord(hwnd, msg.wParam.0 as u16, ctrl, shift, alt)
}

/// A chord from the document (WebView2 accelerator) or the message loop.
/// Returns whether it was an editing chord (it is consumed only while
/// editing is on).
pub(super) fn route_chord(hwnd: HWND, key: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
    if !enabled() || shift || alt {
        return false;
    }
    let menu = match (key, ctrl) {
        (VK_E, true) => MENU_EDIT,
        (VK_S, true) => MENU_SAVE,
        (VK_N, true) => MENU_NEW,
        (VK_F2, false) => MENU_RENAME,
        _ => return false,
    };
    // The command runs from the message loop: a dialog never opens inside
    // the key dispatch or a WebView2 callback.
    // SAFETY: posts to this thread's own window.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(menu), LPARAM(0)) };
    true
}

/// The window procedure hook: the menu items, the edit control's
/// notifications, the preview timer, the re-layout and the close question.
pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !enabled() {
        return None;
    }
    match message {
        WM_COMMAND if lparam.0 == 0 || (wparam.0 & 0xFFFF) != ID_SOURCE => {
            let id = wparam.0 & 0xFFFF;
            let command: Option<fn(HWND)> = match id {
                MENU_EDIT => Some(toggle),
                MENU_SAVE => Some(save_command),
                MENU_NEW => Some(new_document),
                MENU_RENAME => Some(rename_active),
                _ => None,
            };
            let command = command?;
            // SAFETY: `hwnd` is this thread's shell window.
            if unsafe { app_state_handle(hwnd) }.is_some_and(|state| !shell_free(&state)) {
                // An outer frame holds the state: run from the loop again.
                // SAFETY: posts to this thread's own window.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_COMMAND, wparam, LPARAM(0)) };
                return Some(LRESULT(0));
            }
            command(hwnd);
            Some(LRESULT(0))
        }
        WM_COMMAND => {
            if (wparam.0 >> 16) & 0xFFFF == EN_CHANGE {
                changed(hwnd);
            }
            Some(LRESULT(0))
        }
        WM_TIMER if wparam.0 == PREVIEW_TIMER => {
            // SAFETY: stops this window's own timer.
            let _ = unsafe { KillTimer(Some(hwnd), PREVIEW_TIMER) };
            preview(hwnd);
            Some(LRESULT(0))
        }
        WM_EDITING_REFLOW => {
            // SAFETY: plain DPI query.
            reflow(
                hwnd,
                unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96),
            );
            sync_menu(hwnd);
            Some(LRESULT(0))
        }
        // Logoff, shutdown or a restart (EDIT-13): unsaved changes refuse the
        // end of the session and keep a block reason; the question comes
        // after this message returns. Nothing is written without the user.
        WM_QUERYENDSESSION => {
            if !editor_is_dirty() {
                return None;
            }
            let reason: Vec<u16> = "Unsaved changes in the Markdown editor"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: a top-level window of this thread; the text outlives
            // the call (Windows copies it).
            if unsafe { ShutdownBlockReasonCreate(hwnd, PCWSTR(reason.as_ptr())) }.is_ok() {
                BLOCKING_END.with(|cell| cell.set(true));
            }
            // SAFETY: posts to this thread's own window.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_EDITING_ASK_END, WPARAM(0), LPARAM(0)) };
            Some(LRESULT(0))
        }
        // The session ends anyway (a forced shutdown): the editor writes
        // nothing in silence (EDIT-13).
        WM_ENDSESSION => None,
        WM_EDITING_ASK_END => {
            // SAFETY: `hwnd` is this thread's shell window.
            let free = unsafe { app_state_handle(hwnd) }.is_some_and(|state| shell_free(&state));
            if free {
                let _ = confirm_close(hwnd);
                release_end_block(hwnd);
            } else {
                // An outer frame holds the state: ask from the loop again.
                // SAFETY: posts to this thread's own window.
                let _ =
                    unsafe { PostMessageW(Some(hwnd), WM_EDITING_ASK_END, WPARAM(0), LPARAM(0)) };
            }
            Some(LRESULT(0))
        }
        // The window closes: unsaved changes are asked about first (EDIT-3).
        WM_CLOSE => {
            // SAFETY: `hwnd` is this thread's shell window.
            let free = unsafe { app_state_handle(hwnd) }.is_some_and(|state| shell_free(&state));
            if free && !confirm_close(hwnd) {
                return Some(LRESULT(0));
            }
            None
        }
        _ => None,
    }
}

/// Whether the editor holds text that is not on disk.
fn editor_is_dirty() -> bool {
    if editor_tab().is_none() {
        return false;
    }
    let _ = reconcile();
    EDITOR.with(|editor| editor.borrow().as_ref().is_some_and(Editor::dirty))
}

/// Removes the shutdown block reason once nothing is unsaved (EDIT-13).
fn release_end_block(hwnd: HWND) {
    if !BLOCKING_END.with(Cell::get) || editor_is_dirty() {
        return;
    }
    // SAFETY: the reason was set on this same window.
    let _ = unsafe { ShutdownBlockReasonDestroy(hwnd) };
    BLOCKING_END.with(|cell| cell.set(false));
}

/// `EN_CHANGE`: the text changed. The unsaved mark shows at once; the
/// comparison and the preview wait for a pause in typing.
fn changed(hwnd: HWND) {
    let first = EDITOR.with(|editor| {
        let mut editor = editor.borrow_mut();
        let editor = editor.as_mut()?;
        if editor.loading {
            return None;
        }
        let was_dirty = editor.dirty();
        editor.unchecked = true;
        Some(!was_dirty)
    });
    let Some(first) = first else {
        return;
    };
    if first && let Some(state) = unsafe { app_state_handle(hwnd) } {
        update_tab_mark(&state);
    }
    // SAFETY: (re)starts this window's own timer.
    let _ = unsafe { SetTimer(Some(hwnd), PREVIEW_TIMER, PREVIEW_DELAY_MS, None) };
}

/// Compares the control's text with the saved text.
fn reconcile() -> Option<String> {
    EDITOR.with(|editor| {
        let mut editor = editor.borrow_mut();
        let editor = editor.as_mut()?;
        let text = control_text(editor.control);
        editor.session.edited(&text);
        editor.unchecked = false;
        Some(text)
    })
}

/// The debounced preview (EDIT-7): the editor's tab renders its text.
fn preview(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    if !shell_free(&state) {
        // SAFETY: (re)starts this window's own timer.
        let _ = unsafe { SetTimer(Some(hwnd), PREVIEW_TIMER, PREVIEW_DELAY_MS, None) };
        return;
    }
    if reconcile().is_none() {
        return;
    }
    update_tab_mark(&state);
    rerender(hwnd, &state);
}

/// Renders the editor's tab again; `queue_render` takes the editor's text.
fn rerender(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let Some((tab, path)) = EDITOR.with(|editor| {
        editor
            .borrow()
            .as_ref()
            .map(|editor| (editor.tab, editor.path.clone()))
    }) else {
        return;
    };
    // The scroll position stays, as for a reload.
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.chrome.note_reloading(tab);
    }
    queue_render(hwnd, state, tab, path, None);
    refresh_status(state);
}

/// `queue_render`: the text to render for `tab` showing `path`, when the
/// editor holds that document (EDIT-7). The file is rendered otherwise.
pub(super) fn source_for_render(tab: u64, path: &Path) -> Option<String> {
    if !enabled() {
        return None;
    }
    EDITOR.with(|editor| {
        let editor = editor.borrow();
        let editor = editor.as_ref()?;
        (editor.tab == tab && editor.path == path).then(|| control_text(editor.control))
    })
}

/// `chrome::links::navigate`: whether `tab` may show another document now.
/// A clean editor closes; an editor with unsaved changes keeps the tab on
/// its document (the caller shows [`navigation_blocked_notice`]).
pub(super) fn allows_navigation(hwnd: HWND, tab: u64) -> bool {
    if editor_tab() != Some(tab) {
        return true;
    }
    let _ = reconcile();
    let dirty = EDITOR.with(|editor| editor.borrow().as_ref().is_some_and(Editor::dirty));
    if dirty {
        return false;
    }
    destroy_editor(hwnd);
    true
}

pub(super) fn navigation_blocked_notice() -> &'static str {
    NAVIGATION_BLOCKED_NOTICE
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/// `reflow`: the editor takes its part of the document area while its tab
/// is active; the rest is the preview. Returns the preview area.
pub(super) fn place(hwnd: HWND, area: PixelRect, dpi: u32) -> PixelRect {
    let Some((tab, control)) = EDITOR.with(|editor| {
        editor
            .borrow()
            .as_ref()
            .map(|editor| (editor.tab, editor.control))
    }) else {
        return area;
    };
    let shown = active_tab(hwnd) == Some(tab) && area.width > 0 && area.height > 0;
    if !shown {
        // SAFETY: this thread's own edit control.
        let _ = unsafe { ShowWindow(control, SW_HIDE) };
        return area;
    }
    let split = split_document_area(area, dpi);
    // SAFETY: this thread's own edit control.
    unsafe {
        let _ = SetWindowPos(
            control,
            None,
            split.source.x as i32,
            split.source.y as i32,
            split.source.width as i32,
            split.source.height as i32,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let _ = ShowWindow(control, SW_SHOWNA);
    }
    split.preview
}

/// `refresh_tabs`: another tab became active, so the editor shows or hides.
pub(super) fn tab_selected(hwnd: HWND) {
    if editor_tab().is_none() {
        sync_menu(hwnd);
        return;
    }
    // SAFETY: posts to this thread's own window.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_EDITING_REFLOW, WPARAM(0), LPARAM(0)) };
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Ctrl+E: opens the active document in the editor, or closes the editor.
fn toggle(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let active = active_tab(hwnd);
    if let Some(tab) = editor_tab() {
        if !confirm_close(hwnd) {
            return;
        }
        if active == Some(tab) {
            // The toggle closed the editor of this tab: focus the document.
            let _ = super::focus_document(&state);
            return;
        }
    }
    let Some(active) = active else {
        notice(hwnd, NO_DOCUMENT_NOTICE, DiagnosticSeverity::Info);
        return;
    };
    let Some(path) = tab_path(&state, active) else {
        notice(hwnd, NO_DOCUMENT_NOTICE, DiagnosticSeverity::Info);
        return;
    };
    open_editor(hwnd, &state, active, path);
}

fn open_editor(hwnd: HWND, state: &Rc<RefCell<AppState>>, tab: u64, path: PathBuf) {
    let name = display_name(&path);
    let bytes = match read_document(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            notice(
                hwnd,
                read_only_notice(&name, &error),
                DiagnosticSeverity::Info,
            );
            return;
        }
    };
    let decoded = match decode_document(&bytes) {
        Ok(decoded) => decoded,
        // EDIT-11: a file over the cap (or not Unicode text) stays
        // read-only, with the reason in the info bar.
        Err(
            error @ (DecodeError::TooLarge { .. } | DecodeError::NotUnicode | DecodeError::HasNul),
        ) => {
            notice(
                hwnd,
                read_only_notice(&name, &error),
                DiagnosticSeverity::Info,
            );
            return;
        }
    };
    let session = EditSession::new(&decoded);
    let Some((control, label)) = create_control(hwnd) else {
        notice(
            hwnd,
            refused_notice(
                "opened in the editor",
                &"the edit control could not be created",
            ),
            DiagnosticSeverity::Error,
        );
        return;
    };
    let (dpi, reading) = crate::reentry::read(state, |state| (state.dpi, state.chrome.reading()))
        .unwrap_or((96, marknexia_core::reading::ReadingPreferences::default()));
    let font = create_font(&reading, dpi);
    if let Some(font) = font {
        // SAFETY: plain message to this thread's own control.
        unsafe {
            SendMessageW(
                control,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            )
        };
    }
    let names = annotate(control);
    let title = tab_title(&path);
    EDITOR.with(|editor| {
        *editor.borrow_mut() = Some(Editor {
            parent: hwnd,
            control,
            label,
            tab,
            path,
            baseline: bytes,
            session,
            title,
            unchecked: false,
            loading: true,
            font,
            names,
        });
    });
    let text = EDITOR.with(|editor| {
        editor
            .borrow()
            .as_ref()
            .map(|editor| editor.session.editor_text().to_owned())
    });
    if let Some(text) = text {
        set_control_text(control, &text);
    }
    EDITOR.with(|editor| {
        if let Some(editor) = editor.borrow_mut().as_mut() {
            editor.loading = false;
        }
    });
    // SAFETY: plain DPI query.
    reflow(
        hwnd,
        unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96),
    );
    sync_menu(hwnd);
    // SAFETY: this thread's own edit control.
    let _ = unsafe { SetFocus(Some(control)) };
}

/// The edit control and its label. The platform names an edit control
/// after the static text control just before it in the z-order (CI showed
/// an empty name: an unrelated empty static came first, which also hides
/// the name annotation). So a zero-size static "Markdown source" is put
/// directly before the edit control; the annotation stays as well.
fn create_control(hwnd: HWND) -> Option<(HWND, HWND)> {
    // SAFETY: the module handle of this process.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
    let label_text: Vec<u16> = SOURCE_PANE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: a child of this thread's shell window; the text outlives the
    // call.
    let label = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            PCWSTR(label_text.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | windows::Win32::UI::WindowsAndMessaging::WS_VISIBLE.0),
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(HMENU(ID_SOURCE_LABEL as *mut std::ffi::c_void)),
            Some(windows::Win32::Foundation::HINSTANCE(module.0)),
            None,
        )
    }
    .ok()?;
    // SAFETY: a child of this thread's shell window.
    let control = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | WS_VSCROLL.0 | EDIT_STYLE),
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(HMENU(ID_SOURCE as *mut std::ffi::c_void)),
            Some(windows::Win32::Foundation::HINSTANCE(module.0)),
            None,
        )
    }
    .ok()
    .or_else(|| {
        // SAFETY: this thread's own label.
        let _ = unsafe { DestroyWindow(label) };
        None
    })?;
    // SAFETY: z-order change of this thread's own children: the label
    // directly before the edit control.
    let _ = unsafe {
        SetWindowPos(
            control,
            Some(label),
            0,
            0,
            0,
            0,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                | SWP_NOACTIVATE,
        )
    };
    // SAFETY: plain messages to the new control.
    unsafe {
        SendMessageW(
            control,
            EM_SETLIMITTEXT,
            Some(WPARAM(MAX_EDIT_BYTES)),
            Some(LPARAM(0)),
        );
        let margin = Dip(12).to_pixels(windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96));
        let margin = usize::try_from(margin).unwrap_or(12) & 0xFFFF;
        SendMessageW(
            control,
            EM_SETMARGINS,
            Some(WPARAM(EC_BOTH)),
            Some(LPARAM(
                isize::try_from(margin | (margin << 16)).unwrap_or(0),
            )),
        );
    }
    Some((control, label))
}

fn create_font(reading: &marknexia_core::reading::ReadingPreferences, dpi: u32) -> Option<HFONT> {
    let face: Vec<u16> = source_font_face(reading.font)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let height = Dip(source_font_dips(reading)).to_pixels(dpi);
    // SAFETY: the face buffer outlives the call; the font is deleted with
    // the editor.
    let font = unsafe {
        CreateFontW(
            -i32::try_from(height).unwrap_or(16),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    };
    (!font.is_invalid()).then_some(font)
}

/// The UIA and MSAA name "Markdown source" (EDIT-2).
fn annotate(control: HWND) -> Option<IAccPropServices> {
    // SAFETY: in-process COM object created on the UI thread's STA.
    let names = unsafe {
        CoCreateInstance::<_, IAccPropServices>(&CAccPropServices, None, CLSCTX_INPROC_SERVER)
    }
    .ok()?;
    let text: Vec<u16> = SOURCE_PANE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    for property in [PROPID_ACC_NAME, Name_Property_GUID] {
        // SAFETY: the buffer is NUL-terminated and outlives the call.
        let _ = unsafe {
            names.SetHwndPropStr(
                control,
                OBJID_CLIENT.0 as u32,
                CHILDID_SELF,
                property,
                PCWSTR(text.as_ptr()),
            )
        };
    }
    // A client that read the control before the annotation reads the
    // name again.
    // SAFETY: plain event notification for this thread's own control.
    unsafe {
        windows::Win32::UI::Accessibility::NotifyWinEvent(
            windows::Win32::UI::WindowsAndMessaging::EVENT_OBJECT_NAMECHANGE,
            control,
            OBJID_CLIENT.0,
            CHILDID_SELF as i32,
        );
    }
    Some(names)
}

/// Removes the editor without a question.
fn destroy_editor(hwnd: HWND) {
    let Some(editor) = EDITOR.with(|editor| editor.borrow_mut().take()) else {
        return;
    };
    // SAFETY: this thread's own timer, control and font.
    unsafe {
        let _ = KillTimer(Some(hwnd), PREVIEW_TIMER);
        if let Some(names) = editor.names.as_ref() {
            let _ = names.ClearHwndProps(
                editor.control,
                OBJID_CLIENT.0 as u32,
                CHILDID_SELF,
                &[PROPID_ACC_NAME, Name_Property_GUID],
            );
        }
        let _ = DestroyWindow(editor.control);
        let _ = DestroyWindow(editor.label);
        if let Some(font) = editor.font {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    // SAFETY: `hwnd` is this thread's shell window.
    if let Some(state) = unsafe { app_state_handle(hwnd) } {
        set_tab_title(&state, editor.tab, editor.title);
    }
    release_end_block(hwnd);
    // SAFETY: posts to this thread's own window.
    let _ = unsafe { PostMessageW(Some(editor.parent), WM_EDITING_REFLOW, WPARAM(0), LPARAM(0)) };
}

/// Closes the editor, asking first when it has unsaved changes (EDIT-3).
/// "Don't save" renders the file from disk again. Returns `false` when the
/// user cancelled (or the save failed): the editor stays open.
fn confirm_close(hwnd: HWND) -> bool {
    if editor_tab().is_none() {
        return true;
    }
    let _ = reconcile();
    let (check, name, tab, path) = match EDITOR.with(|editor| {
        editor.borrow().as_ref().map(|editor| {
            (
                if editor.unchecked {
                    CloseCheck::AskUnsaved
                } else {
                    editor.session.close_check()
                },
                display_name(&editor.path),
                editor.tab,
                editor.path.clone(),
            )
        })
    }) {
        Some(values) => values,
        None => return true,
    };
    if check == CloseCheck::AskUnsaved {
        // The question belongs to the editor's tab: show it first.
        if active_tab(hwnd) != Some(tab) {
            let _ = super::select_tab_id(hwnd, tab, false);
        }
        match dialogs::ask_unsaved(hwnd, &unsaved_question(&name)) {
            dialogs::UnsavedChoice::Cancel => return false,
            dialogs::UnsavedChoice::Save => {
                if !save(hwnd) {
                    return false;
                }
                destroy_editor(hwnd);
            }
            dialogs::UnsavedChoice::Discard => {
                destroy_editor(hwnd);
                // The preview showed the discarded text: show the file.
                // SAFETY: `hwnd` is this thread's shell window.
                if let Some(state) = unsafe { app_state_handle(hwnd) } {
                    if let Ok(mut guard) = state.try_borrow_mut() {
                        guard.chrome.note_reloading(tab);
                    }
                    queue_render(hwnd, &state, tab, path, None);
                }
            }
        }
        return true;
    }
    destroy_editor(hwnd);
    true
}

/// `input::close_tab`: the tab `tab` closes. Its editor asks about unsaved
/// changes first; `false` keeps the tab open.
pub(super) fn confirm_close_tab(hwnd: HWND, tab: u64) -> bool {
    if !enabled() || editor_tab() != Some(tab) {
        return true;
    }
    confirm_close(hwnd)
}

fn save_command(hwnd: HWND) {
    if editor_tab().is_none() {
        notice(
            hwnd,
            "Nothing to save: open the document in the editor first (Ctrl+E).",
            DiagnosticSeverity::Info,
        );
        return;
    }
    let _ = save(hwnd);
}

/// Ctrl+S (EDIT-3, EDIT-4, EDIT-8, EDIT-9). Returns whether the text is on
/// disk now (saved, or nothing to save).
fn save(hwnd: HWND) -> bool {
    let Some(text) = reconcile() else {
        return true;
    };
    let Some((path, plan)) = EDITOR.with(|editor| {
        let editor = editor.borrow();
        let editor = editor.as_ref()?;
        let changed = changed_on_disk(&editor.path, &editor.baseline).unwrap_or(true);
        Some((
            editor.path.clone(),
            editor.session.plan_save(&text, changed),
        ))
    }) else {
        return true;
    };
    let name = display_name(&path);
    let bytes = match plan {
        SavePlan::Unchanged => {
            notice(
                hwnd,
                format!("{name} has no changes to save."),
                DiagnosticSeverity::Info,
            );
            return true;
        }
        SavePlan::TooLarge => {
            notice(
                hwnd,
                refused_notice("saved", &EditError::TooLarge),
                DiagnosticSeverity::Warning,
            );
            return false;
        }
        SavePlan::AskOverwrite(bytes) => {
            if !dialogs::ask_overwrite(hwnd, &conflict_question(&name)) {
                return false;
            }
            bytes
        }
        SavePlan::Write(bytes) => bytes,
    };
    match save_document(&path, &bytes) {
        Ok(()) => {
            EDITOR.with(|editor| {
                if let Some(editor) = editor.borrow_mut().as_mut() {
                    editor.session.saved(&text);
                    editor.baseline = bytes;
                }
            });
            release_end_block(hwnd);
            // SAFETY: `hwnd` is this thread's shell window.
            if let Some(state) = unsafe { app_state_handle(hwnd) } {
                update_tab_mark(&state);
                if let Ok(mut guard) = state.try_borrow_mut() {
                    guard
                        .chrome
                        .diagnostic(saved_notice(&name), DiagnosticSeverity::Info);
                }
                rerender(hwnd, &state);
            }
            true
        }
        Err(error) => {
            notice(
                hwnd,
                refused_notice("saved", &error),
                DiagnosticSeverity::Error,
            );
            false
        }
    }
}

/// The folder of the active document (or of the editor's document).
fn active_folder(hwnd: HWND, state: &Rc<RefCell<AppState>>) -> Option<PathBuf> {
    let tab = active_tab(hwnd)?;
    tab_path(state, tab)?.parent().map(Path::to_path_buf)
}

/// Ctrl+N (EDIT-10): a new document in the folder of the active document,
/// opened in a new tab with the editor.
fn new_document(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let Some(folder) = active_folder(hwnd, &state) else {
        notice(
            hwnd,
            "Open a Markdown file first: a new document goes in its folder.",
            DiagnosticSeverity::Info,
        );
        return;
    };
    let label = format!("Name of the new document in {}:", folder.display());
    let Some(typed) = dialogs::ask_name(hwnd, "New document", &label, "Untitled", 8) else {
        return;
    };
    let name = match new_document_name(&typed) {
        Ok(name) => name,
        Err(error) => {
            notice(
                hwnd,
                refused_notice("created", &error),
                DiagnosticSeverity::Warning,
            );
            return;
        }
    };
    match create_document(
        &crate::editing::NativeEditFiles,
        &folder,
        &name,
        new_document_text(&name).as_bytes(),
    ) {
        Ok(path) => {
            notice(hwnd, created_notice(&name), DiagnosticSeverity::Info);
            open_document(hwnd, path.clone());
            // The new tab is active now and knows its path: edit it.
            if let Some(tab) = active_tab(hwnd)
                && tab_path(&state, tab).is_some_and(|shown| shown == path)
            {
                if editor_tab().is_some() && !confirm_close(hwnd) {
                    return;
                }
                open_editor(hwnd, &state, tab, path);
            }
        }
        Err(error) => notice(
            hwnd,
            refused_notice("created", &error),
            DiagnosticSeverity::Warning,
        ),
    }
}

/// F2 (EDIT-10): renames the active document in its folder. Its tab, its
/// editor and its recent-file entry follow the new name.
fn rename_active(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let Some(tab) = active_tab(hwnd) else {
        notice(hwnd, NO_DOCUMENT_NOTICE, DiagnosticSeverity::Info);
        return;
    };
    let Some(path) = tab_path(&state, tab) else {
        notice(hwnd, NO_DOCUMENT_NOTICE, DiagnosticSeverity::Info);
        return;
    };
    let current = display_name(&path);
    let stem = stem_of(&current).chars().count();
    let Some(typed) = dialogs::ask_name(
        hwnd,
        "Rename document",
        &format!("New name for {current}:"),
        &current,
        stem,
    ) else {
        return;
    };
    let new_name = match renamed_file_name(&current, &typed) {
        Ok(name) => name,
        Err(error) => {
            notice(
                hwnd,
                refused_notice("renamed", &error),
                DiagnosticSeverity::Warning,
            );
            return;
        }
    };
    match rename_document(&crate::editing::NativeEditFiles, &path, &new_name) {
        Ok(renamed) => {
            EDITOR.with(|editor| {
                if let Some(editor) = editor.borrow_mut().as_mut()
                    && editor.tab == tab
                {
                    editor.path.clone_from(&renamed);
                    editor.title = tab_title(&renamed);
                }
            });
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.chrome.diagnostic(
                    renamed_notice(&current, &new_name),
                    DiagnosticSeverity::Info,
                );
            }
            set_tab_title(&state, tab, tab_title(&renamed));
            update_tab_mark(&state);
            queue_render(hwnd, &state, tab, renamed, None);
            refresh_status(&state);
        }
        Err(error) => notice(
            hwnd,
            refused_notice("renamed", &error),
            DiagnosticSeverity::Warning,
        ),
    }
}
