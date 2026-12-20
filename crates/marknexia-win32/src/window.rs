//! Raw Win32 shell. All HWND and WebView2 COM state stays on the owning STA.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
};

use marknexia_core::contracts::AppTheme;
use marknexia_rendering::{PageIdentity, PageKind};
use marknexia_webview::{
    environment::StaApartment, host::HostColor, policy::HostDocument, protocol::PageToHost,
    session::WebViewSession,
};
use windows::{
    Win32::{
        Foundation::{
            COLORREF, CloseHandle, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT,
            SetLastError, WIN32_ERROR, WPARAM,
        },
        Graphics::{
            Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::{
                BeginPaint, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT,
                COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateSolidBrush, DT_CENTER,
                DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawFocusRect, EndPaint,
                FillRect, FrameRect, GetSysColor, GetSysColorBrush, HBRUSH, HDC, HGDIOBJ,
                InvalidateRect, PAINTSTRUCT, SelectObject, SetBkColor, SetBkMode, SetTextColor,
                TRANSPARENT, UpdateWindow,
            },
        },
        Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
            Threading::{CreateEventW, SetEvent},
        },
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED, SetWindowTheme},
            HiDpi::{
                AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                GetDpiForWindow, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT},
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
                FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                BS_OWNERDRAW, CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
                DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetMessageW,
                GetParent, GetWindowLongPtrW, GetWindowTextW, IDC_ARROW, IsWindowVisible,
                LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOW,
                SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
                ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
                WM_CAPTURECHANGED, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT,
                WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM,
                WM_ERASEBKGND, WM_GETOBJECT, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
                WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
                WM_TIMER, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{Error, PCWSTR, w},
};

use crate::{
    accessibility::{
        self, TabHit,
        native::{NativeAccessibility, SelectTab, is_uia_root_request},
        tab_slot,
    },
    app::{AppState as PortableAppState, FocusSurface},
    documents::{
        self, RenderJob, RenderOutcome, RenderPool, RenderTickets, StartupSignal, StartupTracker,
    },
    keyboard::{KeyChord, ShellCommand, route_key},
    layout::{Dip, PixelRect, ShellLayout, ShellLayoutRequest},
    tabs::TabId,
    theme::{ColorSpec, EffectiveTheme, SystemColorRole, motion, palette, resolve_theme},
};

// Focus leaves with the foreground and comes back with it.
mod activation;
// Shell chrome ported from the .NET MainWindow (toolbar, menu, sidebar,
// diagnostics bar, settings). Hooks into this file are marked "chrome:".
mod breadcrumb;
// The integrated frame: title band hit testing and caption buttons (UI
// revamp phase 6b). Hooks into this file are marked "frame:".
mod caption;
mod chrome;
// The DirectComposition surface of the tab strip (phase 6c).
mod composition;
mod details;
mod diagnostics;
// The handbook tab and the per-screen help (Rust edition only, HELP-1 to
// HELP-8). Hooks into this file are marked "handbook:".
mod dialog_look;
mod dialogs;
// Optional editing (EDIT-1 to EDIT-12): the source pane, Save, New, Rename.
mod editing;
mod handbook;
mod menu_strip;
mod menu_theme;
// Settings > Reading preferences (Rust edition only, RP-7).
mod anim;
mod app_icon;
mod library_page;
mod preferences;
mod render2d;
mod settings_bridge;
mod shell_ops;
mod sidebar;
mod status_paint;
mod style;
mod tab_look;
mod toolbar;
// Find in page, drag and drop, single instance, tab close and reorder.
mod input;
// The WebView2 missing-runtime state and its user-initiated install. Hooks
// into this file are marked "runtime:".
mod runtime;
// Native adapters of the portable updater (`marknexia-update`). Hooks into
// this file are marked "update:".
mod update_native;
// Reading progress per document and session restore (Rust edition only,
// RS-1 to RS-9). Hooks into this file are marked "reading:".
mod reading_state;
// Side-by-side reading (Rust edition only, SBS-1 to SBS-9). Hooks into
// this file are marked "split:".
mod split;

const CLASS_NAME: PCWSTR = w!("MarknexiaRustWindow");
const TAB_CLASS_NAME: PCWSTR = w!("MarknexiaRustTabStrip");
/// Applies a UIA-initiated selection to the WebView outside the UIA call.
const WM_APPLY_WEBVIEW_SELECTION: u32 = WM_APP + 1;
/// A render worker queued a result on the render channel.
const WM_RENDER_COMPLETE: u32 = WM_APP + 2;
/// Runs the Open dialog from the top-level loop, outside the button's
/// WM_COMMAND notification.
const WM_OPEN_DIALOG: u32 = WM_APP + 3;
const COMMAND_OPEN_ID: usize = 1001;
/// Worker stack for the recursive Markdown, math and sanitizer passes.
const RENDER_STACK_BYTES: usize = 8 * 1024 * 1024;
const WINDOW_TITLE: PCWSTR = w!("Marknexia");

#[derive(Debug)]
pub enum WindowError {
    Dpi(Error),
    Module(Error),
    Cursor(Error),
    Register(Error),
    Create(Error),
    Child(Error),
    State,
    MessageLoop(Error),
}

#[derive(Clone, Copy)]
struct ShellControls {
    command: HWND,
    tabs: HWND,
    sidebar: HWND,
    find: HWND,
    status: HWND,
}

struct AppState {
    portable: Rc<RefCell<PortableAppState>>,
    controls: Option<ShellControls>,
    webview: Option<WebViewSession>,
    apartment: Option<Rc<StaApartment>>,
    page_observer: Option<Rc<dyn Fn(PageToHost)>>,
    accessibility: Option<NativeAccessibility>,
    uia_selection: Option<Rc<SelectTab>>,
    /// True while the WebView session is taken out for a COM call. A
    /// reentrant selection must not report success while the active
    /// controller cannot be switched.
    webview_checked_out: bool,
    /// Tab whose controller the WebView session last made visible.
    webview_active: Option<u64>,
    readiness: Option<Readiness>,
    /// Dark-theme brushes for standard controls and the frame background;
    /// `None` in light and high-contrast themes (system colors apply).
    brushes: Option<ThemeBrushes>,
    /// Environment-level problem (WebView2 or COM unavailable, WebView2
    /// failure); shown when the active tab has nothing more specific.
    shell_error: Option<String>,
    /// Transient message (a failed selection or dialog); cleared when the
    /// active tab changes.
    notice: Option<String>,
    /// The hovered or focused link's resolved target (`chrome::links`),
    /// shown before anything else, as a browser shows the link URL.
    link_hover: Option<String>,
    /// Per-document open/render failures, by tab.
    tab_errors: BTreeMap<u64, String>,
    /// The chrome DPI: the window DPI scaled by the interface zoom.
    dpi: u32,
    /// The DPI of the window's monitor, before the interface zoom.
    window_dpi: u32,
    theme: EffectiveTheme,
    destroyed: bool,
    /// Renders in flight, by tab; stale results are discarded.
    renders: RenderTickets,
    /// Bounded worker pool, started with the first render.
    render_pool: Option<RenderPool>,
    render_sender: mpsc::Sender<RenderOutcome>,
    render_results: mpsc::Receiver<RenderOutcome>,
    /// Results arrived while the session was checked out; the message loop
    /// applies them after the outer call returns.
    render_results_deferred: bool,
    /// Decides FirstRender versus StartupFailed (exactly one, once).
    startup: StartupTracker,
    /// Tabs whose rendered Markdown document is in the WebView session.
    rendered_tabs: BTreeSet<u64>,
    /// chrome: toolbar, sidebar, diagnostics bar and settings.
    chrome: chrome::ChromeState,
    /// Find, drag and drop, activation and tab-pointer state (`input`).
    input: input::InputState,
    /// runtime: the WebView2 missing-runtime state.
    runtime: runtime::RuntimeUi,
    /// The start-page tab (no document), re-rendered on theme changes.
    welcome_tab: Option<u64>,
    /// handbook: the handbook tab (no file) and the page it shows.
    handbook: Option<(u64, crate::help::HelpPage)>,
    /// Document statistics and scroll progress per tab (`details`).
    details: details::DetailsState,
    /// split: the second document pane, its windows and the divider.
    split: split::SplitUi,
}

impl AppState {
    fn new() -> Self {
        let (render_sender, render_results) = mpsc::channel();
        Self {
            renders: RenderTickets::new(),
            render_pool: None,
            render_results_deferred: false,
            startup: StartupTracker::default(),
            render_sender,
            render_results,
            rendered_tabs: BTreeSet::new(),
            chrome: chrome::ChromeState::new(),
            input: input::InputState::default(),
            runtime: runtime::RuntimeUi::new(),
            welcome_tab: None,
            handbook: None,
            details: details::DetailsState::default(),
            split: split::SplitUi::new(),
            portable: Rc::new(RefCell::new(PortableAppState::new())),
            controls: None,
            webview: None,
            apartment: None,
            page_observer: None,
            accessibility: None,
            uia_selection: None,
            webview_checked_out: false,
            webview_active: None,
            readiness: None,
            brushes: None,
            shell_error: None,
            notice: None,
            link_hover: None,
            tab_errors: BTreeMap::new(),
            dpi: 96,
            window_dpi: 96,
            theme: EffectiveTheme::Light,
            destroyed: false,
        }
    }
}

struct CreatePayload {
    // GWLP_USERDATA owns exactly one boxed strong handle, so the slot has a
    // stable address independent of the Rc allocation.
    #[allow(clippy::redundant_allocation)]
    state: Option<Box<Rc<RefCell<AppState>>>>,
}

pub fn run() -> Result<(), WindowError> {
    let arguments: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // update: `--post-update-health <nonce>` starts a new version for its
    // health check: no documents, no single-instance hand-off (the old
    // version is still running), and an acknowledgement once ready.
    let health = marknexia_update::activation::health_nonce_from_arguments(&arguments);
    // update: a normal start first resolves an interrupted update, then
    // runs a newer active portable version instead of this one.
    if health.is_none() && update_native::forward_to_active_version(&arguments) {
        return Ok(());
    }
    // Single instance (.NET `OnLaunched`): a later launch hands its command
    // line to the running instance and exits.
    let primary = if health.is_some() {
        None
    } else {
        match input::claim_instance() {
            crate::single_instance::native::Claim::HandedOff => return Ok(()),
            crate::single_instance::native::Claim::Primary(primary) => Some(primary),
            crate::single_instance::native::Claim::Standalone => None,
        }
    };
    let paths = if health.is_some() {
        Vec::new()
    } else {
        documents::startup_paths(arguments)
    };
    enable_dpi().map_err(WindowError::Dpi)?;
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(WindowError::Module)?;
    let instance = HINSTANCE(module.0);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(WindowError::Cursor)?;
    for class in [
        WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            hCursor: cursor,
            hIcon: app_icon::class_icon(instance),
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
            ..Default::default()
        },
        WNDCLASSW {
            lpfnWndProc: Some(tab_proc),
            hInstance: instance,
            lpszClassName: TAB_CLASS_NAME,
            hCursor: cursor,
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
            ..Default::default()
        },
    ] {
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(WindowError::Register(Error::from_thread()));
        }
    }
    let mut payload = CreatePayload {
        state: Some(Box::new(Rc::new(RefCell::new(AppState::new())))),
    };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS_NAME,
            WINDOW_TITLE,
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1100,
            760,
            None,
            None,
            Some(instance),
            Some((&mut payload as *mut CreatePayload).cast::<c_void>()),
        )
    }
    .map_err(WindowError::Create)?;
    app_icon::apply(hwnd);
    size_for_dpi(hwnd);
    // reading: load the reading state before startup renders arrive.
    reading_state::install(hwnd, health.is_some(), &paths);
    // library: favorites, bookmarks and search history (COL-2), before
    // the home page renders.
    chrome::library_install();
    if let Err(error) = initialize(hwnd, instance, paths, health) {
        let _ = unsafe { DestroyWindow(hwnd) };
        return Err(error);
    }
    input::serve_activations(hwnd, primary);
    let mut msg = MSG::default();
    loop {
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if status.0 == -1 {
            let error = Error::from_thread();
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(WindowError::MessageLoop(error));
        }
        if status.0 == 0 {
            break;
        }
        // chrome: Escape, Enter and Down in the tree filter box come first,
        // because Escape would otherwise close the find bar.
        // menu strip: Alt, F10, Alt+F/V/S/H and the strip's own keys,
        // only while it replaces the menu bar.
        let handled = menu_strip::translate(hwnd, &msg)
            || chrome::translate_filter_key(hwnd, &msg)
            || (msg.message == WM_KEYDOWN
                && (input::route_key(hwnd, msg.hwnd, msg.wParam.0 as u16)
                    || route_native_key(hwnd, msg.wParam.0 as u16)));
        // chrome: .NET accelerators, Tab traversal, list activation.
        // editing: Ctrl+E, Ctrl+S, Ctrl+N and F2, only while editing is on.
        let handled =
            handled || editing::translate(hwnd, &msg) || chrome::translate_message(hwnd, &msg);
        if !handled {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        poll_webview(hwnd);
        // Work that arrived while an outer frame held the state (input).
        input::run_deferred(hwnd);
        // Results that arrived while an outer call held the session.
        apply_deferred_render_results(hwnd);
        // runtime: WebView2 setup progress and results.
        runtime::poll(hwnd);
        // reading: the session restore, saved positions and debounced saves.
        reading_state::tick(hwnd);
        // Work still queued (its wake-up consumed by a pump inside the tail
        // work) gets exactly one new wake-up, so the loop never blocks.
        input::rearm_wake();
    }
    Ok(())
}

/// Sizes the new, still hidden window for its monitor's DPI: a client area
/// of 1100 × 760 DIPs (with the menu bar), clamped to the work area, so a
/// high-DPI monitor does not start in the compact layout.
fn size_for_dpi(hwnd: HWND) {
    use windows::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::{HiDpi::AdjustWindowRectExForDpi, WindowsAndMessaging::SWP_NOMOVE},
    };
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let mut frame = RECT::default();
    // The menu bar is attached later by `chrome::install`; count it now.
    if unsafe {
        AdjustWindowRectExForDpi(
            &mut frame,
            WS_OVERLAPPEDWINDOW,
            true,
            WINDOW_EX_STYLE::default(),
            dpi,
        )
    }
    .is_err()
    {
        return;
    }
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = if unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
    }
    .as_bool()
    {
        let area = monitor.rcWork;
        (
            u32::try_from(area.right - area.left).unwrap_or(u32::MAX),
            u32::try_from(area.bottom - area.top).unwrap_or(u32::MAX),
        )
    } else {
        (u32::MAX, u32::MAX)
    };
    let (width, height) = crate::layout::initial_window_size(
        dpi,
        (
            u32::try_from(frame.right - frame.left).unwrap_or(0),
            u32::try_from(frame.bottom - frame.top).unwrap_or(0),
        ),
        work,
    );
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            i32::try_from(width).unwrap_or(i32::MAX),
            i32::try_from(height).unwrap_or(i32::MAX),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

fn child_style(extra: u32) -> WINDOW_STYLE {
    WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | extra)
}

fn create_child(
    parent: HWND,
    instance: HINSTANCE,
    class: PCWSTR,
    title: PCWSTR,
    style: WINDOW_STYLE,
    id: isize,
) -> Result<HWND, WindowError> {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            title,
            style,
            0,
            0,
            0,
            0,
            Some(parent),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                id as *mut c_void,
            )),
            Some(instance),
            None,
        )
    }
    .map_err(WindowError::Child)
}

