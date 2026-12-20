//! Side-by-side reading (Rust edition only, SBS-1 to SBS-9 in
//! `compat/decisions/side-by-side-reading.md`): the native part.
//!
//! * The left pane shows the active tab, as the single pane does. The right
//!   pane shows one more document ([`PANE_TAB_ID`]) with its own WebView2
//!   controller, scroll position, find state and reading progress. Its
//!   controller exists only while the window is split: it is created when
//!   the split opens and closed when it closes.
//! * While split, two pane windows ("Left document", "Right document")
//!   hold the controllers, so each pane is one named UI Automation element,
//!   and a divider between them (a keyboard stop) resizes them.
//! * Controllers are created under the shell window, which outlives them,
//!   and moved into their pane window once created (`WebViewSession::
//!   set_placement`).
//!
//! Every entry point checks `shell_free` and holds no `AppState` borrow
//! across WebView2 calls, `SetFocus` or other calls that can pump messages.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use marknexia_core::{
    contracts::DiagnosticSeverity,
    reading_state::{ReadingPosition, SPLIT_RATIO_DEFAULT, clamp_split_ratio},
};
use marknexia_webview::{host::ViewportBounds, session::SecondaryPane};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            LibraryLoader::GetModuleHandleW,
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CAccPropServices, IAccPropServices, Name_Property_GUID, PROPID_ACC_DESCRIPTION,
                PROPID_ACC_NAME, PROPID_ACC_ROLE, PROPID_ACC_VALUE, ROLE_SYSTEM_GRIP,
            },
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_MENU,
                VK_SHIFT,
            },
            WindowsAndMessaging::{
                CHILDID_SELF, CheckMenuItem, CreateWindowExW, DefWindowProcW, DestroyWindow,
                EnableMenuItem, GetClientRect, GetCursorPos, GetParent, HMENU, IDC_ARROW,
                IDC_SIZEWE, IsChild, LoadCursorW, MF_BYCOMMAND, MF_CHECKED, MF_ENABLED, MF_GRAYED,
                MF_UNCHECKED, OBJID_CLIENT, PostMessageW, RegisterClassW, SW_SHOWNA,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetWindowPos, ShowWindow,
                WINDOW_EX_STYLE, WINDOW_STYLE, WM_CAPTURECHANGED, WM_COMMAND, WM_CREATE,
                WM_ERASEBKGND, WM_GETOBJECT, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFOCUS,
                WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_TABSTOP,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{
    AppState, app_state_handle, fill, focus_document, native_color, reflow, refresh_status,
    restore_session, shell_free, start_render, take_session,
};
use crate::{
    accessibility::native::{DividerAccessibility, is_uia_root_request},
    layout::PixelRect,
    split::{
        PANE_BAND, PANE_TAB_ID, Pane, SplitRects, SyncGuard, apply_divider_key, divider_key,
        divider_value, f6_moves_to_right_pane, ratio_from_pointer, split_rects,
    },
    theme::{ColorSpec, EffectiveTheme, SystemColorRole, palette},
};

/// View > Side by side (a check item).
pub(super) const MENU_SIDE_BY_SIDE: usize = 2180;
/// View > Show this tab in the right pane.
pub(super) const MENU_OPEN_RIGHT: usize = 2181;
/// View > Synchronize scrolling (a check item; grayed while not split).
pub(super) const MENU_SYNC_SCROLL: usize = 2182;

/// `WM_MOUSELEAVE` (after `TrackMouseEvent` with `TME_LEAVE`).
const WM_MOUSELEAVE: u32 = 0x02A3;

const PANE_CLASS: PCWSTR = w!("MarknexiaRustDocumentPane");
const DIVIDER_CLASS: PCWSTR = w!("MarknexiaRustDocumentDivider");
const DIVIDER_NAME: &str = "Document divider";
const DIVIDER_HELP: &str =
    "Left and Right arrow keys resize the documents; Ctrl with an arrow key takes larger steps.";

const NEEDS_WEBVIEW: &str = "Side by side needs the document view (Microsoft Edge WebView2).";
const NEEDS_DOCUMENT: &str = "Open a document first to read it side by side.";

/// The split commands, from the menu and the keyboard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SplitCommand {
    Toggle,
    OpenRight,
    ToggleSync,
}

impl SplitCommand {
    fn menu_id(self) -> usize {
        match self {
            Self::Toggle => MENU_SIDE_BY_SIDE,
            Self::OpenRight => MENU_OPEN_RIGHT,
            Self::ToggleSync => MENU_SYNC_SCROLL,
        }
    }