fn initialize(
    hwnd: HWND,
    instance: HINSTANCE,
    paths: Vec<PathBuf>,
    health: Option<String>,
) -> Result<(), WindowError> {
    let controls = ShellControls {
        command: create_child(
            hwnd,
            instance,
            w!("BUTTON"),
            // .NET `OpenFileButton` automation name.
            w!("Open Markdown file"),
            // Owner-drawn: themed push buttons ignore documented dark styles.
            child_style(BS_OWNERDRAW as u32),
            1001,
        )?,
        tabs: create_child(hwnd, instance, TAB_CLASS_NAME, w!(""), child_style(0), 1002)?,
        // chrome: the sidebar view selector (.NET `SidebarModeSelector`).
        sidebar: sidebar::create_mode_selector(hwnd, instance)?,
        find: create_child(
            hwnd,
            instance,
            w!("EDIT"),
            w!("Find"),
            // ES_AUTOHSCROLL; no border of its own: the shell window
            // paints the find field's frame around it (spec 5.7, UI-16).
            child_style(0x80),
            1004,
        )?,
        status: create_child(
            hwnd,
            instance,
            w!("STATIC"),
            w!("Ready"),
            // SS_NOPREFIX | SS_CENTERIMAGE | SS_ENDELLIPSIS: one centred line.
            // Not a tab stop: a status text is not interactive and shows no
            // focus (the .NET status TextBlock is not a tab stop either).
            WINDOW_STYLE(child_style(0x80 | 0x200 | 0x4000).0 & !WS_TABSTOP.0),
            1005,
        )?,
    };
    // The status text paints its facts without the percent read (UI-32).
    status_paint::install(controls.status);
    let state = unsafe { app_state_handle(hwnd) }.ok_or(WindowError::State)?;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let portable = {
        let mut state = state.borrow_mut();
        state.controls = Some(controls);
        state.window_dpi = dpi;
        state.dpi = crate::zoom::chrome_dpi(dpi);
        state.readiness = Some(Readiness::create(health));
        Rc::clone(&state.portable)
    };
    // chrome: controls, menu and saved settings, before startup renders.
    chrome::install(hwnd, instance, &state)?;
    // frame: the install may have replaced the tab strip (phase 6c).
    let controls = state.borrow().controls.unwrap_or(controls);
    let close_callback = input::initialize(hwnd, instance, &state, controls.find)?;
    // Placeholder tabs only without documents. Document renders start before
    // the window is shown and overlap WebView2 startup.
    // Document mode follows the requested paths, not the tabs that opened:
    // paths that could not get a tab still mean the startup failed.
    let document_mode = !paths.is_empty();
    let startup_documents = {
        let mut app = portable.borrow_mut();
        if paths.is_empty() {
            // The start page (.NET `WelcomePanel`), one tab, rendered like
            // a document below.
            let _ = app.open_tab(documents::WELCOME_TITLE);
            Vec::new()
        } else {
            paths
                .into_iter()
                .filter_map(|path| {
                    app.open_tab(documents::tab_title(&path))
                        .ok()
                        .map(|id| (id, path))
                })
                .collect::<Vec<_>>()
        }
    };
    {
        // Startup tabs: the document tabs, or the active placeholder.
        let startup_tabs: Vec<u64> = if document_mode {
            startup_documents.iter().map(|(id, _)| id.get()).collect()
        } else {
            portable
                .borrow()
                .active_tab()
                .map(TabId::get)
                .into_iter()
                .collect()
        };
        let mut state = state.borrow_mut();
        state.startup = StartupTracker::new(document_mode, startup_tabs);
    }
    for (tab_id, path) in startup_documents {
        start_render(hwnd, &state, tab_id.get(), path);
    }
    if !document_mode {
        // The start page renders through the document pipeline, so it
        // has the themed template; it stays the startup tab.
        let welcome = portable.borrow().active_tab();
        if let Some(welcome) = welcome {
            state.borrow_mut().welcome_tab = Some(welcome.get());
            render_welcome(hwnd, &state, welcome.get());
        }
    }
    // Every startup render may already have failed to queue.
    update_startup_readiness(&state);
    // UIA delivers `Select` inside an input-synchronous cross-process call,
    // where WebView2 rejects outgoing COM (0x802A000C). Acknowledgement
    // contract: on return, portable selection, the repainted tab strip, and
    // UIA state agree; the WebView switch is posted and runs on the next loop
    // turn. If that switch fails, selection reverts to the tab the WebView
    // still shows and UIA observers get the matching events.
    let select_callback: Rc<SelectTab> =
        Rc::new(move |tab_id: TabId| select_from_automation(hwnd, tab_id));
    let accessibility = NativeAccessibility::new(
        controls.tabs,
        Rc::downgrade(&portable),
        Rc::downgrade(&select_callback),
        Rc::downgrade(&close_callback),
    );
    {
        let mut state = state.borrow_mut();
        state.accessibility = Some(accessibility);
        state.uia_selection = Some(select_callback);
    }
    // Lay out and paint the native shell before WebView2 startup so the
    // window appears without waiting for the browser process.
    update_theme(hwnd);
    reflow(hwnd, dpi);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
    }
    // update: the health check's "shell visible" probe.
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if let Some(readiness) = state.borrow_mut().readiness.as_mut() {
        readiness.shell_shown(visible);
    }
    match StaApartment::enter() {
        Ok(apartment) => {
            let apartment = Rc::new(apartment);
            // runtime: without an Evergreen runtime no session is created;
            // the shell shows the missing-runtime state instead.
            if runtime::runtime_missing() {
                // The STA stays entered: the Open dialog and UIA need COM.
                state.borrow_mut().apartment = Some(apartment);
                runtime::show_missing(hwnd, &state);
            } else {
                start_session(hwnd, &state, apartment);
            }
        }
        Err(error) => {
            let mut state = state.borrow_mut();
            state.shell_error = Some(format!("COM STA unavailable: {error:?}"));
            let signal = state.startup.webview_unavailable();
            state.apply_startup(signal);
        }
    }
    // Apply theme and bounds to the WebView session created above.
    update_theme(hwnd);
    reflow(hwnd, dpi);
    // With document paths and no WebView2 nothing can render: signal
    // StartupFailed now so a harness does not wait for its timeout.
    update_startup_readiness(&state);
    refresh_status(&state);
    update_window_title(&state);
    // chrome: restore the saved repository, show the chrome state.
    chrome::after_startup(hwnd, &state, document_mode);
    // reading: restore the saved tabs (checked off the UI thread).
    reading_state::start_restore(hwnd, &state);
    chrome::library_after_startup(&state);
    Ok(())
}

/// runtime: WebView2 was installed from the missing-runtime state. The
/// session starts now; documents rendered while it was missing were not
/// kept, so they render again and join the session when they arrive.
fn start_after_install(hwnd: HWND) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let apartment = {
        let state = state.borrow();
        if state.destroyed || state.webview.is_some() || state.webview_checked_out {
            return;
        }
        state.apartment.clone()
    };
    let Some(apartment) = apartment else {
        return;
    };
    state.borrow_mut().shell_error = None;
    let documents = state.borrow().chrome.document_tabs();
    for (tab_id, path) in documents {
        state.borrow_mut().tab_errors.remove(&tab_id);
        start_render(hwnd, &state, tab_id, path);
    }
    start_session(hwnd, &state, apartment);
    let dpi = state.borrow().window_dpi;
    update_theme(hwnd);
    reflow(hwnd, dpi);
    refresh_status(&state);
}

/// Creates the WebView session with every tab that is not waiting for its
/// render (placeholders get their text document), shows the active tab and
/// starts environment creation. A failed start keeps the shell usable and
/// reports WebView2 as unavailable.
fn start_session(hwnd: HWND, state: &Rc<RefCell<AppState>>, apartment: Rc<StaApartment>) {
    let portable = Rc::clone(&state.borrow().portable);
    // Until the session is stored, a reentrant UIA Select must not
    // report success against a controller it cannot reach.
    state.borrow_mut().webview_checked_out = true;
    let observer: Rc<dyn Fn(PageToHost)> = input::page_observer(state);
    let mut session = WebViewSession::new(
        Rc::clone(&apartment),
        hwnd,
        webview_folder(),
        Rc::downgrade(&observer),
    );
    let (tabs, active) = {
        let app = portable.borrow();
        (
            app.tabs()
                .tabs()
                .iter()
                .map(|tab| (tab.id(), tab.title().to_owned()))
                .collect::<Vec<_>>(),
            app.active_tab(),
        )
    };
    let mut startup_error = None;
    // Placeholders that could not join the session (or be shown):
    // as startup tabs they resolve as failed, never stay pending.
    let mut failed_placeholders = Vec::new();
    for (tab_id, title) in tabs {
        // Document tabs join the session when their render arrives.
        if state.borrow().renders.is_pending(tab_id.get()) {
            continue;
        }
        // A tab without a pending render (the start page after a
        // WebView2 install): its shell page, on the themed template.
        let handbook = state
            .borrow()
            .handbook
            .filter(|(tab, _)| *tab == tab_id.get())
            .map(|(_, page)| page);
        let (kind, markdown) = if state.borrow().welcome_tab == Some(tab_id.get()) {
            (PageKind::Home, chrome::home_page())
        } else if let Some(page) = handbook {
            (PageKind::Handbook, page.markdown())
        } else {
            (PageKind::Document, documents::markdown_text(&title))
        };
        let theme = app_theme(state);
        let document = text_document(kind, tab_id.get(), &title, &markdown, theme);
        let added = document.and_then(|document| {
            session
                .add_document(document)
                .map_err(|error| format!("{error:?}"))
        });
        if let Err(error) = added {
            startup_error = Some(format!("WebView2 document: {error}"));
            failed_placeholders.push(tab_id.get());
        }
    }
    let mut shown = None;
    if let Some(active) = active {
        if session.select_tab(active.get()).is_ok() {
            shown = Some(active.get());
        } else if !state.borrow().renders.is_pending(active.get()) {
            // A placeholder that cannot be shown; a document tab
            // whose render is pending is expected to be unselectable.
            failed_placeholders.push(active.get());
        }
    }
    {
        let mut state = state.borrow_mut();
        for tab_id in failed_placeholders {
            let signal = state.startup.failed(tab_id);
            state.apply_startup(signal);
        }
    }
    match session.start() {
        Ok(()) => {
            let mut state = state.borrow_mut();
            state.webview_checked_out = false;
            state.webview_active = shown;
            state.webview = Some(session);
            state.apartment = Some(apartment);
            state.page_observer = Some(observer);
            state.shell_error = startup_error;
        }
        Err(error) => {
            let _ = session.close();
            drop(session);
            let mut state = state.borrow_mut();
            state.webview_checked_out = false;
            // The STA stays entered without WebView2: the Open dialog
            // and UIA still need COM on this thread.
            state.apartment = Some(apartment);
            state.shell_error = Some(format!("WebView2 unavailable: {error:?}"));
            let signal = state.startup.webview_unavailable();
            state.apply_startup(signal);
        }
    }
}

/// A page the shell writes itself (the start page, an error message) from
/// Markdown, through the document renderer: the themed template, its
/// stylesheet, the sanitizer and the page policy, so no shell page ever
/// renders unstyled. Text from elsewhere must be escaped with
/// `documents::markdown_text` first.
fn text_document(
    kind: PageKind,
    tab_id: u64,
    title: &str,
    markdown: &str,
    theme: AppTheme,
) -> Result<HostDocument, String> {
    documents::build_shell_page_as(kind, tab_id, title, markdown, theme, page_identity)
        .map_err(|error| format!("{error}"))
}

/// The document theme for the current preference.
fn app_theme(state: &Rc<RefCell<AppState>>) -> AppTheme {
    let preference = crate::reentry::read(state, |state| {
        crate::reentry::read(&state.portable, |app| app.theme())
    })
    .flatten()
    .unwrap_or(crate::theme::ThemePreference::System);
    // Windows high contrast needs no substitution here (RP-1): the
    // browser's forced colors mode replaces every theme's colors.
    preference.document_theme()
}

/// Renders (or re-renders, after a theme change or a change of the
/// library lists) the start page in `tab` on the render pool, like a
/// document but from the shell's own Markdown (the home page, COL-6): no
/// file, no recent-file entry, no repository detection.
fn render_welcome(hwnd: HWND, state: &Rc<RefCell<AppState>>, tab: u64) {
    queue_render(hwnd, state, tab, PathBuf::new(), Some(chrome::home_page()));
}

/// chrome: after a theme change, the start page follows the new theme
/// (documents reload through `reload_active`).
fn rerender_shell_pages(hwnd: HWND) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let welcome = crate::reentry::read(&state, |state| state.welcome_tab).flatten();
    let open = welcome.is_some_and(|tab| {
        crate::reentry::read(&state, |state| {
            crate::reentry::read(&state.portable, |app| {
                app.tabs()
                    .tabs()
                    .iter()
                    .any(|candidate| candidate.id().get() == tab)
            })
        })
        .flatten()
        .unwrap_or(false)
    });
    match welcome {
        Some(tab) if open => render_welcome(hwnd, &state, tab),
        _ => {
            let _ = crate::reentry::write(&state, |state| state.welcome_tab = None);
        }
    }
    handbook::rerender(hwnd, &state);
}

/// A fresh per-document page identity from the OS RNG. `PageIdentity`
/// rejects all-zero values; a zero draw (never expected) is retried.
fn page_identity() -> Result<PageIdentity, String> {
    for _ in 0..4 {
        let mut bytes = [0_u8; 32];
        // SAFETY: the buffer is a live local; the system-preferred RNG needs
        // no algorithm handle and is callable from any thread.
        unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
            .ok()
            .map_err(|error| format!("BCryptGenRandom failed: {error}"))?;
        let mut document_id = [0_u8; 16];
        let mut nonce = [0_u8; 16];
        document_id.copy_from_slice(&bytes[..16]);
        nonce.copy_from_slice(&bytes[16..]);
        if let Ok(identity) = PageIdentity::new(document_id, nonce) {
            return Ok(identity);
        }
    }
    Err("the OS RNG returned zero bytes".to_owned())
}

/// Queues `path` on the bounded render pool. Workers own only `Send` data:
/// they read, render and build the `HostDocument` off the UI thread, never
/// touch HWND state, `AppState` or WebView2, and wake the UI thread with
/// `WM_RENDER_COMPLETE` after queueing the result.
fn start_render(hwnd: HWND, state: &Rc<RefCell<AppState>>, tab_id: u64, path: PathBuf) {
    queue_render(hwnd, state, tab_id, path, None);
}

/// `start_render`, or with `builtin` Markdown (the start page) instead of
/// the file at `path`.
fn queue_render(
    hwnd: HWND,
    state: &Rc<RefCell<AppState>>,
    tab_id: u64,
    path: PathBuf,
    builtin: Option<String>,
) {
    let theme = app_theme(state);
    // editing: the editor's text renders in place of the file (EDIT-7).
    let edited = builtin
        .is_none()
        .then(|| editing::source_for_render(tab_id, &path))
        .flatten();
    let mut guard = state.borrow_mut();
    let state_ref = &mut *guard;
    let (title, page) = if builtin.is_some() {
        // handbook: the handbook tab has its own title.
        if state_ref.handbook.is_some_and(|(tab, _)| tab == tab_id) {
            (crate::help::HANDBOOK_TITLE.to_owned(), PageKind::Handbook)
        } else {
            (documents::WELCOME_TITLE.to_owned(), PageKind::Home)
        }
    } else {
        (documents::tab_title(&path), PageKind::Document)
    };
    let (ticket, cancelled) = state_ref.renders.begin(tab_id);
    state_ref.tab_errors.remove(&tab_id);
    if builtin.is_none() {
        // chrome: tab location, recent files, repository root detection.
        state_ref.chrome.note_render(tab_id, &path);
    }
    let allow_remote_assets = state_ref.chrome.allow_remote_assets();
    let render_text_diagrams = state_ref.chrome.render_text_diagrams();
    let reading = state_ref.chrome.reading();
    // The document's asset root (.NET `ResolveRepositoryRootForDocument`);
    // the worker falls back to detection.
    let asset_root_hint = builtin
        .is_none()
        .then(|| state_ref.chrome.asset_root_hint(&path))
        .flatten();
    let pool = state_ref.render_pool.get_or_insert_with(|| {
        let window = hwnd.0 as isize;
        let notify: documents::Notify = Arc::new(move || {
            // SAFETY: PostMessageW may target a window owned by another
            // thread; after the window is destroyed the post just fails.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut c_void)),
                    WM_RENDER_COMPLETE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        });
        RenderPool::new(
            RenderPool::default_workers(),
            RENDER_STACK_BYTES,
            page_identity,
            state_ref.render_sender.clone(),
            notify,
        )
    });
    let submitted = pool.submit(RenderJob {
        tab_id,
        ticket,
        path,
        title,
        theme,
        allow_remote_assets,
        render_text_diagrams,
        reading,
        builtin,
        edited,
        page,
        asset_root_hint,
        cancelled,
    });
    if let Err(error) = submitted {
        state_ref.renders.cancel(tab_id);
        state_ref
            .tab_errors
            .insert(tab_id, format!("Could not start rendering: {error}"));
        let signal = state_ref.startup.failed(tab_id);
        state_ref.apply_startup(signal);
    }
}

/// Applies queued render results on the UI thread: results for closed tabs
/// are dropped, others join the WebView session.
fn apply_render_results(hwnd: HWND) {
    // SAFETY: `hwnd` is this thread's shell window; the handle helper returns
    // a scoped strong reference and no borrow.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    if !shell_free(&state) {
        // Dispatched by a nested pump while an outer frame holds the state.
        input::defer_render_results();
        return;
    }
    if state.borrow().webview_checked_out {
        // An outer call holds the WebView session. The message loop applies
        // the results once that call returns; nothing is re-posted.
        state.borrow_mut().render_results_deferred = true;
        return;
    }
    state.borrow_mut().render_results_deferred = false;
    let outcomes: Vec<RenderOutcome> = state.borrow().render_results.try_iter().collect();
    for outcome in outcomes {
        apply_render_outcome(&state, outcome);
    }
    update_startup_readiness(&state);
    refresh_status(&state);
}

fn apply_deferred_render_results(hwnd: HWND) {
    // SAFETY: as in `apply_render_results`.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let ready = {
        let state = state.borrow();
        state.render_results_deferred && !state.webview_checked_out
    };
    if ready {
        apply_render_results(hwnd);
    }
}

fn apply_render_outcome(state: &Rc<RefCell<AppState>>, outcome: RenderOutcome) {
    let RenderOutcome {
        tab_id,
        ticket,
        result,
        outline,
        details,
    } = outcome;
    let portable = Rc::clone(&state.borrow().portable);
    let title = portable
        .borrow()
        .tabs()
        .tabs()
        .iter()
        .find(|tab| tab.id().get() == tab_id)
        .map(|tab| tab.title().to_owned())
        // split: the right pane's document has no tab.
        .or_else(|| split::pane_title(state, tab_id));
    let accepted = state.borrow_mut().renders.complete(tab_id, ticket);
    let (Some(title), true) = (title, accepted) else {
        // The tab closed (or re-rendered) while this render was in flight.
        return;
    };
    // chrome: outline, diagnostics; a failed reload keeps its document.
    let Some(result) = chrome::filter_render_outcome(state, tab_id, result, outline) else {
        return;
    };
    let rendered = result.is_ok();
    // details: the facts of the document now shown (none after a failure).
    details::store(state, tab_id, details.filter(|_| rendered));
    let theme = app_theme(state);
    let document = result.or_else(|error| {
        let message = format!("Could not open {title}: {error}");
        state
            .borrow_mut()
            .tab_errors
            .insert(tab_id, message.clone());
        text_document(
            PageKind::Document,
            tab_id,
            &title,
            &documents::markdown_text(&message),
            theme,
        )
    });
    let mut displayed = true;
    input::document_replaced(state, tab_id);
    chrome::link_timing_step(tab_id, "replaced");
    let added = match take_session(state) {
        Some(mut session) => {
            // chrome: a reload, a followed link, back or forward replaces
            // the tab's earlier document; its controller navigates in place.
            let added = document.and_then(|document| {
                session
                    .replace_document(document)
                    .map_err(|error| format!("WebView2 document: {error:?}"))
            });
            restore_session(state, session);
            added
        }
        // Without WebView2 nothing can be displayed; the shell error says so,
        // and the document does not count as rendered.
        None => {
            displayed = false;
            document.map(drop)
        }
    };
    {
        let mut state = state.borrow_mut();
        match added {
            // A startup tab stays pending until its navigation completes (or
            // its controller or navigation fails): only then is it decided.
            Ok(()) if rendered && displayed => {
                state.rendered_tabs.insert(tab_id);
            }
            Ok(()) => {
                let signal = state.startup.failed(tab_id);
                state.apply_startup(signal);
            }
            Err(error) => {
                state.tab_errors.insert(tab_id, error);
                let signal = state.startup.failed(tab_id);
                state.apply_startup(signal);
            }
        }
    }
    let active = portable.borrow().active_tab().map(TabId::get);
    if active == Some(tab_id) {
        let _ = select_webview(state, tab_id);
    }
}

/// Re-evaluates startup readiness: with document paths, `StartupFailed`
/// once nothing is pending and nothing rendered, so a harness fails fast
/// instead of waiting for a `FirstRender` that cannot come.
fn update_startup_readiness(state: &Rc<RefCell<AppState>>) {
    let mut state = state.borrow_mut();
    let signal = state.startup.evaluate();
    state.apply_startup(signal);
}

impl AppState {
    /// Raises the readiness event for a startup decision, if any.
    fn apply_startup(&mut self, signal: Option<StartupSignal>) {
        if let (Some(signal), Some(readiness)) = (signal, self.readiness.as_mut()) {
            readiness.signal(signal);
        }
    }
}

fn open_from_dialog(hwnd: HWND) {
    // WM_OPEN_DIALOG dispatched by a nested pump while an outer frame holds
    // the state: open the dialog from the message loop instead.
    if unsafe { app_state_handle(hwnd) }.is_some_and(|state| !shell_free(&state)) {
        input::defer_open_dialog();
        return;
    }
    // No AppState borrow is held: the dialog runs a nested modal loop.
    match show_open_dialog(hwnd) {
        Ok(paths) => {
            for path in paths {
                open_document(hwnd, path);
            }
        }
        Err(error) => {
            // SAFETY: `hwnd` is this thread's shell window; see
            // `app_state_handle`.
            if let Some(state) = unsafe { app_state_handle(hwnd) } {
                state.borrow_mut().notice = Some(format!("Open dialog failed: {error}"));
                refresh_status(&state);
            }
        }
    }
}

/// Opens `path` in a new active tab and starts rendering it.
fn open_document(hwnd: HWND, path: PathBuf) {
    // SAFETY: `hwnd` is this thread's shell window; see `app_state_handle`.
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    // .NET: an already open document selects its tab.
    if input::select_open_document(hwnd, &state, &path) {
        return;
    }
    let portable = Rc::clone(&state.borrow().portable);
    // .NET hides `WelcomePanel` when a document opens; it has no tab. The
    // start-page tab (CHROME-27) is therefore reused for the first document,
    // as a startup path replaces it, so "Welcome" never stays beside it.
    let welcome = {
        let mut state = state.borrow_mut();
        let welcome = state.welcome_tab.take();
        documents::reusable_start_page(welcome, &portable.borrow())
    };
    if let Some(tab_id) = welcome {
        {
            let mut app = portable.borrow_mut();
            app.rename_tab(tab_id, documents::tab_title(&path));
            app.select_tab(tab_id);
        }
        // The start page stays shown until the document replaces it in place.
        start_render(hwnd, &state, tab_id.get(), path);
        let _ = select_webview(&state, tab_id.get());
        let a11y = state.borrow().accessibility.clone();
        if let Some(a11y) = a11y {
            a11y.notify_children_changed();
        }
        refresh_tabs(&state, Some(tab_id));
        return;
    }
    let opened = portable.borrow_mut().open_tab(documents::tab_title(&path));
    let Ok(tab_id) = opened else {
        state.borrow_mut().notice = Some("No more tabs can be opened.".to_owned());
        refresh_status(&state);
        return;
    };
    start_render(hwnd, &state, tab_id.get(), path);
    // The new tab has no document yet: hide the previous controller.
    let _ = select_webview(&state, tab_id.get());
    let a11y = state.borrow().accessibility.clone();
    if let Some(a11y) = a11y {
        a11y.notify_children_changed();
    }
    refresh_tabs(&state, Some(tab_id));
}

/// The common Open dialog for Markdown and text files. Cancel returns no
/// paths.
fn show_open_dialog(owner: HWND) -> Result<Vec<PathBuf>, Error> {
    const CANCELLED: i32 = 0x8007_04C7_u32 as i32;
    // SAFETY: runs on the shell's UI thread. When `StaApartment::enter`
    // failed at startup COM is not initialized here, and CoCreateInstance
    // returns CO_E_NOTINITIALIZED, which is reported in the status bar. The
    // apartment is otherwise kept for the window's lifetime, with or without
    // WebView2. Interfaces are released on drop, the filter strings are
    // static, and every returned display name is freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Markdown and text (*.md; *.markdown; *.txt)"),
                pszSpec: w!("*.md;*.markdown;*.txt"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Markdown (*.md; *.markdown)"),
                pszSpec: w!("*.md;*.markdown"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Text (*.txt)"),
                pszSpec: w!("*.txt"),
            },
        ];
        dialog.SetFileTypes(&filters)?;
        dialog.SetFileTypeIndex(1)?;
        let options = dialog.GetOptions()?;
        dialog
            .SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT)?;
        if let Err(error) = dialog.Show(Some(owner)) {
            return if error.code().0 == CANCELLED {
                Ok(Vec::new())
            } else {
                Err(error)
            };
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for index in 0..items.GetCount()? {
            let name = items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = name.to_string();
            CoTaskMemFree(Some(name.0 as *const c_void));
            if let Ok(text) = text {
                paths.push(PathBuf::from(text));
            }
        }
        Ok(paths)
    }
}