    fn from_menu(id: usize) -> Option<Self> {
        match id {
            MENU_SIDE_BY_SIDE => Some(Self::Toggle),
            MENU_OPEN_RIGHT => Some(Self::OpenRight),
            MENU_SYNC_SCROLL => Some(Self::ToggleSync),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct PaneWindows {
    left: HWND,
    right: HWND,
    divider: HWND,
}

/// The split state, in `AppState`.
pub(super) struct SplitUi {
    enabled: bool,
    /// The left pane's share of the document area, in thousandths.
    ratio: u16,
    sync_scroll: bool,
    /// The pane the reader last worked in (find and the status follow it).
    focused: Pane,
    windows: Option<PaneWindows>,
    /// The document area at the last layout, in shell client pixels.
    area: PixelRect,
    rects: SplitRects,
    dragging: bool,
    guard: SyncGuard,
    names: Option<IAccPropServices>,
    /// The divider's UI Automation provider (a thumb).
    divider_automation: Option<DividerAccessibility>,
}

impl SplitUi {
    pub(super) fn new() -> Self {
        Self {
            enabled: false,
            ratio: SPLIT_RATIO_DEFAULT,
            sync_scroll: false,
            focused: Pane::Left,
            windows: None,
            area: PixelRect::default(),
            rects: SplitRects::default(),
            dragging: false,
            guard: SyncGuard::default(),
            names: None,
            divider_automation: None,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    /// The tab the reader works in: the right pane's while it has the
    /// focus, else `None` (the active tab).
    pub(super) fn focused_pane_tab(&self) -> Option<u64> {
        (self.enabled && self.focused == Pane::Right).then_some(PANE_TAB_ID)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn state_of(hwnd: HWND) -> Option<Rc<RefCell<AppState>>> {
    // SAFETY: `hwnd` is this thread's shell window; the helper returns a
    // scoped strong reference and no borrow.
    unsafe { app_state_handle(hwnd) }
}

/// The shell window of a pane or divider window.
fn shell_of(child: HWND) -> Option<HWND> {
    // SAFETY: plain window relationship query on this thread's windows.
    unsafe { GetParent(child) }.ok()
}

/// `chrome::help_context` (F1): whether `focus` is a pane, the divider or
/// a document inside a pane while the window is split.
pub(super) fn has_focus(state: &AppState, focus: HWND) -> bool {
    let Some(windows) = state.split.windows.filter(|_| state.split.enabled) else {
        return false;
    };
    [windows.left, windows.right, windows.divider].contains(&focus)
        // SAFETY: plain window relationship queries on this thread's
        // windows.
        || unsafe { IsChild(windows.left, focus) }.as_bool()
        || unsafe { IsChild(windows.right, focus) }.as_bool()
}

/// `window_proc`: the menu items. A command that arrives while an outer
/// frame holds the state is posted again and runs from the message loop.
pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> Option<LRESULT> {
    if message != WM_COMMAND || (wparam.0 >> 16) & 0xffff != 0 {
        return None;
    }
    let command = SplitCommand::from_menu(wparam.0 & 0xffff)?;
    run(hwnd, command);
    Some(LRESULT(0))
}

/// Runs a split command from the menu or the keyboard.
pub(super) fn run(hwnd: HWND, command: SplitCommand) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    if !shell_free(&state)
        || state
            .try_borrow()
            .is_ok_and(|state| state.webview_checked_out)
    {
        // SAFETY: a post to this thread's own window; no pointers.
        let _ =
            unsafe { PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(command.menu_id()), LPARAM(0)) };
        return;
    }
    match command {
        SplitCommand::Toggle => {
            if state.borrow().split.enabled {
                close(hwnd, &state);
            } else {
                let _ = open(hwnd, &state, None, true);
            }
        }
        SplitCommand::OpenRight => {
            let _ = open(hwnd, &state, None, true);
        }
        SplitCommand::ToggleSync => toggle_sync(&state),
    }
    sync_menu(hwnd, &state);
}

/// The active tab's document, if it shows one.
fn active_path(state: &Rc<RefCell<AppState>>) -> Option<PathBuf> {
    let state = state.try_borrow().ok()?;
    let active = state.portable.try_borrow().ok()?.active_tab()?.get();
    state
        .chrome
        .document_tabs()
        .into_iter()
        .find(|(tab, _)| *tab == active)
        .map(|(_, path)| path)
}

/// The right pane's document, while the window is split.
fn pane_path(state: &Rc<RefCell<AppState>>) -> Option<PathBuf> {
    let state = state.try_borrow().ok()?;
    if !state.split.enabled {
        return None;
    }
    state
        .chrome
        .document_tabs()
        .into_iter()
        .find(|(tab, _)| *tab == PANE_TAB_ID)
        .map(|(_, path)| path)
}

/// `apply_render_outcome`: the title of the right pane's document.
pub(super) fn pane_title(state: &Rc<RefCell<AppState>>, tab: u64) -> Option<String> {
    if tab != PANE_TAB_ID {
        return None;
    }
    pane_path(state).map(|path| crate::documents::tab_title(&path))
}

fn notice(state: &Rc<RefCell<AppState>>, text: &str) {
    if let Ok(mut state) = state.try_borrow_mut() {
        state.notice = Some(text.to_owned());
    }
    refresh_status(state);
}

/// Splits the window (when it is not split yet) and shows `path`, else the
/// active tab's document, in the right pane. Returns whether the right
/// pane now loads a document.
fn open(
    hwnd: HWND,
    state: &Rc<RefCell<AppState>>,
    path: Option<PathBuf>,
    focus_right: bool,
) -> bool {
    let has_session = state
        .try_borrow()
        .is_ok_and(|state| state.webview.is_some() && !state.webview_checked_out);
    if !has_session {
        notice(state, NEEDS_WEBVIEW);
        return false;
    }
    let Some(path) = path.or_else(|| active_path(state)) else {
        notice(state, NEEDS_DOCUMENT);
        return false;
    };
    if !ensure_windows(hwnd, state) {
        return false;
    }
    {
        let mut state = state.borrow_mut();
        state.split.enabled = true;
        if focus_right {
            state.split.focused = Pane::Right;
        }
        state.split.guard.reset();
    }
    // The pane's document takes the render path of a tab: the location,
    // the reading position to resume, the outline and the details.
    start_render(hwnd, state, PANE_TAB_ID, path);
    let dpi = state.borrow().window_dpi;
    reflow(hwnd, dpi);
    paint_panes(state);
    super::input::refresh_find(state);
    refresh_status(state);
    true
}

/// Closes the right pane: its controller and document, the pane windows,
/// and its find and location state. The keyboard focus, when it was in the
/// right pane, moves into the left document.
fn close(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let windows = state.borrow().split.windows;
    // SAFETY: reads this thread's focus window.
    let focus = unsafe { GetFocus() };
    let focus_was_right = windows.is_some_and(|windows| {
        focus == windows.right
            // SAFETY: plain window relationship query.
            || unsafe { IsChild(windows.right, focus) }.as_bool()
    });
    let focus_was_divider = windows.is_some_and(|windows| focus == windows.divider);
    {
        let mut state = state.borrow_mut();
        state.split.enabled = false;
        state.split.focused = Pane::Left;
        state.split.dragging = false;
        state.renders.cancel(PANE_TAB_ID);
        state.tab_errors.remove(&PANE_TAB_ID);
        state.rendered_tabs.remove(&PANE_TAB_ID);
        state.chrome.forget_tab(PANE_TAB_ID);
        super::input::forget_find(&mut state, PANE_TAB_ID);
    }
    // Every controller back under the shell window before a pane window is
    // destroyed.
    let dpi = state.borrow().window_dpi;
    reflow(hwnd, dpi);
    if let Some(mut session) = take_session(state) {
        let _ = session.remove_document(PANE_TAB_ID);
        restore_session(state, session);
    }
    if focus_was_right || focus_was_divider {
        let moved = focus_document(state);
        let controls = state.borrow().controls;
        if !moved && let Some(controls) = controls {
            // SAFETY: a control of this thread's own window; no borrow is
            // held.
            let _ = unsafe { SetFocus(Some(controls.tabs)) };
        }
    }
    let (windows, names, automation) = {
        let mut state = state.borrow_mut();
        (
            state.split.windows.take(),
            state.split.names.take(),
            state.split.divider_automation.take(),
        )
    };
    if let Some(automation) = automation {
        automation.disconnect();
    }
    if let Some(windows) = windows {
        if let Some(names) = names {
            clear_annotations(&names, &windows);
        }
        for window in [windows.divider, windows.right, windows.left] {
            // SAFETY: windows this module created on this thread; no
            // controller is a child of them any more.
            let _ = unsafe { DestroyWindow(window) };
        }
    }
    super::input::refresh_find(state);
    refresh_status(state);
}

fn toggle_sync(state: &Rc<RefCell<AppState>>) {
    let enabled = {
        let mut state = state.borrow_mut();
        if !state.split.enabled {
            return;
        }
        state.split.sync_scroll = !state.split.sync_scroll;
        state.split.guard.reset();
        state.split.sync_scroll
    };
    let message = if enabled {
        "Scrolling one document now scrolls the other to the same section."
    } else {
        "The documents scroll on their own again."
    };
    if let Ok(mut state) = state.try_borrow_mut() {
        state.chrome.diagnostic(message, DiagnosticSeverity::Info);
    }
}

/// The check marks and gray states of the View menu items.
pub(super) fn sync_menu(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let Ok((enabled, sync, header)) = state.try_borrow().map(|state| {
        (
            state.split.enabled,
            state.split.sync_scroll,
            state.chrome.controls.as_ref().map(|c| c.breadcrumb),
        )
    }) else {
        return;
    };
    // D-5: the Side by side toggle in the document header follows too.
    if let Some(header) = header {
        super::breadcrumb::sync_toggles(&header, None, Some(enabled));
    }
    // SAFETY: the menu of this thread's own window.
    unsafe {
        // The menu strip keeps the bar while it is detached (UI-36).
        let Some(menu) = super::menu_strip::bar_menu(hwnd) else {
            return;
        };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        CheckMenuItem(
            menu,
            MENU_SIDE_BY_SIDE as u32,
            (MF_BYCOMMAND | check(enabled)).0,
        );
        CheckMenuItem(
            menu,
            MENU_SYNC_SCROLL as u32,
            (MF_BYCOMMAND | check(enabled && sync)).0,
        );
        let gray = if enabled { MF_ENABLED } else { MF_GRAYED };
        let _ = EnableMenuItem(menu, MENU_SYNC_SCROLL as u32, MF_BYCOMMAND | gray);
    }
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

thread_local! {
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn register_classes(instance: HINSTANCE) -> bool {
    if REGISTERED.with(std::cell::Cell::get) {
        return true;
    }
    // SAFETY: shared system cursors; class registration on the UI thread.
    let (arrow, sizing) = unsafe {
        (
            LoadCursorW(None, IDC_ARROW).ok(),
            LoadCursorW(None, IDC_SIZEWE).ok(),
        )
    };
    let classes = [
        WNDCLASSW {
            lpfnWndProc: Some(pane_proc),
            hInstance: instance,
            lpszClassName: PANE_CLASS,
            hCursor: arrow.unwrap_or_default(),
            ..Default::default()
        },
        WNDCLASSW {
            lpfnWndProc: Some(divider_proc),
            hInstance: instance,
            lpszClassName: DIVIDER_CLASS,
            hCursor: sizing.unwrap_or_default(),
            ..Default::default()
        },
    ];
    for class in classes {
        // SAFETY: the class structure is complete and its strings static.
        if unsafe { RegisterClassW(&class) } == 0 {
            return false;
        }
    }
    REGISTERED.with(|registered| registered.set(true));
    true
}

/// Creates the pane windows and the divider once per split.
fn ensure_windows(hwnd: HWND, state: &Rc<RefCell<AppState>>) -> bool {
    if state.borrow().split.windows.is_some() {
        return true;
    }
    // SAFETY: the module handle of this process.
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        return false;
    };
    let instance = HINSTANCE(module.0);
    if !register_classes(instance) {
        return false;
    }
    let create = |class: PCWSTR, name: &str, style: u32, ex: WINDOW_EX_STYLE| {
        let title = wide(name);
        // SAFETY: a child of this thread's shell window; the title buffer
        // outlives the call.
        unsafe {
            CreateWindowExW(
                ex,
                class,
                PCWSTR::from_raw(title.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | style),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(std::ptr::null_mut())),
                Some(instance),
                None,
            )
        }
        .ok()
    };
    // Dialog navigation (Tab) enters the documents inside the panes.
    let pane_style = WS_CLIPCHILDREN.0;
    let left = create(
        PANE_CLASS,
        Pane::Left.accessible_name(),
        pane_style,
        WS_EX_CONTROLPARENT,
    );
    let divider = create(
        DIVIDER_CLASS,
        DIVIDER_NAME,
        WS_TABSTOP.0,
        WINDOW_EX_STYLE::default(),
    );
    let right = create(
        PANE_CLASS,
        Pane::Right.accessible_name(),
        pane_style,
        WS_EX_CONTROLPARENT,
    );
    let (Some(left), Some(divider), Some(right)) = (left, divider, right) else {
        for window in [left, divider, right].into_iter().flatten() {
            // SAFETY: a window created just above on this thread.
            let _ = unsafe { DestroyWindow(window) };
        }
        return false;
    };
    let windows = PaneWindows {
        left,
        right,
        divider,
    };
    // Tab order: after the find box, left document, divider, right
    // document.
    let find = state.borrow().controls.map(|controls| controls.find);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    let mut previous = find;
    for window in [left, divider, right] {
        if let Some(after) = previous {
            // SAFETY: z-order among this window's own children.
            let _ = unsafe { SetWindowPos(window, Some(after), 0, 0, 0, 0, flags) };
        }
        previous = Some(window);
    }
    // Annotated before they are shown, so UI Automation never sees the
    // windows without their names and the divider's role.
    let ratio = state.borrow().split.ratio;
    let names = annotate(&windows, ratio);
    let automation =
        DividerAccessibility::new(divider, DIVIDER_NAME, DIVIDER_HELP, divider_value(ratio));
    state.borrow_mut().split.divider_automation = Some(automation);
    for window in [left, divider, right] {
        // SAFETY: shows this thread's own child window without
        // activating it.
        let _ = unsafe { ShowWindow(window, SW_SHOWNA) };
    }
    let mut state = state.borrow_mut();
    state.split.windows = Some(windows);
    state.split.names = names;
    true
}

/// Accessible names (both panes and the divider), the divider's role
/// (a grip: UI Automation reports a thumb), its value and its help text.
fn annotate(windows: &PaneWindows, ratio: u16) -> Option<IAccPropServices> {
    // SAFETY: in-process COM object created on the UI thread's STA (the
    // split needs WebView2, so the apartment exists).
    let names = unsafe {
        CoCreateInstance::<_, IAccPropServices>(&CAccPropServices, None, CLSCTX_INPROC_SERVER)
    }
    .ok()?;
    for (window, name) in [
        (windows.left, Pane::Left.accessible_name()),
        (windows.right, Pane::Right.accessible_name()),
        (windows.divider, DIVIDER_NAME),
    ] {
        set_text_property(&names, window, PROPID_ACC_NAME, name);
        set_text_property(&names, window, Name_Property_GUID, name);
    }
    set_text_property(
        &names,
        windows.divider,
        PROPID_ACC_DESCRIPTION,
        DIVIDER_HELP,
    );
    set_text_property(
        &names,
        windows.divider,
        PROPID_ACC_VALUE,
        &divider_value(ratio),
    );
    // SAFETY: the VARIANT outlives the call; oleacc copies it.
    let _ = unsafe {
        names.SetHwndProp(
            windows.divider,
            OBJID_CLIENT.0 as u32,
            CHILDID_SELF,
            PROPID_ACC_ROLE,
            &VARIANT::from(ROLE_SYSTEM_GRIP as i32),
        )
    };
    Some(names)
}

fn set_text_property(
    names: &IAccPropServices,
    window: HWND,
    property: windows::core::GUID,
    text: &str,
) {
    let text = wide(text);
    // SAFETY: the buffer is NUL-terminated and outlives the call (oleacc
    // copies it); no callback into the shell.
    let _ = unsafe {
        names.SetHwndPropStr(
            window,
            OBJID_CLIENT.0 as u32,
            CHILDID_SELF,
            property,
            PCWSTR::from_raw(text.as_ptr()),
        )
    };
}

fn clear_annotations(names: &IAccPropServices, windows: &PaneWindows) {
    let properties = [
        PROPID_ACC_NAME,
        Name_Property_GUID,
        PROPID_ACC_DESCRIPTION,
        PROPID_ACC_VALUE,
        PROPID_ACC_ROLE,
    ];
    for window in [windows.left, windows.right, windows.divider] {
        // SAFETY: the property list outlives the call.
        let _ = unsafe {
            names.ClearHwndProps(window, OBJID_CLIENT.0 as u32, CHILDID_SELF, &properties)
        };
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

/// Where `reflow` puts the controllers: the primary parent and bounds, and
/// the right pane while split.
pub(super) struct Placement {
    pub(super) primary_parent: HWND,
    pub(super) primary: ViewportBounds,
    pub(super) secondary: Option<SecondaryPane>,
}

fn bounds_of(rect: PixelRect) -> ViewportBounds {
    ViewportBounds {
        left: rect.x as i32,
        top: rect.y as i32,
        right: rect.right() as i32,
        bottom: rect.bottom() as i32,
    }
}

/// `reflow`: lays out the document area `document` (shell client pixels)
/// at the chrome DPI `dpi`. Single pane: the controllers fill it. Split:
/// the pane windows and the divider share it, and each controller fills
/// its pane below the pane's top band.
pub(super) fn place(
    hwnd: HWND,
    state: &Rc<RefCell<AppState>>,
    document: PixelRect,
    dpi: u32,
) -> Placement {
    let single = Placement {
        primary_parent: hwnd,
        primary: bounds_of(document),
        secondary: None,
    };
    let Ok(mut borrowed) = state.try_borrow_mut() else {
        return single;
    };
    let split = &mut borrowed.split;
    split.area = document;
    let (true, Some(windows)) = (split.enabled, split.windows) else {
        return single;
    };
    let rects = split_rects(document, split.ratio, dpi);
    split.rects = rects;
    drop(borrowed);
    for (window, rect) in [
        (windows.left, rects.left),
        (windows.divider, rects.divider),
        (windows.right, rects.right),
    ] {
        super::move_child(window, rect);
        // SAFETY: repaint request for this thread's own window.
        let _ = unsafe { InvalidateRect(Some(window), None, true) };
    }
    let band = PANE_BAND.to_pixels(dpi);
    let inner = |rect: PixelRect| ViewportBounds {
        left: 0,
        top: band.min(rect.height) as i32,
        right: rect.width as i32,
        bottom: rect.height as i32,
    };
    Placement {
        primary_parent: windows.left,
        primary: inner(rects.left),
        secondary: Some(SecondaryPane {
            tab_id: PANE_TAB_ID,
            parent: windows.right,
            bounds: inner(rects.right),
        }),
    }
}

/// Repaints the pane bands (the focused pane changed, or the theme).
fn paint_panes(state: &Rc<RefCell<AppState>>) {
    let windows = state
        .try_borrow()
        .ok()
        .and_then(|state| state.split.windows);
    if let Some(windows) = windows {
        for window in [windows.left, windows.right, windows.divider] {
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(window), None, true) };
        }
    }
}

/// `update_theme`: the panes and the divider follow the new colors.
pub(super) fn theme_changed(state: &Rc<RefCell<AppState>>) {
    paint_panes(state);
}

// ---------------------------------------------------------------------------
// Focus
// ---------------------------------------------------------------------------

/// `poll_webview`: controllers that gained the keyboard focus. The pane
/// the reader is in decides what find, the status bar and F6 work on.
pub(super) fn focus_gained(state: &Rc<RefCell<AppState>>, tabs: &[u64]) {
    if tabs.is_empty() {
        return;
    }
    let changed = {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        if !state.split.enabled {
            return;
        }
        let pane = if tabs.contains(&PANE_TAB_ID) {
            Pane::Right
        } else {
            Pane::Left
        };
        let changed = state.split.focused != pane;
        state.split.focused = pane;
        changed
    };
    if changed {
        paint_panes(state);
        super::input::refresh_find(state);
        refresh_status(state);
    }
}

/// `execute_command`, before the F6 step: with the window split and the
/// focus in the left document, F6 moves into the right document and stays
/// on the document surface. Returns whether it did.
pub(super) fn cycle_into_right_pane(state: &Rc<RefCell<AppState>>) -> bool {
    let Ok((split, focused, in_document)) = state.try_borrow().map(|state| {
        let in_document = state
            .portable
            .try_borrow()
            .is_ok_and(|app| app.focused_surface() == crate::app::FocusSurface::Document);
        (state.split.enabled, state.split.focused, in_document)
    }) else {
        return false;
    };
    if !f6_moves_to_right_pane(split, in_document, focused) {
        return false;
    }
    focus_pane(state, Pane::Right)
}

/// `execute_command`, F6 into the documents (the left pane is entered
/// first), and `refresh_tabs`, a newly selected tab (it shows in the left
/// pane): the reader works in the left pane.
pub(super) fn entered_documents(state: &Rc<RefCell<AppState>>) {
    let changed = state.try_borrow_mut().is_ok_and(|mut state| {
        let changed = state.split.enabled && state.split.focused != Pane::Left;
        state.split.focused = Pane::Left;
        changed
    });
    if changed {
        paint_panes(state);
        super::input::refresh_find(state);
        refresh_status(state);
    }
}

/// Moves the keyboard focus back into the document pane the reader last
/// worked in: the left one, or the right one while side by side has it.
/// Used when the shell window is activated again (`activation`).
pub(super) fn refocus_document(state: &Rc<RefCell<AppState>>) -> bool {
    let pane = state
        .try_borrow()
        .ok()
        .filter(|state| state.split.enabled)
        .map_or(Pane::Left, |state| state.split.focused);
    focus_pane(state, pane)
}

/// Moves the keyboard focus into `pane`'s document.
fn focus_pane(state: &Rc<RefCell<AppState>>, pane: Pane) -> bool {
    let moved = match pane {
        Pane::Left => focus_document(state),
        Pane::Right => {
            let Some(session) = take_session(state) else {
                return false;
            };
            let moved = session
                .host(PANE_TAB_ID)
                .is_some_and(|host| host.move_focus().is_ok());
            restore_session(state, session);
            moved
        }
    };
    if moved {
        let changed = state.try_borrow_mut().is_ok_and(|mut state| {
            let changed = state.split.focused != pane;
            state.split.focused = pane;
            changed
        });
        if changed {
            paint_panes(state);
            super::input::refresh_find(state);
            refresh_status(state);
        }
    }
    moved
}

// ---------------------------------------------------------------------------
// Synchronized scrolling, reload, session
// ---------------------------------------------------------------------------

/// `chrome/links.rs`: the reader scrolled `tab`'s current document to
/// `position`. With synchronized scrolling, the other pane follows: to the
/// same heading when its document has it, else to the same share of its
/// scroll range.
pub(super) fn scrolled(state: &Rc<RefCell<AppState>>, tab: u64, position: &ReadingPosition) {
    let target = {
        let Ok(mut borrowed) = state.try_borrow_mut() else {
            return;
        };
        if !borrowed.split.enabled || !borrowed.split.sync_scroll {
            return;
        }
        let left = borrowed.webview_active;
        let (from, target) = if tab == PANE_TAB_ID {
            (Pane::Right, left)
        } else if Some(tab) == left {
            (Pane::Left, Some(PANE_TAB_ID))
        } else {
            return;
        };
        if !borrowed.split.guard.mirror(from, Instant::now()) {
            return;
        }
        target
    };
    let Some(target) = target else {
        return;
    };
    if let Some(session) = take_session(state) {
        if let Some(host) = session.host(target).filter(|host| host.document_loaded()) {
            let _ = host.restore_reading_position(
                position.anchor(),
                position.anchor_part(),
                position.ratio(),
            );
        }
        restore_session(state, session);
    }
}

/// `chrome::reload_active`: a reload (F5, a theme or a setting change)
/// renders the right pane's document again too.
pub(super) fn reload_pane(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let Some(path) = pane_path(state) else {
        return;
    };
    if let Ok(mut state) = state.try_borrow_mut() {
        state.chrome.note_reloading(PANE_TAB_ID);
    }
    start_render(hwnd, state, PANE_TAB_ID, path);
}

/// The split at exit, for the saved session: the right pane's document,
/// the ratio, synchronized scrolling and the focused pane.
pub(super) fn snapshot(state: &Rc<RefCell<AppState>>) -> Option<(PathBuf, u16, bool, bool)> {
    let path = pane_path(state)?;
    let state = state.try_borrow().ok()?;
    Some((
        path,
        state.split.ratio,
        state.split.sync_scroll,
        state.split.focused == Pane::Right,
    ))
}

/// The session restore: splits the window with `path` in the right pane.
/// The keyboard focus does not move (the restore finishes late); only the
/// pane find and the status follow is restored.
pub(super) fn restore(
    hwnd: HWND,
    state: &Rc<RefCell<AppState>>,
    path: &Path,
    ratio: u16,
    sync_scroll: bool,
    right_focused: bool,
) {
    if state.borrow().split.enabled {
        return;
    }
    {
        let mut state = state.borrow_mut();
        state.split.ratio = clamp_split_ratio(ratio);
        state.split.sync_scroll = sync_scroll;
    }
    if open(hwnd, state, Some(path.to_path_buf()), false) {
        let mut state = state.borrow_mut();
        state.split.focused = if right_focused {
            Pane::Right
        } else {
            Pane::Left
        };
    }
    sync_menu(hwnd, state);
    paint_panes(state);
}

// ---------------------------------------------------------------------------
// Window procedures
// ---------------------------------------------------------------------------

/// A pane window: the controller fills it below a band that marks the
/// pane the reader works in (the accent color; the border color for the
/// other pane). A click on the band moves the focus into its document.
unsafe extern "system" fn pane_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            paint_pane(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN | WM_SETFOCUS => {
            if let Some(shell) = shell_of(hwnd)
                && let Some(state) = state_of(shell)
                && shell_free(&state)
                && !state.borrow().webview_checked_out
            {
                let pane = state
                    .borrow()
                    .split
                    .windows
                    .map(|windows| windows.right == hwnd);
                if let Some(right) = pane {
                    let _ = focus_pane(&state, if right { Pane::Right } else { Pane::Left });
                }
            }
            LRESULT(0)
        }
        // SAFETY: default handling for this window.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// A pane is a sheet (spec 5.10, UI-18): the controller fills it below a
/// 2-DIP band that shows the thread in the pane the reader works in, and
/// the sheet colour in the other. High contrast: Highlight and Window.
fn paint_pane(hwnd: HWND) {
    let colors = shell_of(hwnd).and_then(state_of).and_then(|state| {
        state.try_borrow().ok().map(|state| {
            let focused = state.split.windows.is_some_and(|windows| {
                (windows.right == hwnd) == (state.split.focused == Pane::Right)
            });
            (palette(state.theme), state.theme, focused, state.dpi)
        })
    });
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    let mut client = RECT::default();
    // SAFETY: the client rectangle of this thread's own window.
    if let (Some((colors, theme, focused, dpi)), Ok(())) =
        (colors, unsafe { GetClientRect(hwnd, &mut client) })
    {
        let (sheet, thread) = if theme == EffectiveTheme::HighContrast {
            (
                ColorSpec::System(SystemColorRole::Window),
                ColorSpec::System(SystemColorRole::Highlight),
            )
        } else {
            (colors.sheet, colors.thread)
        };
        fill(dc, &client, native_color(sheet));
        if focused {
            let band = i32::try_from(PANE_BAND.to_pixels(dpi)).unwrap_or(2);
            fill(
                dc,
                &RECT {
                    bottom: client.top + band,
                    ..client
                },
                native_color(thread),
            );
        }
    }
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(hwnd, &paint) };
}

thread_local! {
    /// The pointer is over the divider (it shows its line and grip).
    static DIVIDER_HOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pointer entered the divider: ask for `WM_MOUSELEAVE` and repaint.
fn divider_hover(hwnd: HWND, hot: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    if DIVIDER_HOT.with(|cell| cell.replace(hot)) == hot {
        return;
    }
    if hot {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: a live local structure for this thread's own window.
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }
    // SAFETY: repaint request for this thread's own window.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
}

fn key_down(key: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    (unsafe { GetKeyState(i32::from(key)) }) < 0
}

/// The divider: drag it with the pointer, or focus it (Tab, a click) and
/// use Left and Right (Ctrl for larger steps), Home and End.
unsafe extern "system" fn divider_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shell = shell_of(hwnd);
    match message {
        WM_GETOBJECT if is_uia_root_request(lparam) => {
            // UIA sends WM_GETOBJECT synchronously, also into nested pumps.
            let automation = shell
                .and_then(state_of)
                .and_then(|state| {
                    crate::reentry::read(&state, |state| state.split.divider_automation.clone())
                })
                .flatten();
            automation.map_or_else(
                // SAFETY: default handling for this window.
                || unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
                // SAFETY: this window's own WM_GETOBJECT parameters.
                |automation| unsafe { automation.return_provider(wparam, lparam) },
            )
        }
        WM_LBUTTONDOWN => {
            // SAFETY: capture and focus for this thread's own window.
            unsafe {
                SetCapture(hwnd);
                let _ = SetFocus(Some(hwnd));
            }
            if let Some(state) = shell.and_then(state_of)
                && let Ok(mut state) = state.try_borrow_mut()
            {
                state.split.dragging = state.split.enabled;
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            divider_hover(hwnd, true);
            if let Some(shell) = shell {
                drag(shell);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            divider_hover(hwnd, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: releases this thread's capture; WM_CAPTURECHANGED
            // ends the drag.
            let _ = unsafe { ReleaseCapture() };
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Some(state) = shell.and_then(state_of)
                && let Ok(mut state) = state.try_borrow_mut()
            {
                state.split.dragging = false;
            }
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // SAFETY: shared system cursor.
            if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_SIZEWE) } {
                unsafe { SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        WM_KEYDOWN => {
            let key = divider_key(
                wparam.0 as u16,
                key_down(VK_CONTROL.0),
                key_down(VK_SHIFT.0),
                key_down(VK_MENU.0),
            );
            match (shell, key) {
                (Some(shell), Some(key)) => {
                    let ratio = state_of(shell)
                        .and_then(|state| state.try_borrow().ok().map(|state| state.split.ratio));
                    if let Some(ratio) = ratio {
                        set_ratio(shell, apply_divider_key(ratio, key));
                    }
                    LRESULT(0)
                }
                // SAFETY: default handling for this window.
                _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_divider(hwnd);
            LRESULT(0)
        }
        // A new divider starts cold and so does the next one after this
        // one is gone: the hover line shows only after a WM_MOUSEMOVE that
        // also arms `TrackMouseEvent` for its WM_MOUSELEAVE.
        WM_CREATE | WM_NCDESTROY => {
            reset_divider_hover();
            // SAFETY: default handling for this window.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // SAFETY: default handling for this window.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Forgets the divider's hover state (`WM_CREATE`, `WM_NCDESTROY`).
fn reset_divider_hover() {
    DIVIDER_HOT.with(|cell| cell.set(false));
}

/// The divider follows the pointer during a drag.
fn drag(shell: HWND) {
    let Some(state) = state_of(shell).filter(|state| shell_free(state)) else {
        return;
    };
    let (dragging, area, dpi) = {
        let state = state.borrow();
        (state.split.dragging, state.split.area, state.dpi)
    };
    if !dragging {
        return;
    }
    let mut point = POINT::default();
    // SAFETY: point conversion for this thread's own window.
    let converted =
        unsafe { GetCursorPos(&mut point).is_ok() && ScreenToClient(shell, &mut point).as_bool() };
    if !converted {
        return;
    }
    let x = point.x - i32::try_from(area.x).unwrap_or(0);
    set_ratio(shell, ratio_from_pointer(x, area.width, dpi));
}

/// Applies a new ratio: lays out again and updates the divider's value.
fn set_ratio(shell: HWND, ratio: u16) {
    let Some(state) = state_of(shell).filter(|state| shell_free(state)) else {
        return;
    };
    let (changed, windows, names, automation, dpi) = {
        let mut state = state.borrow_mut();
        let ratio = clamp_split_ratio(ratio);
        let changed = state.split.ratio != ratio;
        state.split.ratio = ratio;
        (
            changed,
            state.split.windows,
            state.split.names.clone(),
            state.split.divider_automation.clone(),
            state.window_dpi,
        )
    };
    if !changed {
        return;
    }
    if let Some(automation) = automation {
        let ratio = state.borrow().split.ratio;
        automation.set_value(divider_value(ratio));
    }
    if let (Some(windows), Some(names)) = (windows, names) {
        let ratio = state.borrow().split.ratio;
        set_text_property(
            &names,
            windows.divider,
            PROPID_ACC_VALUE,
            &divider_value(ratio),
        );
    }
    reflow(shell, dpi);
}

/// The divider is the 8-DIP `deck` gutter between the two sheets (spec
/// 5.10, UI-18). While the pointer is over it, during a drag and with the
/// keyboard focus it shows a 2-DIP `primary` line and, in its middle, a
/// grip of three 4-DIP dots 24 DIPs long; the keyboard focus adds the
/// 2-DIP focus ring. High contrast: Window and Highlight (GDI).
fn paint_divider(hwnd: HWND) {
    let looks = shell_of(hwnd).and_then(state_of).and_then(|state| {
        state.try_borrow().ok().map(|state| {
            (
                palette(state.theme),
                state.theme,
                state.dpi,
                state.split.dragging,
            )
        })
    });
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    let mut client = RECT::default();
    // SAFETY: the client rectangle of this thread's own window.
    if let (Some((colors, theme, dpi, dragging)), Ok(())) =
        (looks, unsafe { GetClientRect(hwnd, &mut client) })
    {
        // SAFETY: reads this thread's focus window.
        let focused = unsafe { GetFocus() } == hwnd;
        let active = focused || dragging || DIVIDER_HOT.with(std::cell::Cell::get);
        let high_contrast = theme == EffectiveTheme::HighContrast;
        let (deck, line) = if high_contrast {
            (
                ColorSpec::System(SystemColorRole::Window),
                ColorSpec::System(SystemColorRole::Highlight),
            )
        } else {
            (colors.deck, colors.primary)
        };
        let px = |value: u32| super::render2d::px(value, dpi);
        let middle = (client.left + client.right) / 2;
        let width = px(crate::theme::metrics::THREAD_WIDTH).min(client.right - client.left);
        let bar = RECT {
            left: middle - width / 2,
            right: middle - width / 2 + width,
            ..client
        };
        let centre = (client.top + client.bottom) / 2;
        let dot = px(4).min(client.right - client.left);
        let dots: Vec<RECT> = [-1, 0, 1]
            .iter()
            .map(|step| {
                let y = centre + step * px(10) - dot / 2;
                RECT {
                    left: middle - dot / 2,
                    top: y,
                    right: middle - dot / 2 + dot,
                    bottom: y + dot,
                }
            })
            .collect();
        let painted = !high_contrast
            && super::render2d::paint(dc, &client, dpi, |canvas| {
                canvas.fill(&client, native_color(deck));
                if active {
                    canvas.fill(&bar, native_color(line));
                    for dot in &dots {
                        canvas.fill_round(dot, native_color(line), dot.right - dot.left);
                    }
                }
                if focused {
                    canvas.focus_ring(&client, native_color(line), px(4));
                }
            });
        if !painted {
            fill(dc, &client, native_color(deck));
            if active {
                fill(dc, &bar, native_color(line));
                for dot in &dots {
                    fill(dc, dot, native_color(line));
                }
            }
            if focused {
                let ring = px(crate::theme::metrics::FOCUS_RING);
                for step in 0..ring.max(1) {
                    super::style::frame_round(
                        dc,
                        &super::style::inset(&client, step, step),
                        native_color(line),
                        0,
                    );
                }
            }
        }
    }
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(hwnd, &paint) };
}