/// The status of what the user is looking at, most specific first: the
/// active document's failure, "Rendering…" while its render is pending, a
/// transient notice, an environment problem, or "Ready". The shell stays
/// usable without WebView2; the status then explains why documents are not
/// displayed.
fn refresh_status(state: &Rc<RefCell<AppState>>) {
    let (status, text, marks) = {
        // Reentrant callers (UIA, nested pumps) skip the refresh while an
        // outer frame holds the state; the next refresh shows it.
        let Ok(state) = state.try_borrow() else {
            return;
        };
        let Ok(app) = state.portable.try_borrow() else {
            return;
        };
        let active = app.active_tab();
        let title = active.and_then(|tab| {
            app.tabs()
                .tabs()
                .iter()
                .find(|candidate| candidate.id() == tab)
                .map(|candidate| candidate.title().to_owned())
        });
        let tab_error = active.and_then(|tab| state.tab_errors.get(&tab.get()));
        let pending = active.is_some_and(|tab| state.renders.is_pending(tab.get()));
        // The meter and the header hairline: the document the reader works
        // in (split: the focused pane); hidden while rendering or failed.
        let progress = state
            .split
            .focused_pane_tab()
            .or(active.map(TabId::get))
            .and_then(|tab| state.details.progress(tab))
            .filter(|_| !pending && tab_error.is_none());
        let marks = SheetMarks {
            meter: progress.map(crate::doc_details::ReadProgress::percent),
            scrolled: progress.is_some_and(|progress| progress.top > 0),
        };
        // (the control's text and accessible name, the text it paints):
        // they differ only for the idle facts, whose percent read is
        // painted next to the meter instead (UI-32).
        let same = |text: String| (text.clone(), text);
        let (text, painted) = if let Some(link) = state.link_hover.as_deref() {
            same(link.to_owned())
        } else if let Some(error) = tab_error {
            same(error.clone())
        } else if let (true, Some(title)) = (pending, title) {
            same(format!("Rendering {title}\u{2026}"))
        } else if let Some(notice) = state.notice.as_deref() {
            same(notice.to_owned())
        } else {
            match state.shell_error.as_deref() {
                // Idle: the active document's facts (words, reading time,
                // percent read, date modified), else "Ready".
                // split: the facts of the pane the reader works in.
                None => state
                    .split
                    .focused_pane_tab()
                    .or(active.map(TabId::get))
                    .and_then(|tab| state.details.status_text(tab))
                    .unwrap_or_else(|| same("Ready".to_owned())),
                Some(error) if error.starts_with("WebView2 unavailable") => same(
                    "Microsoft Edge WebView2 Runtime is not available; documents cannot be displayed."
                        .to_owned(),
                ),
                Some(error) => same(error.to_owned()),
            }
        };
        status_paint::set_painted(&text, &painted);
        (state.controls.map(|c| c.status), text, marks)
    };
    if let Some(status) = status {
        let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `text` is NUL-terminated and outlives the call; the STATIC
        // control belongs to this thread and no AppState borrow is held.
        let _ = unsafe { SetWindowTextW(status, PCWSTR::from_raw(text.as_ptr())) };
    }
    // SAFETY: a plain query of this thread's own window.
    let shell = status.and_then(|status| unsafe { GetParent(status) }.ok());
    update_sheet_marks(shell, marks);
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // frame: the integrated frame's non-client area (nothing in the
    // classic frame).
    if message != WM_NCCREATE
        && let Some(result) = caption::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // Keyboard focus leaves with the foreground and comes back with it.
    if message != WM_NCCREATE
        && let Some(result) = activation::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // reading: its menu item, wake-ups and the end of the Windows session.
    if message != WM_NCCREATE
        && let Some(result) = reading_state::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // editing: its menu items, the source pane, the preview timer and the
    // unsaved-changes question on close (nothing while editing is off).
    if message != WM_NCCREATE
        && let Some(result) = editing::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // split: the View menu's side-by-side items.
    if message != WM_NCCREATE
        && let Some(result) = split::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // chrome: control notifications, owner-drawn chrome, chrome actions.
    if message != WM_NCCREATE
        && let Some(result) = chrome::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // runtime: the install button, the offline link and setup wake-ups.
    if message != WM_NCCREATE
        && let Some(result) = runtime::handle_message(hwnd, message, wparam, lparam)
    {
        return result;
    }
    // The find field frame shows the focus (spec 5.7): EN_SETFOCUS and
    // EN_KILLFOCUS from the find box repaint it (not consumed).
    if message == WM_COMMAND
        && wparam.0 & 0xffff == 1004
        && matches!((wparam.0 >> 16) & 0xffff, 0x0100 | 0x0200)
    {
        redraw_band(hwnd, BANDS.with(Cell::get).find);
    }
    // The sidebar's filter field shows the focus the same way (UI-22).
    if message == WM_COMMAND
        && wparam.0 & 0xffff == 2050
        && matches!((wparam.0 >> 16) & 0xffff, 0x0100 | 0x0200)
        && let Some(field) = sidebar::filter_field()
    {
        redraw_band(hwnd, field);
    }
    match message {
        WM_NCCREATE => {
            let creation = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let payload = unsafe { &mut *(creation.lpCreateParams as *mut CreatePayload) };
            let Some(state) = payload.state.take() else {
                return LRESULT(0);
            };
            let state = Box::into_raw(state);
            if unsafe { set_user_data(hwnd, state as isize) }.is_err() {
                payload.state = Some(unsafe { Box::from_raw(state) });
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_DPICHANGED => {
            if let Some(rect) = unsafe { (lparam.0 as *const RECT).as_ref() } {
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right.saturating_sub(rect.left),
                        rect.bottom.saturating_sub(rect.top),
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                };
            }
            app_icon::apply(hwnd);
            reflow(hwnd, (wparam.0 & 0xffff) as u32);
            LRESULT(0)
        }
        WM_SIZE => {
            reflow(hwnd, unsafe { GetDpiForWindow(hwnd) }.max(96));
            LRESULT(0)
        }
        // The shell's layout transitions (find bar reveal, sidebar show
        // and hide; UI-58): each tick lays the shell out again.
        WM_TIMER if wparam.0 == anim::TIMER_ID => {
            anim::on_timer(hwnd);
            reflow(hwnd, unsafe { GetDpiForWindow(hwnd) }.max(96));
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            update_theme(hwnd);
            reflow(hwnd, unsafe { GetDpiForWindow(hwnd) }.max(96));
            // Windows "Animation effects" changed: open documents follow
            // (RP-6).
            if message == WM_SETTINGCHANGE && wparam.0 == SPI_SETCLIENTAREAANIMATION {
                chrome::refresh_reading(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN if route_native_key(hwnd, wparam.0 as u16) => LRESULT(0),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            match themed_control_brush(hwnd, HDC(wparam.0 as *mut c_void)) {
                Some(brush) => LRESULT(brush.0 as isize),
                None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_DRAWITEM => {
            // SAFETY: for WM_DRAWITEM, lParam points to a DRAWITEMSTRUCT that
            // is valid for the duration of this message.
            match unsafe { (lparam.0 as *const DRAWITEMSTRUCT).as_ref() } {
                Some(item)
                    if draw_command_button(hwnd, item) || input::draw_find_button(hwnd, item) =>
                {
                    LRESULT(1)
                }
                _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_ERASEBKGND => {
            if erase_themed_background(hwnd, HDC(wparam.0 as *mut c_void)) {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_APPLY_WEBVIEW_SELECTION => {
            apply_automation_selection(hwnd, wparam.0 as u64);
            LRESULT(0)
        }
        // BN_CLICKED (notification code 0) from the Open Markdown file button.
        WM_COMMAND if wparam.0 & 0xffff == COMMAND_OPEN_ID && (wparam.0 >> 16) & 0xffff == 0 => {
            // SAFETY: posts to this thread's own live window; no pointers.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_OPEN_DIALOG, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_COMMAND if input::on_command(hwnd, wparam) => LRESULT(0),
        WM_OPEN_DIALOG => {
            open_from_dialog(hwnd);
            LRESULT(0)
        }
        message if input::handles(message) => input::on_message(hwnd, message, wparam, lparam),
        WM_RENDER_COMPLETE => {
            apply_render_results(hwnd);
            LRESULT(0)
        }
        // WM_CLOSE dispatched by a nested pump while an outer frame holds
        // the state: close from the message loop (WM_DESTROY needs it).
        WM_CLOSE if unsafe { app_state_handle(hwnd) }.is_some_and(|state| !shell_free(&state)) => {
            input::defer_close_window();
            LRESULT(0)
        }
        WM_DESTROY => {
            anim::forget(hwnd);
            app_icon::release(hwnd);
            if let Some(state) = unsafe { app_state_handle(hwnd) } {
                close_state(&state);
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
            let cleared = raw == 0
                || (unsafe { set_user_data(hwnd, 0) }.is_ok()
                    && unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } == 0);
            let owner = if raw != 0 && cleared {
                Some(unsafe { Box::from_raw(raw as *mut Rc<RefCell<AppState>>) })
            } else {
                None
            };
            if let Some(state) = owner.as_ref() {
                close_state(state);
            }
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            drop(owner);
            result
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe extern "system" fn tab_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_GETOBJECT if is_uia_root_request(lparam) => {
            let Ok(parent) = (unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) })
            else {
                return LRESULT(0);
            };
            let Some(state) = (unsafe { app_state_handle(parent) }) else {
                return LRESULT(0);
            };
            // UIA sends WM_GETOBJECT synchronously, also into nested pumps.
            let provider =
                crate::reentry::read(&state, |state| state.accessibility.clone()).flatten();
            provider.as_ref().map_or(LRESULT(0), |provider| unsafe {
                provider.return_provider(wparam, lparam)
            })
        }
        // frame: in the title band, the points right of the last tab and
        // the top resize border belong to the band (drag, resize).
        windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST
            if caption::integrated() && tab_strip_passes_through(hwnd, lparam) =>
        {
            LRESULT(windows::Win32::UI::WindowsAndMessaging::HTTRANSPARENT as isize)
        }
        // Select, close-button press, drag reorder (`input`).
        WM_LBUTTONDOWN => {
            input::on_tab_button_down(hwnd, (lparam.0 as i16) as i32);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            track_tab_hover(hwnd, Some((lparam.0 as i16) as i32));
            input::on_tab_mouse_move(hwnd, (lparam.0 as i16) as i32, wparam.0);
            LRESULT(0)
        }
        // WM_MOUSELEAVE: the hover look ends.
        0x02A3 => {
            track_tab_hover(hwnd, None);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            input::on_tab_button_up(hwnd, (lparam.0 as i16) as i32);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            input::on_tab_capture_lost(hwnd);
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            input::on_tab_middle_click(hwnd, (lparam.0 as i16) as i32);
            LRESULT(0)
        }
        WM_PAINT => {
            paint_tabs(hwnd);
            LRESULT(0)
        }
        // The animation clock (thread slide, hover fades; UI-12).
        WM_TIMER if wparam.0 == anim::TIMER_ID => {
            anim::on_timer(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            anim::forget(hwnd);
            composition::forget(hwnd);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // The focus rectangle follows real keyboard focus, and UIA clients
        // hear focus land on the selected tab.
        WM_SETFOCUS | WM_KILLFOCUS => {
            if message == WM_KILLFOCUS {
                // Focus comes back to the tabs, not the new-tab button
                // (D-4), unless Shift+Tab brings it back (`chrome`).
                accessibility::native::set_new_tab_focused(false);
            }
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            if message == WM_SETFOCUS
                && let Ok(parent) =
                    unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }
                && let Some(state) = unsafe { app_state_handle(parent) }
            {
                // Sent synchronously by SetFocus, also into nested pumps.
                let provider =
                    crate::reentry::read(&state, |state| state.accessibility.clone()).flatten();
                if let Some(provider) = provider {
                    provider.notify_focused();
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// frame: whether the screen point of `WM_NCHITTEST` (`lparam`) on the
/// tab strip in the title band goes to the band instead of the tabs.
fn tab_strip_passes_through(hwnd: HWND, lparam: LPARAM) -> bool {
    let Ok(parent) = (unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }) else {
        return false;
    };
    let Some(state) = (unsafe { app_state_handle(parent) }) else {
        return false;
    };
    // Sent synchronously, also while an outer frame holds the state: the
    // tabs then keep the point.
    let Some((count, dpi)) = state.try_borrow().ok().and_then(|state| {
        let count = state.portable.try_borrow().ok()?.tabs().tabs().len();
        Some((count, state.dpi))
    }) else {
        return false;
    };
    let mut point = windows::Win32::Foundation::POINT {
        x: i32::from(lparam.0 as u16 as i16),
        y: i32::from((lparam.0 >> 16) as u16 as i16),
    };
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point) };
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return false;
    }
    let max_tab = i32::try_from(Dip::TAB_MAX_WIDTH.to_pixels(dpi)).unwrap_or(i32::MAX);
    let button = i32::try_from(Dip::INTERACTION_TARGET.to_pixels(dpi)).unwrap_or(44);
    // The tabs and the new-tab button after them (D-4) keep their points.
    let extent = accessibility::new_tab_slot(client.right, count, max_tab, button).map_or_else(
        || accessibility::tab_row_extent(client.right, count, max_tab, button),
        |(_, right)| right,
    );
    crate::frame::tab_strip_passes_through(
        point.x,
        point.y,
        extent,
        caption::window_dpi(parent),
        caption::is_maximized(parent),
    )
}

fn paint_tabs(hwnd: HWND) {
    let Ok(parent) = (unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }) else {
        return;
    };
    let Some(state) = (unsafe { app_state_handle(parent) }) else {
        return;
    };
    let free = shell_free(&state)
        && crate::reentry::read(&state, |state| crate::reentry::is_free(&state.portable))
            .unwrap_or(false);
    if !free {
        // Painted while an outer frame holds the state: validate the update
        // region only and repaint the strip from the message loop.
        let mut paint = PAINTSTRUCT::default();
        unsafe {
            let _ = BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
        }
        input::defer_repaint();
        return;
    }
    let (tabs, selected, focus_visible, colors, dpi, theme, font, motion) = {
        let state = state.borrow();
        let app = state.portable.borrow();
        (
            app.tabs()
                .tabs()
                .iter()
                .map(|tab| (tab.id(), tab.title().to_owned()))
                .collect::<Vec<_>>(),
            app.active_tab(),
            app.focus_is_visible(),
            palette(state.theme),
            state.dpi,
            state.theme,
            state.chrome.text_fonts().map(|fonts| fonts.0),
            // Windows animations on and Reduce motion off (spec 3.9).
            !state.chrome.reading().reduce_motion,
        )
    };
    // The other animated chrome reads the setting from the clock.
    anim::set_allowed(motion);
    if !motion {
        // Motion turned off: every running transition ends at once.
        anim::stop(hwnd);
    }
    // The focus ring shows only while the strip owns keyboard focus, so
    // focus elsewhere never leaves a second focus indicator here.
    let has_focus = unsafe { GetFocus() } == hwnd;
    let count = tabs.len();
    // The order a queued click is pinned against (`input`).
    input::snapshot_tabs(&tabs.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    let hot = TAB_HOT.with(Cell::get);
    let px = |value: u32| i32::try_from(chrome::dip(value, dpi)).unwrap_or(0);
    let mut paint = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_ok() {
        // The strip: on the deck, a one-pixel hairline below; tabs are
        // pills (UI-10): the selected one `raised` with E2 strokes and the
        // thread, a hovered one `deck_hover`, the others no fill. High
        // contrast keeps ButtonFace for the strip and every tab, a
        // WindowText frame on the selected pill and a Highlight frame on a
        // hovered one.
        let high_contrast = theme == EffectiveTheme::HighContrast;
        let (strip, raised) = if high_contrast {
            let face = ColorSpec::System(SystemColorRole::ButtonFace);
            (face, face)
        } else {
            (colors.deck, colors.raised)
        };
        let width = client.right - client.left;
        let minimum = i32::try_from(Dip::INTERACTION_TARGET.to_pixels(dpi)).unwrap_or(44);
        let max_tab = i32::try_from(Dip::TAB_MAX_WIDTH.to_pixels(dpi)).unwrap_or(i32::MAX);
        // D-4: the tabs leave room for the "Open file in new tab" button.
        let extent = accessibility::tab_row_extent(width, count, max_tab, minimum);
        let new_tab_slot = accessibility::new_tab_slot(width, count, max_tab, minimum);
        let hot_hit =
            hot.and_then(|x| accessibility::hit_test_tab(extent, client.bottom, minimum, count, x));
        let hot_index = match hot_hit {
            Some(TabHit::Body(index) | TabHit::Close(index)) => Some(index),
            None => None,
        };
        // Hover fades (spec 3.9 `fast`; out at 0.6 times, accelerate).
        let hot_tab = hot_index
            .and_then(|index| tabs.get(index))
            .map(|(id, _)| *id);
        let previous_hot = TAB_HOVER_SHOWN.with(|shown| shown.replace(hot_tab));
        if previous_hot != hot_tab {
            if let Some(id) = hot_tab {
                anim::start(
                    hwnd,
                    hover_key(id),
                    0.0,
                    1.0,
                    motion::FAST,
                    motion::DECELERATE,
                    motion,
                );
            }
            if let Some(id) = previous_hot {
                anim::start(
                    hwnd,
                    hover_key(id),
                    1.0,
                    0.0,
                    motion::exit(motion::FAST),
                    motion::ACCELERATE,
                    motion,
                );
            }
        }
        let strip_color = native_color(strip);
        let hover_color = native_color(colors.deck_hover);
        // Each tab: its slot, its pill, whether it is selected or hot, its
        // fill (the hover amount blended in) and the close-hover face.
        let faces = tabs
            .iter()
            .enumerate()
            .filter_map(|(index, (tab_id, title))| {
                let (left, right) = tab_slot(extent, count, index)?;
                let slot = RECT {
                    left,
                    top: 0,
                    right,
                    bottom: client.bottom,
                };
                let pill = tab_look::pill(&slot, dpi);
                let active = selected == Some(*tab_id);
                let body_hot = hot_index == Some(index);
                let amount = anim::value(hwnd, hover_key(*tab_id))
                    .filter(|_| motion)
                    .unwrap_or(if body_hot { 1.0 } else { 0.0 });
                let face = if active {
                    Some(native_color(raised))
                } else if high_contrast || amount <= 0.0 {
                    None
                } else {
                    Some(tab_look::mix(strip_color, hover_color, amount))
                };
                let close_hot = matches!(hot_hit, Some(TabHit::Close(i)) if i == index);
                Some(TabFace {
                    slot,
                    pill,
                    active,
                    hot: body_hot,
                    face,
                    amount: if high_contrast { 0.0 } else { amount },
                    close_hot,
                    title: title.as_str(),
                })
            })
            .collect::<Vec<_>>();
        // The thread under the selected pill: it slides from the previous
        // selected tab (spec 3.9 `normal`), or jumps without motion.
        let thread = faces.iter().find(|face| face.active).map(|face| {
            let span = thread_span(hwnd, selected, &face.pill, dpi, motion);
            let line = tab_look::thread_line(&face.pill, span, dpi);
            (
                line,
                tab_look::thread_node(&line, span.0, dpi),
                tab_look::thread_node(&line, span.1, dpi),
            )
        });
        if thread.is_none() {
            TAB_THREAD.with(|slide| slide.set(None));
        }
        let new_tab = new_tab_face(hwnd, new_tab_slot, client.bottom, hot, dpi, motion);
        if let Some(button) = &new_tab {
            update_new_tab_tool(hwnd, &button.slot);
        }
        let thread_color = native_color(style::indicator(theme, colors));
        let hairline = native_color(colors.hairline);
        // The E2 lower stroke: 8 % of the text colour over `raised`.
        let lower_stroke = tab_look::mix(native_color(raised), native_color(colors.text), 0.08);
        let tab_paint = TabPaint {
            client,
            thread,
            strip: strip_color,
            line: if high_contrast {
                native_color(ColorSpec::System(SystemColorRole::WindowText))
            } else {
                hairline
            },
            lower_stroke,
            thread_color,
            hover: hover_color,
            focus_color: native_color(if high_contrast {
                ColorSpec::System(SystemColorRole::WindowText)
            } else {
                colors.primary
            }),
            close_hover: native_color(colors.deck_pressed),
            theme,
            colors,
            focus: focus_visible && has_focus && !accessibility::native::new_tab_focused(),
            new_tab_focus: focus_visible && has_focus && accessibility::native::new_tab_focused(),
            new_tab,
            dpi,
            mica: false,
            rule: caption::band().0.height == 0,
        };
        // frame: the composited strip (phase 6c, UI-46) has no GDI
        // surface: every paint presents through its swap chain, cleared
        // transparent on the Mica band and opaque otherwise.
        if composition::is_composited(hwnd) {
            let _ = unsafe { EndPaint(hwnd, &paint) };
            paint_composited_tabs(hwnd, parent, &faces, tab_paint);
            return;
        }
        // Direct2D (UI-7, UI-10): antialiased pills, DirectWrite titles, the
        // close glyph from the icon font and a `primary` focus ring. Falls
        // back to the GDI path below.
        let drawn = render2d::enabled(theme)
            && render2d::paint(dc, &client, dpi, |canvas| {
                draw_tabs_2d(canvas, &faces, &tab_paint);
            });
        if drawn {
            let _ = unsafe { EndPaint(hwnd, &paint) };
            return;
        }
        let previous_font = font.map(|font| unsafe { SelectObject(dc, HGDIOBJ(font.0)) });
        fill(dc, &client, strip_color);
        let line_color = if high_contrast {
            native_color(ColorSpec::System(SystemColorRole::WindowText))
        } else {
            hairline
        };
        if tab_paint.rule {
            fill(
                dc,
                &RECT {
                    top: client.bottom - 1,
                    ..client
                },
                line_color,
            );
        }
        for face in &faces {
            if let Some(fill_color) = face.face {
                style::fill_round(dc, &face.pill, fill_color, px(6));
            }
            if face.active {
                style::frame_round(dc, &face.pill, line_color, px(6));
            } else if high_contrast && face.hot {
                style::frame_round(
                    dc,
                    &face.pill,
                    native_color(ColorSpec::System(SystemColorRole::Highlight)),
                    px(6),
                );
            }
            input::paint_tab_content(
                dc,
                &face.slot,
                face.title,
                native_color(input::tab_text_color(theme, colors, face.active, face.hot)),
                face.active || face.hot,
                (face.close_hot && !high_contrast).then(|| native_color(colors.deck_pressed)),
                dpi,
            );
            if face.active && focus_visible && has_focus {
                let _ = unsafe { DrawFocusRect(dc, &style::inset(&face.pill, -px(1), -px(1))) };
            }
        }
        if let Some((line, start, end)) = thread {
            fill(dc, &line, thread_color);
            for node in [start, end] {
                let size = node.right - node.left;
                style::fill_round(dc, &node, thread_color, size);
            }
        }
        if let Some(button) = &tab_paint.new_tab {
            draw_new_tab_gdi(dc, button, &tab_paint);
        }
        if let Some(previous) = previous_font {
            unsafe { SelectObject(dc, previous) };
        }
    }
    let _ = unsafe { EndPaint(hwnd, &paint) };
}

/// One frame of the composited tab strip. A lost surface is made again
/// on the next paint; when the surface's health changes the shell decides
/// the band mode again (UI-47).
fn paint_composited_tabs(hwnd: HWND, parent: HWND, faces: &[TabFace], mut p: TabPaint) {
    let before = composition::healthy();
    let mica = caption::band_is_mica();
    p.mica = mica;
    let clear = if mica {
        windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }
    } else {
        render2d::color_f(p.strip)
    };
    let width = u32::try_from(p.client.right - p.client.left).unwrap_or(0);
    let height = u32::try_from(p.client.bottom - p.client.top).unwrap_or(0);
    let painted = composition::paint(hwnd, width, height, p.dpi, clear, mica, |canvas| {
        draw_tabs_2d(canvas, faces, &p);
    });
    let after = composition::healthy();
    if after != before {
        caption::request_refresh(parent);
    }
    // Lost now: one more paint makes the surface again (a surface that
    // could not be made again waits for the next repaint, no loop).
    if painted == composition::Painted::Lost && before {
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

/// frame: with `UseIntegratedFrame` on a build that can show Mica
/// (`frame::wants_composition`), replaces the tab strip by one made with
/// `WS_EX_NOREDIRECTIONBITMAP` that presents through DirectComposition
/// (phase 6c, UI-46). Runs from `chrome::install`, before the strip's
/// handle is used anywhere else. When Direct3D, Direct2D or
/// DirectComposition cannot be made, the ordinary strip stays (and the
/// band stays opaque). With the setting off nothing is called.
fn adopt_composited_tab_strip(
    hwnd: HWND,
    instance: HINSTANCE,
    state: &Rc<RefCell<AppState>>,
    setting: bool,
) {
    if !crate::frame::wants_composition(update_native::os_build(), setting) {
        return;
    }
    let Some(old) = state
        .try_borrow()
        .ok()
        .and_then(|state| state.controls)
        .map(|c| c.tabs)
    else {
        return;
    };
    let Some(device) = composition::Device::create() else {
        return;
    };
    let Ok(strip) = (unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WS_EX_NOREDIRECTIONBITMAP,
            TAB_CLASS_NAME,
            w!(""),
            child_style(0),
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                1002_isize as *mut c_void,
            )),
            Some(instance),
            None,
        )
    }) else {
        return;
    };
    if !composition::attach(strip, device) {
        let _ = unsafe { DestroyWindow(strip) };
        return;
    }
    let adopted = state.try_borrow_mut().is_ok_and(|mut state| {
        state.controls.as_mut().is_some_and(|controls| {
            controls.tabs = strip;
            true
        })
    });
    let _ = unsafe { DestroyWindow(if adopted { old } else { strip }) };
}

/// The thread span (pixels) to paint under the selected `pill`: a change
/// of the selected tab starts a slide from the span last painted (spec
/// 3.9 `normal`, decelerate); without `motion` the thread jumps.
fn thread_span(
    hwnd: HWND,
    selected: Option<TabId>,
    pill: &RECT,
    dpi: u32,
    motion: bool,
) -> (i32, i32) {
    let target = tab_look::thread_span(pill, dpi);
    let tab = selected.map(TabId::get);
    let previous = TAB_THREAD.with(Cell::get);
    let from = match previous {
        // The selection moved: slide from what was on screen.
        Some(previous) if previous.tab != tab => {
            anim::start(
                hwnd,
                THREAD_KEY,
                0.0,
                1.0,
                motion::NORMAL,
                motion::DECELERATE,
                motion,
            );
            previous.shown
        }
        Some(previous) => previous.from,
        None => target,
    };
    let span = anim::value(hwnd, THREAD_KEY)
        .filter(|_| motion)
        .map_or(target, |progress| tab_look::slide(from, target, progress));
    TAB_THREAD.with(|slide| {
        slide.set(Some(ThreadSlide {
            tab,
            from,
            shown: span,
        }));
    });
    span
}

/// One tab as `paint_tabs` draws it.
struct TabFace<'a> {
    slot: RECT,
    pill: RECT,
    active: bool,
    hot: bool,
    face: Option<COLORREF>,
    /// The hover amount (0 to 1): the tint of a hovered pill on Mica.
    amount: f32,
    close_hot: bool,
    title: &'a str,
}

/// What `draw_tabs_2d` needs besides the faces (phase 6c: shared by the
/// Direct2D paint of the redirected strip and the composition surface).
struct TabPaint {
    client: RECT,
    thread: Option<(RECT, RECT, RECT)>,
    strip: COLORREF,
    line: COLORREF,
    lower_stroke: COLORREF,
    thread_color: COLORREF,
    hover: COLORREF,
    focus_color: COLORREF,
    close_hover: COLORREF,
    theme: EffectiveTheme,
    colors: crate::theme::Palette,
    /// The selected pill shows the keyboard focus ring.
    focus: bool,
    /// The new-tab button shows the keyboard focus ring (D-4).
    new_tab_focus: bool,
    /// The "Open file in new tab" button after the last tab (D-4).
    new_tab: Option<NewTabFace>,
    dpi: u32,
    /// The surface is cleared transparent (the band shows Mica): no strip
    /// fill and no rule, hovered pills tinted with alpha.
    mica: bool,
    /// The one-pixel rule under the strip: the classic frame only. In the
    /// integrated frame the strip lies in the title band, which is one
    /// continuous surface with the brand, the drag gap and the caption
    /// buttons (UI-44 revised), so a rule under the tabs alone is a seam.
    rule: bool,
}

/// The tabs through Direct2D (UI-7, UI-10): antialiased pills, DirectWrite
/// titles, the close glyph and the focus ring. High contrast (only on the
/// composition surface, which has no GDI path) uses system colours: the
/// selected pill framed in WindowText, a hovered one in Highlight.
fn draw_tabs_2d(canvas: &mut render2d::Canvas, faces: &[TabFace], p: &TabPaint) {
    let high_contrast = p.theme == EffectiveTheme::HighContrast;
    let radius = canvas.px(crate::theme::radius::BUTTON);
    let one_dip = canvas.px(1);
    if !p.mica {
        canvas.fill(&p.client, p.strip);
    }
    if !p.mica && p.rule {
        canvas.fill(
            &RECT {
                top: p.client.bottom - 1,
                ..p.client
            },
            p.line,
        );
    }
    for face in faces {
        if p.mica && !face.active {
            canvas.fill_round_alpha(&face.pill, p.hover, radius, face.amount);
        } else if let Some(fill) = face.face {
            canvas.fill_round(&face.pill, fill, radius);
        }
        if face.active {
            canvas.stroke_round(&face.pill, p.line, radius, 1);
            if !high_contrast {
                canvas.fill(
                    &RECT {
                        left: face.pill.left + radius,
                        right: face.pill.right - radius,
                        top: face.pill.bottom - 1,
                        bottom: face.pill.bottom,
                    },
                    p.lower_stroke,
                );
            }
        } else if high_contrast && face.hot {
            canvas.stroke_round(
                &face.pill,
                native_color(ColorSpec::System(SystemColorRole::Highlight)),
                radius,
                1,
            );
        }
        let text = native_color(input::tab_text_color(
            p.theme,
            p.colors,
            face.active,
            face.hot,
        ));
        input::paint_tab_content_2d(
            canvas,
            &face.slot,
            face.title,
            text,
            face.active,
            face.active || face.hot,
            (face.close_hot && !high_contrast).then_some(p.close_hover),
            p.dpi,
        );
        if face.active && p.focus {
            // 2 DIPs wide, 1 DIP outside the pill.
            let outset = one_dip + canvas.px(crate::theme::metrics::FOCUS_RING);
            canvas.focus_ring(
                &style::inset(&face.pill, -outset, -outset),
                p.focus_color,
                radius + outset,
            );
        }
    }
    if let Some((line, start, end)) = p.thread {
        let round = (line.bottom - line.top) / 2;
        canvas.fill_round(&line, p.thread_color, round.max(1));
        for node in [start, end] {
            let size = node.right - node.left;
            canvas.fill_round(&node, p.thread_color, size / 2 + 1);
        }
    }
    if let Some(button) = &p.new_tab {
        draw_new_tab_2d(canvas, button, p);
    }
}

/// The "Open file in new tab" button (D-4, UI-56) as `paint_tabs` draws
/// it: the 44-DIP target after the last tab and its 32-DIP face.
#[derive(Clone, Copy)]
struct NewTabFace {
    slot: RECT,
    face: RECT,
    /// The hover amount (0 to 1, the `fast` fade).
    amount: f32,
    hot: bool,
    pressed: bool,
}

/// The animation clock key of the new-tab button's hover fade.
const NEW_TAB_HOVER_KEY: u64 = 2;

/// The new-tab button for this paint, with its hover fade (spec 3.9
/// `fast`; out at 0.6 times, accelerate). `None` when it does not fit.
fn new_tab_face(
    hwnd: HWND,
    slot: Option<(i32, i32)>,
    height: i32,
    hot_x: Option<i32>,
    dpi: u32,
    motion: bool,
) -> Option<NewTabFace> {
    let Some((left, right)) = slot else {
        NEW_TAB_HOVER_SHOWN.with(|shown| shown.set(false));
        return None;
    };
    let slot = RECT {
        left,
        top: 0,
        right,
        bottom: height,
    };
    let hot = hot_x.is_some_and(|x| x >= left && x < right);
    if NEW_TAB_HOVER_SHOWN.with(|shown| shown.replace(hot)) != hot {
        let (from, to, duration, curve) = if hot {
            (0.0, 1.0, motion::FAST, motion::DECELERATE)
        } else {
            (1.0, 0.0, motion::exit(motion::FAST), motion::ACCELERATE)
        };
        anim::start(hwnd, NEW_TAB_HOVER_KEY, from, to, duration, curve, motion);
    }
    let amount = anim::value(hwnd, NEW_TAB_HOVER_KEY)
        .filter(|_| motion)
        .unwrap_or(if hot { 1.0 } else { 0.0 });
    Some(NewTabFace {
        slot,
        face: tab_look::new_tab_face(&slot, dpi),
        amount,
        hot,
        pressed: input::new_tab_pressed() && hot,
    })
}

/// The new-tab button through Direct2D: a `deck_hover` face faded in on
/// hover (`deck_pressed` pressed; alpha on Mica), the `E710` glyph in
/// `text`, and the 2-DIP `primary` focus ring. High contrast: a Highlight
/// frame on hover, the glyph in ButtonText.
fn draw_new_tab_2d(canvas: &mut render2d::Canvas, button: &NewTabFace, p: &TabPaint) {
    let high_contrast = p.theme == EffectiveTheme::HighContrast;
    let radius = canvas.px(crate::theme::radius::BUTTON);
    if high_contrast {
        if button.hot || button.pressed {
            canvas.stroke_round(
                &button.face,
                native_color(ColorSpec::System(SystemColorRole::Highlight)),
                radius,
                1,
            );
        }
    } else if button.pressed {
        canvas.fill_round(&button.face, p.close_hover, radius);
    } else if p.mica {
        canvas.fill_round_alpha(&button.face, p.hover, radius, button.amount);
    } else if button.amount > 0.0 {
        canvas.fill_round(
            &button.face,
            tab_look::mix(p.strip, p.hover, button.amount),
            radius,
        );
    }
    canvas.glyph(
        '\u{E710}',
        &button.face,
        native_color(p.colors.text),
        crate::theme::type_scale::ICON.size,
    );
    if p.new_tab_focus {
        let outset = canvas.px(1);
        canvas.focus_ring(
            &style::inset(&button.face, -outset, -outset),
            p.focus_color,
            radius + outset,
        );
    }
}

/// The new-tab button without Direct2D: the face, a plus drawn with two
/// bars, and a dotted focus rectangle.
fn draw_new_tab_gdi(dc: HDC, button: &NewTabFace, p: &TabPaint) {
    let high_contrast = p.theme == EffectiveTheme::HighContrast;
    let px = |value: u32| i32::try_from(chrome::dip(value, p.dpi)).unwrap_or(0);
    if high_contrast {
        if button.hot || button.pressed {
            style::frame_round(
                dc,
                &button.face,
                native_color(ColorSpec::System(SystemColorRole::Highlight)),
                px(6),
            );
        }
    } else if button.pressed {
        style::fill_round(dc, &button.face, p.close_hover, px(6));
    } else if button.amount > 0.0 {
        style::fill_round(
            dc,
            &button.face,
            tab_look::mix(p.strip, p.hover, button.amount),
            px(6),
        );
    }
    let glyph = native_color(p.colors.text);
    let cx = (button.face.left + button.face.right) / 2;
    let cy = (button.face.top + button.face.bottom) / 2;
    let arm = px(6);
    let half = (px(1) / 2).max(0);
    let bar = px(1).max(1);
    fill(
        dc,
        &RECT {
            left: cx - arm,
            top: cy - half,
            right: cx + arm,
            bottom: cy - half + bar,
        },
        glyph,
    );
    fill(
        dc,
        &RECT {
            left: cx - half,
            top: cy - arm,
            right: cx - half + bar,
            bottom: cy + arm,
        },
        glyph,
    );
    if p.new_tab_focus {
        let _ = unsafe { DrawFocusRect(dc, &style::inset(&button.face, -px(1), -px(1))) };
    }
}

/// Keeps the new-tab button's tooltip on its slot (the strip's own tool,
/// `toolbar::add_new_tab_tool`).
fn update_new_tab_tool(strip: HWND, slot: &RECT) {
    let previous = NEW_TAB_TOOL_RECT.with(|shown| shown.replace(Some(*slot)));
    if previous != Some(*slot) {
        toolbar::move_new_tab_tool(strip, slot);
    }
}

/// The thread's slide state: the selected tab it marks, where the running
/// slide started and the span last painted.
#[derive(Clone, Copy)]
struct ThreadSlide {
    tab: Option<u64>,
    from: (i32, i32),
    shown: (i32, i32),
}

/// The animation clock key of the thread slide.
const THREAD_KEY: u64 = 1;

/// The animation clock key of a tab's hover fade.
fn hover_key(tab: TabId) -> u64 {
    (1 << 40) | tab.get()
}

thread_local! {
    /// The pointer's x in the tab strip while it is over it (hover).
    static TAB_HOT: Cell<Option<i32>> = const { Cell::new(None) };
    /// The tab painted as hovered last time (for the hover fades).
    static TAB_HOVER_SHOWN: Cell<Option<TabId>> = const { Cell::new(None) };
    /// The thread's slide between selected tabs.
    static TAB_THREAD: Cell<Option<ThreadSlide>> = const { Cell::new(None) };
    /// The new-tab button was painted as hovered last time (D-4).
    static NEW_TAB_HOVER_SHOWN: Cell<bool> = const { Cell::new(false) };
    /// The new-tab button's tooltip rectangle last set (D-4).
    static NEW_TAB_TOOL_RECT: Cell<Option<RECT>> = const { Cell::new(None) };
}

/// Tracks the pointer over the tab strip for the hover look. Reads no
/// shell state; only repaints the strip.
fn track_tab_hover(hwnd: HWND, x: Option<i32>) {
    let previous = TAB_HOT.with(|hot| hot.replace(x));
    if previous.is_none() && x.is_some() {
        let mut track = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>(
            ) as u32,
            dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track) };
    }
    if previous != x {
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn fill(dc: windows::Win32::Graphics::Gdi::HDC, rect: &RECT, color: COLORREF) {
    let brush = unsafe { CreateSolidBrush(color) };
    unsafe {
        FillRect(dc, rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn native_color(spec: ColorSpec) -> COLORREF {
    match spec {
        ColorSpec::Rgb(rgb) => {
            COLORREF(((rgb & 0xff) << 16) | (rgb & 0x00ff00) | ((rgb >> 16) & 0xff))
        }
        ColorSpec::System(role) => COLORREF(unsafe {
            GetSysColor(match role {
                SystemColorRole::Window => COLOR_WINDOW,
                SystemColorRole::WindowText => COLOR_WINDOWTEXT,
                SystemColorRole::Highlight => COLOR_HIGHLIGHT,
                SystemColorRole::HighlightText => COLOR_HIGHLIGHTTEXT,
                SystemColorRole::ButtonFace => COLOR_BTNFACE,
                SystemColorRole::ButtonText => COLOR_BTNTEXT,
                SystemColorRole::GrayText => COLOR_GRAYTEXT,
            })
        }),
    }
}

fn route_native_key(hwnd: HWND, key: u16) -> bool {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    route_native_chord(hwnd, key, ctrl, shift)
}

/// Runs a native shortcut with the modifiers as pressed. While an outer
/// frame holds the state (a key dispatched by a nested modal loop) a key
/// that maps to a shell command is queued and runs from the message loop.
fn route_native_chord(hwnd: HWND, key: u16, ctrl: bool, shift: bool) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    if !ctrl && !shift && matches!(key, 0x25 | 0x27) {
        // Left and Right belong to the tab strip only while it has focus.
        // The strip handle is a copy outside the state, so this also holds
        // while the state is mutably borrowed.
        let tab_strip = input::tab_strip_window();
        if tab_strip.is_none() || Some(unsafe { GetFocus() }) != tab_strip {
            return false;
        }
    }
    let Some(command) = route_key(KeyChord::new(key, ctrl, shift, false)) else {
        return false;
    };
    if input::has_pending() || !shell_free(&state) {
        input::defer_native_key(key, ctrl, shift);
        return true;
    }
    execute_command(hwnd, command)
}

fn execute_command(hwnd: HWND, command: ShellCommand) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    let portable = Rc::clone(&state.borrow().portable);
    portable.borrow_mut().note_keyboard_input();
    if command == ShellCommand::CloseTab {
        // The same close as the close button and UIA Invoke.
        let active = portable.borrow().active_tab();
        return active.is_some_and(|active| input::close_tab(hwnd, active));
    }
    // split: F6 from the left document goes to the right document first.
    if command == ShellCommand::CycleFocus && split::cycle_into_right_pane(&state) {
        refresh_tabs(&state, None);
        return true;
    }
    let previous = portable.borrow().active_tab();
    let applied = portable.borrow_mut().apply_command(command);
    if !applied {
        return false;
    }
    // F6 skips the hidden find bar: focus on its hidden box would let
    // Enter open the bar without Ctrl+F or the Find button.
    if command == ShellCommand::CycleFocus {
        let hidden = !portable.borrow().find_bar_visible();
        if hidden && portable.borrow().focused_surface() == FocusSurface::FindBar {
            let _ = portable.borrow_mut().apply_command(command);
        }
    }
    if command == ShellCommand::CycleFocus {
        let (controls, focus) = {
            let state = state.borrow();
            (state.controls, portable.borrow().focused_surface())
        };
        if focus == FocusSurface::Document {
            // Logical Document focus lives inside the active WebView.
            let moved = focus_document(&state);
            // split: the left document is entered first.
            if moved {
                split::entered_documents(&state);
            }
            if !moved && let Some(controls) = controls {
                let _ = unsafe { SetFocus(Some(controls.tabs)) };
            }
        } else if let Some(controls) = controls {
            let target = focus_target(controls, focus);
            let _ = unsafe { SetFocus(Some(target)) };
        }
        refresh_tabs(&state, None);
        return true;
    }
    // Bind the active tab first: a borrow held in an `if let` scrutinee would
    // span the reentrant WebView COM call below.
    let active = portable.borrow().active_tab();
    // Commands that keep the active tab (sidebar, find bar) need no switch.
    let switched = active != previous;
    if switched
        && let Some(active) = active
        && !select_webview(&state, active.get())
    {
        // Keep portable state and the visible controller in agreement.
        if let Some(previous) = previous {
            let _ = portable.borrow_mut().select_tab(previous);
        }
        refresh_tabs(&state, None);
        return false;
    }
    refresh_tabs(&state, active.filter(|id| Some(*id) != previous));
    true
}

/// Moves keyboard focus into the active document's WebView controller.
fn focus_document(state: &Rc<RefCell<AppState>>) -> bool {
    let active = state.borrow().webview_active;
    let Some(session) = take_session(state) else {
        return false;
    };
    let moved = active
        .and_then(|tab| session.host(tab))
        .is_some_and(|host| host.move_focus().is_ok());
    restore_session(state, session);
    moved
}

fn focus_target(c: ShellControls, focus: FocusSurface) -> HWND {
    match focus {
        FocusSurface::CommandBar => c.command,
        FocusSurface::TabStrip => c.tabs,
        FocusSurface::Repository => c.sidebar,
        FocusSurface::Document => c.tabs,
        FocusSurface::FindBar => c.find,
        FocusSurface::Status => c.status,
    }
}

fn select_tab_at(hwnd: HWND, x: i32) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let (portable, width, dpi) = {
        let state = state.borrow();
        (
            Rc::clone(&state.portable),
            state
                .accessibility
                .as_ref()
                .map_or(1, NativeAccessibility::tab_strip_width)
                .max(1),
            state.dpi,
        )
    };
    portable.borrow_mut().note_pointer_input();
    let count = portable.borrow().tabs().tabs().len();
    if count == 0 {
        return;
    }
    let width = accessibility::tab_row_extent(
        i32::try_from(width).unwrap_or(i32::MAX),
        count,
        i32::try_from(Dip::TAB_MAX_WIDTH.to_pixels(dpi)).unwrap_or(i32::MAX),
        i32::try_from(Dip::INTERACTION_TARGET.to_pixels(dpi)).unwrap_or(44),
    );
    let index = (0..count)
        .find(|index| tab_slot(width, count, *index).is_some_and(|(_, right)| x < right))
        .unwrap_or(count - 1);
    let id = portable.borrow().tabs().tabs()[index].id();
    let _ = select_tab_id(hwnd, id.get(), true);
}

/// Selects a tab from pointer, keyboard, or UIA input. Returns true only when
/// portable state, the active WebView controller, and the tab strip agree on
/// `raw_id`. The WebView switches first so a failure leaves nothing changed.
fn select_tab_id(hwnd: HWND, raw_id: u64, pointer_input: bool) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    // A caller can get here while an outer frame still holds the shell or
    // the portable state (`reentry`). The mutable borrows below would then
    // panic inside the window procedure and abort the process (CI run
    // 48871323118: a second launch selecting an open document). Nothing is
    // changed now; the selection runs again from the message loop.
    if !shell_free(&state) {
        input::defer_select_tab(raw_id, pointer_input);
        return false;
    }
    let portable = Rc::clone(&state.borrow().portable);
    let id = portable
        .borrow()
        .tabs()
        .tabs()
        .iter()
        .find(|tab| tab.id().get() == raw_id)
        .map(|tab| tab.id());
    let Some(id) = id else { return false };
    if pointer_input {
        portable.borrow_mut().note_pointer_input();
    }
    let already_active = portable.borrow().active_tab() == Some(id);
    if already_active {
        return true;
    }
    if !select_webview(&state, id.get()) {
        return false;
    }
    // The WebView call can let other work run; if it left the portable
    // state borrowed, put the controller back and retry from the loop.
    let Ok(mut app) = portable.try_borrow_mut() else {
        let active = crate::reentry::read(&portable, |app| app.active_tab()).flatten();
        if let Some(active) = active {
            let _ = select_webview(&state, active.get());
        }
        input::defer_select_tab(raw_id, pointer_input);
        return false;
    };
    let selected = app.select_tab(id);
    drop(app);
    if !selected {
        // The tab closed during the WebView call; restore the controller for
        // whichever tab portable state still considers active.
        let active = portable.borrow().active_tab();
        if let Some(active) = active {
            let _ = select_webview(&state, active.get());
        }
        refresh_tabs(&state, None);
        return false;
    }
    refresh_tabs(&state, Some(id));
    true
}

/// Repaints the tab strip synchronously and, when a new tab became active,
/// raises the UIA selection event after the paint so clients observe
/// agreement.
fn refresh_tabs(state: &Rc<RefCell<AppState>>, newly_selected: Option<TabId>) {
    let Some((a11y, controls)) =
        crate::reentry::read(state, |state| (state.accessibility.clone(), state.controls))
    else {
        return;
    };
    let order = crate::reentry::read(state, |state| {
        crate::reentry::read(&state.portable, |app| {
            app.tabs()
                .tabs()
                .iter()
                .map(|tab| tab.id())
                .collect::<Vec<_>>()
        })
    })
    .flatten();
    if let Some(order) = order {
        input::snapshot_tabs(&order);
    }
    if let Some(c) = controls {
        unsafe {
            let _ = InvalidateRect(Some(c.tabs), None, true);
            let _ = UpdateWindow(c.tabs);
        }
    }
    if let (Some(a11y), Some(id)) = (a11y.as_ref(), newly_selected) {
        a11y.notify_selected(id);
    }
    if newly_selected.is_some() {
        // split: the selected tab shows in the left pane.
        split::entered_documents(state);
        // A notice concerned the previous view.
        let _ = crate::reentry::write(state, |state| {
            state.notice = None;
            state.link_hover = None;
        });
        // .NET `DocumentTabs_SelectionChanged` → `RefreshSearchForActiveTab`.
        input::refresh_find(state);
    }
    refresh_status(state);
    update_window_title(state);
    // chrome: outline and history buttons follow the active tab.
    chrome::tabs_changed(state);
    // editing: the source pane shows only with its own tab.
    if newly_selected.is_some()
        && let Some(hwnd) = crate::reentry::read(state, |state| state.chrome.window()).flatten()
    {
        editing::tab_selected(hwnd);
    }
}

fn poll_webview(hwnd: HWND) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    let Some(mut session) = take_session(&state) else {
        return;
    };
    let error = session.poll().err();
    // An environment failure disables every document; other session errors
    // are reported in the status bar. Tab-scoped failures (controller
    // startup or setup, failed first navigation) come separately.
    let environment_failure = error
        .as_ref()
        .is_some_and(marknexia_webview::session::SessionError::is_environment_failure);
    let error = error.map(|error| format!("WebView2 poll: {error:?}"));
    let tab_failures = session.drain_tab_failures();
    let (active, document_mode, rendered_tabs) = {
        let state = state.borrow();
        (
            state.webview_active,
            state.startup.document_mode(),
            state.rendered_tabs.iter().copied().collect::<Vec<_>>(),
        )
    };
    let (controller_ready, active_loaded) = active
        .and_then(|tab| session.host(tab))
        .map_or((false, false), |host| (true, host.document_loaded()));
    // With document paths, first render means a rendered Markdown document
    // finished navigating, whichever tab it is in; otherwise the active
    // placeholder.
    let loaded_tabs: Vec<u64> = if document_mode {
        rendered_tabs
            .iter()
            .copied()
            .filter(|tab| {
                session
                    .host(*tab)
                    .is_some_and(|host| host.document_loaded())
            })
            .collect()
    } else {
        active.filter(|_| active_loaded).into_iter().collect()
    };
    let accelerators = session.drain_accelerators();
    // split: which pane the reader clicked or tabbed into.
    let focused_tabs = session.drain_focused_tabs();
    restore_session(&state, session);
    split::focus_gained(&state, &focused_tabs);
    {
        let mut state = state.borrow_mut();
        for (tab_id, failure) in &tab_failures {
            state.tab_errors.insert(
                *tab_id,
                format!("The document view could not start ({failure:?})."),
            );
            let signal = state.startup.failed(*tab_id);
            state.apply_startup(signal);
        }
        for tab_id in &loaded_tabs {
            // A document that loads clears any earlier failure for its tab
            // (a recreated environment retried it).
            state.tab_errors.remove(tab_id);
            let signal = state.startup.rendered(*tab_id);
            state.apply_startup(signal);
        }
        if controller_ready && let Some(readiness) = state.readiness.as_mut() {
            readiness.controller_ready();
        }
    }
    // Page messages (find results) and newly loaded documents.
    input::after_poll(hwnd);
    // Shell chords pressed inside the document run here, outside COM.
    for chord in accelerators {
        if input::route_accelerator(hwnd, chord.virtual_key, chord.ctrl, chord.shift, chord.alt) {
            continue;
        }
        if let Some(command) = route_key(KeyChord::new(
            chord.virtual_key,
            chord.ctrl,
            chord.shift,
            chord.alt,
        )) {
            let _ = execute_command(hwnd, command);
        } else {
            // chrome: the .NET command accelerators.
            chrome::route_accelerator(hwnd, chord);
        }
    }
    // chrome: restore reloaded documents' locations once loaded.
    chrome::after_poll(&state);
    if let Some(error) = error {
        {
            let mut state = state.borrow_mut();
            state.shell_error = Some(error);
            if environment_failure {
                let signal = state.startup.webview_unavailable();
                state.apply_startup(signal);
            }
        }
        refresh_status(&state);
    } else if !tab_failures.is_empty() {
        refresh_status(&state);
    }
}
/// Named manual-reset events that let an external measurement harness
/// observe startup milestones of this process without UI scraping:
/// `Local\Marknexia.WebViewReady.<pid>` when the active tab's controller
/// exists, `Local\Marknexia.FirstRender.<pid>` when its document (with
/// document paths: the first rendered Markdown document) has completed
/// navigation, and `Local\Marknexia.StartupFailed.<pid>` when every startup
/// document failed, so a harness fails fast. Signalling is best-effort and
/// never affects the UI.
struct Readiness {
    webview_ready: Option<HANDLE>,
    first_render: Option<HANDLE>,
    startup_failed: Option<HANDLE>,
    webview_signaled: bool,
    render_signaled: bool,
    failure_signaled: bool,
    /// update: the nonce of a `--post-update-health` start, until the
    /// acknowledgement is written.
    health: Option<String>,
    shell_visible: bool,
}

impl Readiness {
    fn create(health: Option<String>) -> Self {
        let pid = std::process::id();
        Self {
            webview_ready: named_event(&format!(r"Local\Marknexia.WebViewReady.{pid}")),
            first_render: named_event(&format!(r"Local\Marknexia.FirstRender.{pid}")),
            startup_failed: named_event(&format!(r"Local\Marknexia.StartupFailed.{pid}")),
            webview_signaled: false,
            render_signaled: false,
            failure_signaled: false,
            health,
            shell_visible: false,
        }
    }

    fn shell_shown(&mut self, visible: bool) {
        self.shell_visible = visible;
        self.acknowledge_health();
    }

    fn controller_ready(&mut self) {
        signal_once(&mut self.webview_ready, &mut self.webview_signaled);
        self.acknowledge_health();
    }

    /// Exactly one of these is ever raised: `StartupTracker` decides once.
    fn signal(&mut self, signal: StartupSignal) {
        match signal {
            StartupSignal::FirstRender => {
                signal_once(&mut self.first_render, &mut self.render_signaled);
            }
            StartupSignal::StartupFailed => {
                signal_once(&mut self.startup_failed, &mut self.failure_signaled);
            }
        }
        self.acknowledge_health();
    }

    /// update: in health mode, once the shell is visible, WebView2 is ready
    /// and the offline welcome document rendered, or once startup failed,
    /// writes the nonce-bound acknowledgement (a failed one lets the old
    /// version roll back at once instead of waiting for the deadline).
    fn acknowledge_health(&mut self) {
        let probes = marknexia_update::activation::Probes {
            shell_visible: self.shell_visible,
            web_view_ready: self.webview_signaled,
            offline_render: self.render_signaled,
        };
        if !(probes.all_passed() || self.failure_signaled) {
            return;
        }
        let Some(nonce) = self.health.take() else {
            return;
        };
        if let Ok(executable) = std::env::current_exe() {
            let _ = marknexia_update::activation::write_health_ack(
                &executable,
                &nonce,
                std::process::id(),
                probes,
            );
        }
    }
}

impl Drop for Readiness {
    fn drop(&mut self) {
        for handle in [
            self.webview_ready.take(),
            self.first_render.take(),
            self.startup_failed.take(),
        ]
        .into_iter()
        .flatten()
        {
            // SAFETY: each handle came from CreateEventW and is closed once.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

fn named_event(name: &str) -> Option<HANDLE> {
    let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `name` is NUL-terminated and outlives the call; the returned
    // handle is owned by `Readiness` and closed exactly once in Drop.
    unsafe { CreateEventW(None, true, false, PCWSTR::from_raw(name.as_ptr())) }.ok()
}

/// Sets the event once. The handle stays open until the process tears down
/// so a harness that opens the name late still observes the signal.
fn signal_once(slot: &mut Option<HANDLE>, signaled: &mut bool) {
    if let (Some(handle), false) = (slot.as_ref(), *signaled) {
        *signaled = true;
        // SAFETY: the handle is a live event owned by Readiness.
        let _ = unsafe { SetEvent(*handle) };
    }
}

/// The keys of the shell window's layout transitions (UI-58).
const FIND_REVEAL_KEY: u64 = 1;
const SIDEBAR_REVEAL_KEY: u64 = 2;

thread_local! {
    /// The find bar and sidebar visibility of the last layout.
    static LAYOUT_SHOWN: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
}

/// The layout's share of the find bar and the sidebar while they move.
struct LayoutMotion {
    find_bar_reveal: u8,
    sidebar_visible: bool,
    sidebar_reveal: u8,
}

/// The find bar reveal (0 to 44 DIPs) and the sidebar show and hide
/// (spec 3.9 `slow`, UI-58): a change of either starts a transition of the
/// shell window's clock; each tick lays the shell out again. Without
/// motion the final layout comes at once.
fn layout_motion(hwnd: HWND, find_bar: bool, sidebar: bool) -> LayoutMotion {
    let previous = LAYOUT_SHOWN.with(|shown| shown.replace(Some((find_bar, sidebar))));
    let allowed = anim::allowed();
    if let Some((was_find_bar, was_sidebar)) = previous {
        if find_bar && !was_find_bar {
            anim::start(
                hwnd,
                FIND_REVEAL_KEY,
                0.0,
                1.0,
                motion::SLOW,
                motion::DECELERATE,
                allowed,
            );
        } else if !find_bar && was_find_bar {
            // Hidden at once: no transition.
            anim::start(
                hwnd,
                FIND_REVEAL_KEY,
                1.0,
                1.0,
                motion::SLOW,
                motion::DECELERATE,
                false,
            );
        }
        if sidebar != was_sidebar {
            let target = if sidebar { 1.0 } else { 0.0 };
            let from = anim::value(hwnd, SIDEBAR_REVEAL_KEY).unwrap_or(1.0 - target);
            let (duration, curve) = if sidebar {
                (motion::SLOW, motion::DECELERATE)
            } else {
                (motion::exit(motion::SLOW), motion::ACCELERATE)
            };
            anim::start(
                hwnd,
                SIDEBAR_REVEAL_KEY,
                from,
                target,
                duration,
                curve,
                allowed,
            );
        }
    }
    let percent = |amount: f32| (amount.clamp(0.0, 1.0) * 100.0).round() as u8;
    let find_bar_reveal = anim::value(hwnd, FIND_REVEAL_KEY).map_or(100, percent);
    match anim::value(hwnd, SIDEBAR_REVEAL_KEY) {
        // Sliding in or out: the sidebar is laid out at its share.
        Some(amount) => LayoutMotion {
            find_bar_reveal,
            sidebar_visible: true,
            sidebar_reveal: percent(amount),
        },
        None => LayoutMotion {
            find_bar_reveal,
            sidebar_visible: sidebar,
            sidebar_reveal: 100,
        },
    }
}

fn reflow(hwnd: HWND, dpi: u32) {
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return;
    }
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    // WM_SIZE and WM_DPICHANGED can be sent while an outer frame holds the
    // state: lay out from the message loop instead.
    if !shell_free(&state) {
        input::defer_reflow(dpi);
        return;
    }
    let (portable, controls) = {
        let state = state.borrow();
        (Rc::clone(&state.portable), state.controls)
    };
    let window_dpi = dpi.max(96);
    // The chrome lays out at the window DPI scaled by the interface zoom.
    let actual_dpi = crate::zoom::chrome_dpi(window_dpi);
    {
        let mut state = state.borrow_mut();
        state.window_dpi = window_dpi;
        state.dpi = actual_dpi;
    }
    // chrome: the .NET compact layout below 720 DIPs (pane closed).
    chrome::update_compact(&state, client.right.max(0) as u32, actual_dpi);
    // chrome: persisted sidebar width and the diagnostics bar.
    let (sidebar_width, diagnostics_open) = state.borrow().chrome.layout_inputs();
    let breadcrumb_open = state.borrow().chrome.breadcrumb_visible();
    let app = portable.borrow();
    let motion = layout_motion(hwnd, app.find_bar_visible(), app.sidebar_visible());
    let layout = ShellLayout::compute(
        ShellLayoutRequest::new(
            client.right.max(0) as u32,
            client.bottom.max(0) as u32,
            actual_dpi,
        )
        .with_sidebar_visible(motion.sidebar_visible)
        .with_sidebar_reveal(motion.sidebar_reveal)
        .with_find_bar_visible(app.find_bar_visible())
        .with_find_bar_reveal(motion.find_bar_reveal)
        .with_sidebar_width(sidebar_width)
        .with_diagnostics_visible(diagnostics_open)
        .with_breadcrumb_visible(breadcrumb_open)
        // frame: the title band holds the tabs in the integrated frame.
        .with_title_band(caption::integrated()),
    );
    drop(app);
    caption::set_band(hwnd, layout.title_band, actual_dpi);
    let status_parts =
        crate::layout::status_parts(layout.status_bar, actual_dpi, crate::zoom::percent() != 100);
    // A narrow bar hides the meter and its "18%" label: the status text
    // then paints the percent read itself.
    let meter_changed = status_paint::set_meter_shown(
        status_parts.meter.width > 0 && status_parts.meter.height > 0,
    );
    BANDS.with(|bands| {
        bands.set(Bands {
            command: layout.command_bar,
            sidebar: layout.sidebar,
            find: layout.find_bar,
            status: layout.status_bar,
            breadcrumb: layout.breadcrumb,
            diagnostics: layout.diagnostics,
            sheet: layout.sheet,
            rows: layout.sheet_rows(),
            status_parts,
            dpi: actual_dpi,
        });
    });
    // The shell window's own bands (command bar, pane, status) move too.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
    if let Some(c) = controls {
        for (window, rect) in [
            (c.command, layout.command_bar),
            (c.tabs, layout.tab_strip),
            (c.sidebar, layout.sidebar),
            (c.find, layout.find_bar),
            (c.status, status_parts.text),
        ] {
            move_child(window, rect);
        }
        if meter_changed {
            let _ = unsafe { InvalidateRect(Some(c.status), None, true) };
        }
        let _ = unsafe {
            ShowWindow(
                c.sidebar,
                if layout.sidebar.width == 0 {
                    SW_HIDE
                } else {
                    SW_SHOW
                },
            )
        };
        let _ = unsafe {
            ShowWindow(
                c.find,
                if layout.find_bar.height == 0 {
                    SW_HIDE
                } else {
                    SW_SHOW
                },
            )
        };
    }
    input::layout_find_bar(&state, layout.find_bar, actual_dpi);
    // split: one pane, or the two pane windows and the divider.
    // editing: the source pane takes its part of the document area.
    let document_area = editing::place(hwnd, layout.webview, actual_dpi);
    let placement = split::place(hwnd, &state, document_area, actual_dpi);
    if let Some(mut session) = take_session(&state) {
        let _ = session.set_placement(
            placement.primary_parent,
            placement.primary,
            placement.secondary,
        );
        restore_session(&state, session);
    }
    let a11y = state.borrow().accessibility.clone();
    if let Some(a11y) = a11y.as_ref() {
        a11y.update_tab_strip_bounds(layout.tab_strip);
    }
    // chrome: toolbar, sidebar and diagnostics bar placement.
    chrome::layout_children(hwnd, &layout);
    // runtime: the missing-runtime state fills the document area.
    runtime::layout(&state, layout.webview, actual_dpi);
}

fn move_child(hwnd: HWND, b: PixelRect) {
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            b.x as i32,
            b.y as i32,
            b.width as i32,
            b.height as i32,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    };
}

fn update_theme(hwnd: HWND) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    // Setting broadcasts are sent synchronously, also into nested pumps.
    if !shell_free(&state) {
        input::defer_theme();
        return;
    }
    let (preference, controls) = {
        let state = state.borrow();
        (state.portable.borrow().theme(), state.controls)
    };
    let theme = resolve_theme(preference, system_prefers_dark(), high_contrast());
    // frame: high contrast turns the integrated frame classic before the
    // native menu bar returns; leaving it turns the frame integrated after
    // the menu bar went (below).
    let contrast = theme == EffectiveTheme::HighContrast;
    let mut frame_changed = contrast && caption::sync(hwnd, true);
    let brushes = ThemeBrushes::for_theme(theme);
    let previous = {
        let mut state = state.borrow_mut();
        state.theme = theme;
        dialog_look::set_theme(theme);
        std::mem::replace(&mut state.brushes, brushes)
    };
    // Controls may still hold the old brush until they repaint below; it is
    // deleted only after the new one is installed.
    drop(previous);
    apply_window_theme(hwnd, theme);
    if let Some(c) = controls {
        apply_control_themes(c, theme);
    }
    if let Some(mut session) = take_session(&state) {
        let _ = session.set_background(webview_color(palette(theme).sheet));
        restore_session(&state, session);
    }
    if let Some(c) = controls {
        for window in [c.command, c.tabs, c.sidebar, c.find, c.status] {
            let _ = unsafe { InvalidateRect(Some(window), None, true) };
        }
    }
    // chrome: tree colors and control visual styles.
    chrome::theme_changed(&state);
    // split: the pane bands and the divider.
    split::theme_changed(&state);
    if !contrast {
        frame_changed = caption::sync(hwnd, false);
    }
    if frame_changed {
        // The caption colours follow the frame now in use (the integrated
        // frame resets them to the system defaults).
        apply_window_theme(hwnd, theme);
        chrome::reorder_controls(hwnd);
        reflow(hwnd, unsafe { GetDpiForWindow(hwnd) }.max(96));
    }
}

/// GDI brushes for dark-theme standard controls, deleted on drop.
struct ThemeBrushes {
    control: HBRUSH,
    background: HBRUSH,
    text: COLORREF,
    control_color: COLORREF,
}

impl ThemeBrushes {
    fn for_theme(theme: EffectiveTheme) -> Option<Self> {
        if !theme.paints_controls() {
            return None;
        }
        let colors = palette(theme);
        let control_color = native_color(colors.sheet);
        let background_color = native_color(colors.deck);
        let control = unsafe { CreateSolidBrush(control_color) };
        let background = unsafe { CreateSolidBrush(background_color) };
        if control.is_invalid() || background.is_invalid() {
            for brush in [control, background] {
                if !brush.is_invalid() {
                    let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
                }
            }
            return None;
        }
        Some(Self {
            control,
            background,
            text: native_color(colors.text),
            control_color,
        })
    }
}

impl Drop for ThemeBrushes {
    fn drop(&mut self) {
        for brush in [self.control, self.background] {
            let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
        }
    }
}

/// Visual styles for standard controls: dark variants in the dark theme,
/// the default theme otherwise (high contrast uses system colors).
fn apply_control_themes(c: ShellControls, theme: EffectiveTheme) {
    let dark = theme.is_dark();
    for (window, dark_class) in [
        (c.command, w!("DarkMode_Explorer")),
        (c.sidebar, w!("DarkMode_Explorer")),
        (c.find, w!("DarkMode_CFD")),
    ] {
        let _ = unsafe {
            if dark {
                SetWindowTheme(window, dark_class, PCWSTR::null())
            } else {
                SetWindowTheme(window, PCWSTR::null(), PCWSTR::null())
            }
        };
    }
}

/// Paints the owner-drawn command button from the active palette, so light,
/// dark, and high-contrast (system colors) themes all apply.
fn draw_command_button(hwnd: HWND, item: &DRAWITEMSTRUCT) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    let (command, theme) = {
        let Ok(state) = state.try_borrow() else {
            return false;
        };
        (state.controls.map(|c| c.command), state.theme)
    };
    if command != Some(item.hwndItem) {
        return false;
    }
    let colors = palette(theme);
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let (face, text) = if pressed {
        (colors.deck_pressed, colors.text)
    } else if disabled {
        (colors.sheet, colors.text_tertiary)
    } else {
        (colors.sheet, colors.text)
    };
    let dc = item.hDC;
    let rect = item.rcItem;
    fill(dc, &rect, native_color(face));
    let border = unsafe { CreateSolidBrush(native_color(colors.stroke_strong)) };
    if !border.is_invalid() {
        unsafe {
            FrameRect(dc, &rect, border);
            let _ = DeleteObject(HGDIOBJ(border.0));
        }
    }
    let mut label = [0_u16; 128];
    let length = unsafe { GetWindowTextW(item.hwndItem, &mut label) };
    let length = usize::try_from(length).unwrap_or(0).min(label.len());
    let mut text_rect = rect;
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, native_color(text));
        style::draw_text(
            dc,
            &mut label[..length],
            &mut text_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let mut focus = rect;
        focus.left += 3;
        focus.top += 3;
        focus.right -= 3;
        focus.bottom -= 3;
        let _ = unsafe { DrawFocusRect(dc, &focus) };
    }
    true
}

fn themed_control_brush(hwnd: HWND, dc: HDC) -> Option<HBRUSH> {
    let state = unsafe { app_state_handle(hwnd) }?;
    let state = state.try_borrow().ok()?;
    let brushes = state.brushes.as_ref()?;
    unsafe {
        SetTextColor(dc, brushes.text);
        SetBkColor(dc, brushes.control_color);
    }
    Some(brushes.control)
}

const NO_RECT: PixelRect = PixelRect {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
};

/// The last layout's bands, for painting the shell window's own background
/// (`WM_ERASEBKGND`): the deck, the sheet rows, the status bar parts.
#[derive(Clone, Copy, Debug)]
struct Bands {
    command: PixelRect,
    sidebar: PixelRect,
    find: PixelRect,
    status: PixelRect,
    breadcrumb: PixelRect,
    diagnostics: PixelRect,
    sheet: PixelRect,
    /// The rows above the WebView inside the sheet.
    rows: PixelRect,
    status_parts: crate::layout::StatusParts,
    /// The chrome DPI of the layout.
    dpi: u32,
}

impl Bands {
    const EMPTY: Self = Self {
        command: NO_RECT,
        sidebar: NO_RECT,
        find: NO_RECT,
        status: NO_RECT,
        breadcrumb: NO_RECT,
        diagnostics: NO_RECT,
        sheet: NO_RECT,
        rows: NO_RECT,
        status_parts: crate::layout::StatusParts {
            text: NO_RECT,
            meter: NO_RECT,
            percent: NO_RECT,
            zoom: NO_RECT,
        },
        dpi: 96,
    };
}

/// What the shell window paints from the reading state: the status bar's
/// reading-progress meter and the document header's scrolled hairline
/// (spec 5.6, 5.9). Updated by `refresh_status`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct SheetMarks {
    /// Percent read of the document the reader works in; `None` hides the
    /// meter (no scroll report yet, rendering, a failed render).
    meter: Option<u8>,
    /// The document is scrolled: the header shows its bottom hairline.
    scrolled: bool,
}

thread_local! {
    static BANDS: Cell<Bands> = const { Cell::new(Bands::EMPTY) };
    static MARKS: Cell<SheetMarks> = const {
        Cell::new(SheetMarks {
            meter: None,
            scrolled: false,
        })
    };
}

fn to_rect(rect: PixelRect) -> RECT {
    RECT {
        left: i32::try_from(rect.x).unwrap_or(i32::MAX),
        top: i32::try_from(rect.y).unwrap_or(i32::MAX),
        right: i32::try_from(rect.right()).unwrap_or(i32::MAX),
        bottom: i32::try_from(rect.bottom()).unwrap_or(i32::MAX),
    }
}

/// Repaints the sheet rows above the document (find field, document
/// header, diagnostics card) and the controls on them.
pub(super) fn invalidate_sheet_rows(hwnd: HWND) {
    redraw_band(hwnd, BANDS.with(Cell::get).rows);
}

/// Repaints `band` of the shell window and the child controls over it
/// (the shell window does not clip its children, so they repaint after it).
fn redraw_band(hwnd: HWND, band: PixelRect) {
    use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow};
    if band.width == 0 || band.height == 0 {
        return;
    }
    let rect = to_rect(band);
    // SAFETY: a repaint request for this thread's own window; the rectangle
    // is a live local.
    let _ = unsafe {
        RedrawWindow(
            Some(hwnd),
            Some(&rect),
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        )
    };
}

/// Repaints the reading-progress meter only: its track with the node's
/// overhang, over the status bar's height. The status text control (1005)
/// sits beside the meter, so it is neither erased nor redrawn and does not
/// flicker while the reader scrolls. The shell window paints the meter in
/// `WM_ERASEBKGND`, so the request keeps `RDW_ERASE` for that rectangle;
/// `RDW_NOCHILDREN` keeps every child control out of it.
fn redraw_meter(hwnd: HWND, bands: &Bands) {
    use windows::Win32::Graphics::Gdi::{RDW_ERASE, RDW_INVALIDATE, RDW_NOCHILDREN, RedrawWindow};
    let Some(rect) = meter_rect(bands) else {
        return;
    };
    // SAFETY: a repaint request for this thread's own window; the rectangle
    // is a live local.
    let _ = unsafe {
        RedrawWindow(
            Some(hwnd),
            Some(&rect),
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_NOCHILDREN,
        )
    };
}

/// The pixels the meter can paint: its track widened by one node on each
/// side (the node overhangs the track ends) and its percent label (UI-32),
/// over the status bar's height. `None` when the bar has no meter.
fn meter_rect(bands: &Bands) -> Option<RECT> {
    let meter = bands.status_parts.meter;
    if meter.width == 0 || meter.height == 0 || bands.status.height == 0 {
        return None;
    }
    let node = render2d::px(Dip::METER_NODE.0, bands.dpi);
    let track = to_rect(meter);
    let status = to_rect(bands.status);
    Some(RECT {
        left: (track.left - node).max(status.left),
        top: status.top,
        right: (track.right + node)
            .max(to_rect(bands.status_parts.percent).right)
            .min(status.right),
        bottom: status.bottom,
    })
}

/// `refresh_status`: the meter and the header hairline follow the reading
/// state; their bands repaint when they changed.
fn update_sheet_marks(hwnd: Option<HWND>, marks: SheetMarks) {
    let previous = MARKS.with(|cell| cell.replace(marks));
    let Some(hwnd) = hwnd.filter(|_| previous != marks) else {
        return;
    };
    let bands = BANDS.with(Cell::get);
    if previous.meter != marks.meter {
        redraw_meter(hwnd, &bands);
    }
    if previous.scrolled != marks.scrolled {
        redraw_band(hwnd, bands.breadcrumb);
    }
}

/// Paints the shell window's background in every theme (UI-1, UI-14): the
/// deck behind everything (command bar, sidebar, status bar, the margin
/// left of the sheet), the sheet rows (find bar with its hairline, the
/// document header with a hairline only while the document is scrolled,
/// the diagnostics card), the find field frame, the sheet's rounded
/// top-left corner, and the status bar's reading-progress meter and zoom
/// text. Direct2D draws the rounded parts and the text outside high
/// contrast, with a GDI fallback; high contrast uses system colours only
/// (GDI).
fn erase_themed_background(hwnd: HWND, dc: HDC) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    let Ok((theme, severity, sidebar_shown, fonts, find)) = state.try_borrow().map(|state| {
        (
            state.theme,
            state.chrome.diagnostic_severity(),
            state
                .portable
                .try_borrow()
                .is_ok_and(|app| app.sidebar_visible()),
            state.chrome.paint_fonts(),
            state.controls.map(|c| c.find),
        )
    }) else {
        return false;
    };
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return false;
    }
    let colors = palette(theme);
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let (page, bar, sheet, line) = if high_contrast {
        (
            ColorSpec::System(SystemColorRole::Window),
            ColorSpec::System(SystemColorRole::Window),
            ColorSpec::System(SystemColorRole::Window),
            ColorSpec::System(SystemColorRole::WindowText),
        )
    } else {
        (colors.deck, colors.deck, colors.sheet, colors.hairline)
    };
    let sidebar = style::sidebar_colors(theme, colors);
    let bands = BANDS.with(Cell::get);
    let marks = MARKS.with(Cell::get);
    fill(dc, &client, native_color(page));
    // frame: on the Mica band the band is black, alpha 0: the backdrop
    // shows through the extended frame (phase 6c, UI-45).
    if caption::band_is_mica() {
        let (band, _) = caption::band();
        if band.height > 0 {
            fill(dc, &to_rect(band), COLORREF(0));
        }
    }
    // The command bar has no rule below it (UI-8): it is one deck with
    // the tab strip under it.
    if bands.command.height > 0 {
        fill(dc, &to_rect(bands.command), native_color(bar));
    }
    if bands.rows.height > 0 {
        fill(dc, &to_rect(bands.rows), native_color(sheet));
    }
    // The find bar always has a hairline under it; the document header
    // only while the document is scrolled (spec 5.6, 5.7).
    for (band, ruled) in [(bands.find, true), (bands.breadcrumb, marks.scrolled)] {
        if band.height > 0 && ruled {
            let rect = to_rect(band);
            fill(
                dc,
                &RECT {
                    top: rect.bottom - 1,
                    ..rect
                },
                native_color(line),
            );
        }
    }
    if bands.sidebar.width > 0 {
        fill(
            dc,
            &to_rect(bands.sidebar),
            native_color(sidebar.background),
        );
    }
    // The status bar is on the deck, with no rule above it (spec 5.9).
    if bands.status.height > 0 {
        fill(dc, &to_rect(bands.status), native_color(bar));
    }
    let focused = find.is_some_and(|find| unsafe { GetFocus() } == find);
    paint_find_field(dc, &bands, theme, colors, focused, fonts.glyph);
    if bands.sidebar.width > 0 {
        sidebar::paint_filter_field(dc, theme, colors, fonts.glyph);
    }
    diagnostics::paint_card(
        dc,
        bands.diagnostics,
        theme,
        diagnostics::card_colors(theme, colors, severity),
        bands.dpi,
    );
    let left = if sidebar_shown {
        sidebar.background
    } else {
        colors.deck
    };
    paint_sheet_corner(dc, &bands, theme, colors, left);
    paint_status_marks(dc, &bands, marks, theme, colors, fonts.caption);
    true
}

/// The find field (spec 5.7): a 32-DIP frame with `radius::CONTROL`
/// corners and a `stroke_strong` border (a 2-DIP `primary` ring while the
/// box has the focus), and the search glyph `E721` before the box.
fn paint_find_field(
    dc: HDC,
    bands: &Bands,
    theme: EffectiveTheme,
    colors: crate::theme::Palette,
    focused: bool,
    glyph_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
) {
    use crate::theme::{radius, type_scale};
    if bands.find.height == 0 {
        return;
    }
    let dpi = bands.dpi;
    let geometry = crate::find::FindBarGeometry::compute(bands.find, dpi);
    if geometry.field.width == 0 || geometry.field.height == 0 {
        return;
    }
    let field = to_rect(geometry.field);
    let glyph_box = to_rect(geometry.glyph);
    let radius = render2d::px(radius::CONTROL, dpi);
    let ring = render2d::px(crate::theme::metrics::FOCUS_RING, dpi);
    const SEARCH: char = '\u{E721}';
    if theme == EffectiveTheme::HighContrast {
        use SystemColorRole as S;
        let window = native_color(ColorSpec::System(S::Window));
        let (frame, width) = if focused {
            (native_color(ColorSpec::System(S::Highlight)), ring)
        } else {
            (native_color(ColorSpec::System(S::WindowText)), 1)
        };
        fill(dc, &field, window);
        for step in 0..width.max(1) {
            style::frame_round(dc, &style::inset(&field, step, step), frame, radius);
        }
        paint_gdi_glyph(
            dc,
            SEARCH,
            &glyph_box,
            native_color(ColorSpec::System(S::WindowText)),
            glyph_font,
        );
        return;
    }
    let (border, width) = if focused {
        (colors.primary, ring)
    } else {
        (colors.stroke_strong, 1)
    };
    let painted = render2d::enabled(theme)
        && render2d::paint(dc, &field, dpi, |canvas| {
            canvas.fill(&field, native_color(colors.sheet));
            canvas.stroke_round(&field, native_color(border), radius, width);
            canvas.glyph(
                SEARCH,
                &glyph_box,
                native_color(colors.text_secondary),
                type_scale::ICON_SMALL.size + 2,
            );
        });
    if !painted {
        fill(dc, &field, native_color(colors.sheet));
        for step in 0..width.max(1) {
            style::frame_round(
                dc,
                &style::inset(&field, step, step),
                native_color(border),
                radius,
            );
        }
        paint_gdi_glyph(
            dc,
            SEARCH,
            &glyph_box,
            native_color(colors.text_secondary),
            glyph_font,
        );
    }
}

/// One centred icon glyph with GDI (the fallback and high-contrast paths).
fn paint_gdi_glyph(
    dc: HDC,
    glyph: char,
    rect: &RECT,
    color: COLORREF,
    font: Option<windows::Win32::Graphics::Gdi::HFONT>,
) {
    let Some(font) = font else {
        return;
    };
    let mut text: Vec<u16> = glyph.to_string().encode_utf16().collect();
    let mut area = *rect;
    // SAFETY: the DC belongs to this WM_ERASEBKGND; the previous font is
    // selected back.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        style::draw_text(
            dc,
            &mut text,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, previous);
    }
}

/// The sheet's rounded top-left corner (spec 4.1, 3.8 E1): an 8-DIP
/// quarter circle of the sheet over `left` (the deck or the sidebar) with a
/// one-pixel `hairline` arc that meets the tab strip's bottom line. Drawn
/// only when a sheet row (find bar, header or diagnostics) is the sheet's
/// top: the WebView window is rectangular. Direct2D only: without it, and
/// in high contrast (deck and sheet are both Window), the corner stays
/// square.
fn paint_sheet_corner(
    dc: HDC,
    bands: &Bands,
    theme: EffectiveTheme,
    colors: crate::theme::Palette,
    left: ColorSpec,
) {
    if bands.rows.height == 0 || bands.sheet.width == 0 || !render2d::enabled(theme) {
        return;
    }
    let dpi = bands.dpi;
    let radius = i32::try_from(
        Dip::SHEET_RADIUS
            .to_pixels(dpi)
            .min(bands.rows.height)
            .min(bands.sheet.width),
    )
    .unwrap_or(0);
    if radius <= 1 {
        return;
    }
    let sheet = to_rect(bands.sheet);
    let corner = RECT {
        left: sheet.left,
        top: sheet.top,
        right: sheet.left + radius,
        bottom: sheet.top + radius,
    };
    // The arc's shape starts one pixel above and left of the sheet, so the
    // hairline runs into the tab strip's line; the corner box clips it.
    let outer = RECT {
        left: sheet.left - 1,
        top: sheet.top - 1,
        right: sheet.left - 1 + radius * 4,
        bottom: sheet.top - 1 + radius * 4,
    };
    let inner = style::inset(&outer, 1, 1);
    let _ = render2d::paint(dc, &corner, dpi, |canvas| {
        canvas.fill(&corner, native_color(left));
        canvas.fill_round(&outer, native_color(colors.hairline), radius);
        canvas.fill_round(&inner, native_color(colors.sheet), radius - 1);
    });
}

/// The status bar's reading-progress meter, its percent label and the
/// interface zoom text (spec 5.9, UI-32): a 96 x 4-DIP pill track in
/// `hairline`, the read share in `thread` with a 6-DIP node at its end;
/// "18%" 8 DIPs right of it and "150%" (when the zoom is not 100 %) in
/// `caption` `text_secondary`. High contrast: a one-pixel WindowText track with
/// a Highlight fill, no node (spec 3.5).
fn paint_status_marks(
    dc: HDC,
    bands: &Bands,
    marks: SheetMarks,
    theme: EffectiveTheme,
    colors: crate::theme::Palette,
    caption_font: Option<windows::Win32::Graphics::Gdi::HFONT>,
) {
    use crate::theme::type_scale;
    let dpi = bands.dpi;
    let parts = bands.status_parts;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let zoom = crate::zoom::percent();
    let zoom_text = (parts.zoom.width > 0 && zoom != 100).then(|| format!("{zoom}%"));
    let (deck, text) = if high_contrast {
        (
            ColorSpec::System(SystemColorRole::Window),
            ColorSpec::System(SystemColorRole::WindowText),
        )
    } else {
        (colors.deck, colors.text_secondary)
    };
    // A caption label on the deck: Direct2D, else GDI.
    let label = |label: &str, rect: RECT, centre: bool| {
        let (align, format) = if centre {
            (render2d::Align::Center, DT_CENTER)
        } else {
            (render2d::Align::Leading, DT_LEFT)
        };
        let painted = render2d::enabled(theme)
            && render2d::paint(dc, &rect, dpi, |canvas| {
                canvas.fill(&rect, native_color(deck));
                canvas.text(
                    label,
                    &rect,
                    native_color(text),
                    render2d::Font::new(type_scale::CAPTION, align),
                );
            });
        if !painted && let Some(font) = caption_font {
            fill(dc, &rect, native_color(deck));
            let mut wide: Vec<u16> = label.encode_utf16().collect();
            let mut area = rect;
            // SAFETY: the DC belongs to this WM_ERASEBKGND; the previous
            // font is selected back.
            unsafe {
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, native_color(text));
                let previous = SelectObject(dc, HGDIOBJ(font.0));
                style::draw_text(
                    dc,
                    &mut wide,
                    &mut area,
                    format | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(dc, previous);
            }
        }
    };
    if let Some(zoom_label) = zoom_text {
        label(&zoom_label, to_rect(parts.zoom), true);
    }
    let Some(percent) = marks.meter else {
        return;
    };
    if parts.meter.width == 0 || parts.meter.height == 0 {
        return;
    }
    // UI-32: the percent read next to the meter ("18%"); the status
    // control's text keeps it for UI Automation.
    if parts.percent.width > 0 {
        label(
            &crate::doc_details::meter_label(percent),
            to_rect(parts.percent),
            false,
        );
    }
    let track = to_rect(parts.meter);
    let filled = i32::try_from(crate::layout::meter_fill(parts.meter.width, percent)).unwrap_or(0);
    let fill_rect = RECT {
        right: track.left + filled,
        ..track
    };
    if high_contrast {
        use SystemColorRole as S;
        let frame = unsafe { CreateSolidBrush(native_color(ColorSpec::System(S::WindowText))) };
        if !frame.is_invalid() {
            // SAFETY: a brush made above, deleted after use.
            unsafe {
                FrameRect(dc, &track, frame);
                let _ = DeleteObject(HGDIOBJ(frame.0));
            }
        }
        // Inside the one-pixel track frame.
        fill(
            dc,
            &style::inset(&fill_rect, 1, 1),
            native_color(ColorSpec::System(S::Highlight)),
        );
        return;
    }
    let node = render2d::px(Dip::METER_NODE.0, dpi);
    let centre_y = (track.top + track.bottom) / 2;
    let node_x = track.left + filled;
    let node_rect = RECT {
        left: node_x - node / 2,
        top: centre_y - node / 2,
        right: node_x - node / 2 + node,
        bottom: centre_y - node / 2 + node,
    };
    // The paint box holds the node where it overhangs the track.
    let bounds = RECT {
        left: track.left - node,
        top: track.top.min(node_rect.top),
        right: track.right + node,
        bottom: track.bottom.max(node_rect.bottom),
    };
    let pill = (track.bottom - track.top) / 2;
    let painted = render2d::enabled(theme)
        && render2d::paint(dc, &bounds, dpi, |canvas| {
            canvas.fill(&bounds, native_color(colors.deck));
            canvas.fill_round(&track, native_color(colors.hairline), pill);
            if filled > 0 {
                canvas.fill_round(&fill_rect, native_color(colors.thread), pill);
            }
            canvas.fill_round(&node_rect, native_color(colors.thread), node / 2);
        });
    if !painted {
        style::fill_round(dc, &track, native_color(colors.hairline), pill);
        if filled > 0 {
            style::fill_round(dc, &fill_rect, native_color(colors.thread), pill);
        }
        style::fill_round(dc, &node_rect, native_color(colors.thread), node / 2);
    }
}

fn system_prefers_dark() -> bool {
    let mut light_theme = 1_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light_theme as *mut u32).cast::<c_void>()),
            Some(&mut size),
        )
    };
    status.is_ok() && size == std::mem::size_of::<u32>() as u32 && light_theme == 0
}

/// The title bar follows the theme (Windows 11; Windows 10 ignores the
/// color attributes, and every failure is ignored): immersive dark mode in
/// the dark theme, and the caption, caption text and border colors of the
/// palette (the caption on the deck, the command bar's color, so the two
/// read as one band; the border is the hairline, UI-1). High contrast restores the system colors
/// (`DWMWA_COLOR_DEFAULT`). The system caption buttons stay.
fn apply_window_theme(hwnd: HWND, theme: EffectiveTheme) {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWINDOWATTRIBUTE,
    };
    /// `DWMWA_COLOR_DEFAULT`: the system's own color.
    const COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
    let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute,
                (&value as *const u32).cast::<c_void>(),
                std::mem::size_of_val(&value) as u32,
            )
        };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(theme.is_dark()));
    let colors = palette(theme);
    let (caption, text, border) = if theme == EffectiveTheme::HighContrast {
        (COLOR_DEFAULT, COLOR_DEFAULT, COLOR_DEFAULT)
    } else {
        (
            native_color(colors.deck).0,
            native_color(colors.text).0,
            native_color(colors.hairline).0,
        )
    };
    // frame: the integrated frame has no system caption to colour (and a
    // caption colour would cover a backdrop): the system defaults.
    let (caption, text) = if caption::integrated() {
        (COLOR_DEFAULT, COLOR_DEFAULT)
    } else {
        (caption, text)
    };
    set(DWMWA_CAPTION_COLOR, caption);
    set(DWMWA_TEXT_COLOR, text);
    set(DWMWA_BORDER_COLOR, border);
}

/// The window title: "Marknexia — <document>" for the active tab, as the
/// .NET store edition shows it, else "Marknexia".
pub(crate) fn window_title(document: Option<&str>) -> String {
    match document.filter(|title| !title.is_empty()) {
        Some(title) => format!("Marknexia \u{2014} {title}"),
        None => "Marknexia".to_owned(),
    }
}

fn update_window_title(state: &Rc<RefCell<AppState>>) {
    let Some((window, title)) = crate::reentry::read(state, |state| {
        let title = crate::reentry::read(&state.portable, |app| {
            let active = app.active_tab()?;
            // Placeholder tabs (no document) keep the plain product name.
            state.chrome.has_document(active.get()).then_some(())?;
            app.tabs()
                .tabs()
                .iter()
                .find(|tab| tab.id() == active)
                .map(|tab| tab.title().to_owned())
        })
        .flatten();
        (state.chrome.window(), title)
    }) else {
        return;
    };
    let Some(window) = window else {
        return;
    };
    let text: Vec<u16> = window_title(title.as_deref())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated buffer that outlives the call; no borrow held.
    let _ = unsafe { SetWindowTextW(window, PCWSTR::from_raw(text.as_ptr())) };
}

fn webview_color(spec: ColorSpec) -> HostColor {
    let color = native_color(spec).0;
    HostColor {
        alpha: 255,
        red: (color & 0xff) as u8,
        green: ((color >> 8) & 0xff) as u8,
        blue: ((color >> 16) & 0xff) as u8,
    }
}

/// Checks the WebView session out of the shell state. Returns `None` when
/// there is no session, when an outer call has it checked out, and when an
/// outer frame still borrows the state (`reentry`): every caller already
/// treats `None` as "not available now". A plain `borrow_mut` here panicked
/// inside the window procedure and aborted the process when a sent message
/// reached a caller under an outer shared borrow (PR 27 CI run 48920574620, x64,
/// `native_high_contrast`).
fn take_session(state: &Rc<RefCell<AppState>>) -> Option<WebViewSession> {
    let Ok(mut state) = state.try_borrow_mut() else {
        return None;
    };
    let session = state.webview.take();
    if session.is_some() {
        state.webview_checked_out = true;
    }
    session
}
fn restore_session(state: &Rc<RefCell<AppState>>, session: WebViewSession) {
    let mut state = state.borrow_mut();
    state.webview_checked_out = false;
    if !state.destroyed {
        state.webview = Some(session);
    }
}
/// Makes `tab_id` the visible controller. Returns false when the session is
/// checked out by an outer call or rejects the selection. Without a WebView
/// session (runtime unavailable) there is no controller to disagree with.
fn select_webview(state: &Rc<RefCell<AppState>>, tab_id: u64) -> bool {
    // A borrowed state counts as checked out: the switch cannot be made now,
    // and `None` from `take_session` below must keep meaning "no runtime".
    let checked_out = crate::reentry::read(state, |state| state.webview_checked_out);
    if checked_out != Some(false) || !crate::reentry::is_free(state) {
        return false;
    }
    let Some(mut session) = take_session(state) else {
        return true;
    };
    // A tab whose render is pending has no controller: show none.
    let has_document = session.has_document(tab_id);
    let result = if has_document {
        session.select_tab(tab_id)
    } else {
        session.clear_selection()
    };
    let error = result
        .err()
        .map(|error| format!("WebView2 select: {error:?}"));
    restore_session(state, session);
    match error {
        Some(error) => {
            state.borrow_mut().notice = Some(error);
            false
        }
        None => {
            state.borrow_mut().webview_active = has_document.then_some(tab_id);
            true
        }
    }
}

/// UIA `Select` handler; see the acknowledgement contract in `initialize`.
fn select_from_automation(hwnd: HWND, id: TabId) -> bool {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return false;
    };
    // UIA can call in while an outer frame holds the state (a nested pump).
    // A shared outer borrow still lets the portable selection change now,
    // so IsSelected agrees on return; only the repaint waits for the loop.
    // When even that is impossible, UIA clients (which do not retry) get
    // S_OK and the selection is applied from the message loop, like the
    // deferred WebView switch; it raises ElementSelected then. A tab closed
    // meanwhile is dropped.
    let Some(portable) = crate::reentry::read(&state, |state| Rc::clone(&state.portable))
        .filter(|portable| crate::reentry::is_free(portable))
    else {
        input::defer_automation_select(id);
        return true;
    };
    let already_active = portable.borrow().active_tab() == Some(id);
    if already_active {
        return true;
    }
    let selected = portable.borrow_mut().select_tab(id);
    if !selected {
        return false;
    }
    if shell_free(&state) {
        refresh_tabs(&state, Some(id));
    } else {
        // The strip cannot repaint now: the repaint and ElementSelected
        // follow together from the loop, so clients observe agreement.
        input::defer_selected(id);
    }
    let posted = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_APPLY_WEBVIEW_SELECTION,
            WPARAM(id.get() as usize),
            LPARAM(0),
        )
    };
    if posted.is_err() {
        revert_to_webview_tab(&state);
        return false;
    }
    true
}

/// Runs outside any UIA call, so WebView2 COM is allowed here.
fn apply_automation_selection(hwnd: HWND, raw_id: u64) {
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    if !shell_free(&state) {
        // Dispatched by a nested pump: run it from the message loop.
        input::defer_selection(raw_id);
        return;
    }
    let portable = Rc::clone(&state.borrow().portable);
    let active = portable.borrow().active_tab();
    // A later selection superseded this one; it posted its own switch.
    if active.map(TabId::get) != Some(raw_id) {
        return;
    }
    if !select_webview(&state, raw_id) {
        revert_to_webview_tab(&state);
    }
}

/// Restores portable selection to the tab the WebView actually shows.
fn revert_to_webview_tab(state: &Rc<RefCell<AppState>>) {
    let (portable, shown) = {
        let state = state.borrow();
        (Rc::clone(&state.portable), state.webview_active)
    };
    let target = shown.and_then(|raw| {
        portable
            .borrow()
            .tabs()
            .tabs()
            .iter()
            .find(|tab| tab.id().get() == raw)
            .map(|tab| tab.id())
    });
    if let Some(target) = target {
        let _ = portable.borrow_mut().select_tab(target);
        refresh_tabs(state, Some(target));
    }
}

/// `SPI_SETCLIENTAREAANIMATION`, the `WM_SETTINGCHANGE` code for Windows
/// "Animation effects".
const SPI_SETCLIENTAREAANIMATION: usize = 0x1043;

/// Windows "Animation effects" (`SPI_GETCLIENTAREAANIMATION`); on when the
/// query fails, as Windows defaults.
pub(super) fn animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL(1);
    // SAFETY: the query writes one BOOL into `enabled`.
    let queried = unsafe {
        windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            windows::Win32::UI::WindowsAndMessaging::SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    queried.is_err() || enabled.as_bool()
}

fn high_contrast() -> bool {
    let mut value = windows::Win32::UI::Accessibility::HIGHCONTRASTW {
        cbSize: std::mem::size_of::<windows::Win32::UI::Accessibility::HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            windows::Win32::UI::WindowsAndMessaging::SPI_GETHIGHCONTRAST,
            value.cbSize,
            Some((&mut value as *mut windows::Win32::UI::Accessibility::HIGHCONTRASTW).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && value.dwFlags.0 & windows::Win32::UI::Accessibility::HCF_HIGHCONTRASTON.0 != 0
    }
}

fn webview_folder() -> PathBuf {
    // Measurement harnesses may isolate the WebView2 profile (cold starts);
    // only an absolute path is honored.
    if let Some(folder) = std::env::var_os("MARKNEXIA_WEBVIEW2_USER_DATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return folder;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Marknexia")
        .join("WebView2")
}

fn enable_dpi() -> Result<(), Error> {
    match unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        Ok(()) => Ok(()),
        Err(error) => {
            let current = unsafe { GetThreadDpiAwarenessContext() };
            if unsafe {
                AreDpiAwarenessContextsEqual(current, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            }
            .as_bool()
            {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// The portable tab state inside the shell state (`reentry::is_free_nested`).
fn portable_cell(state: &AppState) -> &RefCell<PortableAppState> {
    &state.portable
}

/// True when neither the shell state nor the portable state inside it is
/// borrowed: every entry point that can run reentrantly checks this and
/// defers its work otherwise (`reentry`).
fn shell_free(state: &RefCell<AppState>) -> bool {
    crate::reentry::is_free_nested(state, portable_cell)
}

unsafe fn app_state_handle(hwnd: HWND) -> Option<Rc<RefCell<AppState>>> {
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Rc<RefCell<AppState>>;
    if pointer.is_null() {
        None
    } else {
        // SAFETY: GWLP_USERDATA owns a boxed Rc from WM_NCCREATE until it is
        // cleared in WM_NCDESTROY. Cloning creates a scoped strong handle, so
        // nested dispatch cannot invalidate the allocation. No AppState
        // reference or RefCell borrow is returned from this function.
        Some(Rc::clone(unsafe { &*pointer }))
    }
}
unsafe fn set_user_data(hwnd: HWND, value: isize) -> Result<(), Error> {
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, value) };
    if previous == 0 && unsafe { GetLastError() } != WIN32_ERROR(0) {
        Err(Error::from_thread())
    } else {
        Ok(())
    }
}

fn close_state(state: &Rc<RefCell<AppState>>) {
    // reading: the open tabs and unsaved positions, before anything closes.
    reading_state::save_on_exit(state);
    input::shutdown(state);
    let (mut session, mut accessibility, apartment, observer, controls) = {
        let mut state = state.borrow_mut();
        if state.destroyed {
            return;
        }
        state.destroyed = true;
        state.uia_selection.take();
        // chrome: cancel repository work.
        state.chrome.shutdown();
        // runtime: stop setup notifications and a running download.
        state.runtime.shutdown();
        (
            state.webview.take(),
            state.accessibility.take(),
            state.apartment.take(),
            state.page_observer.take(),
            state.controls.take(),
        )
    };
    if let Some(accessibility) = accessibility.as_mut() {
        accessibility.disconnect();
    }
    let error = session
        .as_mut()
        .and_then(|session| session.close().err())
        .map(|error| format!("WebView2 close: {error:?}"));
    drop(session);
    drop(observer);
    render2d::release();
    drop(apartment);
    style::clear_brushes();
    let mut state = state.borrow_mut();
    if error.is_some() {
        state.shell_error = error;
    }
    let _ = controls;
}
