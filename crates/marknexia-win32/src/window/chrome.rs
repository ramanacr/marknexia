//! Shell chrome ported from the .NET `MainWindow`: toolbar and menu bar,
//! sidebar (outline, repository tree, recent files, splitter), diagnostics
//! bar and the settings that persist them.
//!
//! `window.rs` calls into this module through a few hooks (`install`,
//! `after_startup`, `handle_message`, `translate_message`, `note_render`,
//! `filter_render_outcome`, `layout_inputs`, `layout_children`,
//! `tabs_changed`, `theme_changed`, `after_poll`, `route_accelerator`).
//!
//! Invariants kept from `window.rs`:
//! - `AppState` stays the one `Rc<RefCell<_>>` in `GWLP_USERDATA`;
//! - no `RefCell` borrow is held while a control is sent a message, a dialog
//!   runs, or WebView2 is called: data is copied out first;
//! - control notifications (`WM_COMMAND`, `WM_NOTIFY`) only queue an action
//!   and post `WM_CHROME_ACTION`; the action runs from the message loop, as
//!   the Open dialog does (`WM_OPEN_DIALOG`).

mod bookmarks;
mod library;
mod links;
mod search;
mod updater;

pub(super) use bookmarks::{
    MENU_BOOKMARK, MENU_COLLECTIONS, MENU_FAVORITE, after_startup as library_after_startup,
    home_page, install as library_install,
};
pub(super) use library::append_library_items;

pub(super) use links::{page_messages as link_page_messages, timing_step as link_timing_step};

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::c_void,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use marknexia_core::{
    contracts::DiagnosticSeverity, reading::ReadingPreferences,
    settings::ThemePreference as StoredTheme,
};
use marknexia_files::{
    path::GatedPath,
    repository::{ScanError, ScanLimits, build_repository_tree, detect_repository_root},
    settings_store::SettingsStore,
    shell_store::ShellStore,
};
use marknexia_webview::host::ShellAccelerator;
use windows::Win32::{
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        Variant::VARIANT,
    },
    UI::{
        Accessibility::{
            CAccPropServices, IAccPropServices, IsContentElement_Property_GUID,
            IsControlElement_Property_GUID, Name_Property_GUID, PROPID_ACC_NAME,
        },
        WindowsAndMessaging::{CHILDID_SELF, OBJID_CLIENT},
    },
};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::{
            DeleteObject, HDC, HFONT, HGDIOBJ, InvalidateRect, SetBkColor, SetTextColor,
        },
        UI::{
            Controls::{
                DRAWITEMSTRUCT, HTREEITEM, MEASUREITEMSTRUCT, NMHDR, NMTREEVIEWW, SetWindowTheme,
            },
            Input::KeyboardAndMouse::{
                EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE,
                VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
            },
            WindowsAndMessaging::{
                CheckMenuItem, GetNextDlgTabItem, GetWindowTextLengthW, GetWindowTextW,
                GetWindowThreadProcessId, HMENU, HWND_TOP, IsChild, IsWindow, KillTimer,
                MF_BYCOMMAND, MF_CHECKED, MF_UNCHECKED, MSG, PostMessageW, SW_HIDE, SW_SHOWNA,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetTimer, SetWindowPos,
                SetWindowTextW, ShowWindow, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_CTLCOLOREDIT,
                WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_INITMENUPOPUP, WM_KEYDOWN,
                WM_MEASUREITEM, WM_MENUCHAR, WM_MENUSELECT, WM_NOTIFY, WM_PAINT, WM_SYSKEYDOWN,
                WM_TIMER,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{
    AppState, ShellControls, WM_OPEN_DIALOG, WindowError, app_state_handle,
    breadcrumb::{self as crumbs, BreadcrumbControls},
    caption,
    diagnostics::{self, DiagnosticsControls},
    dialogs, execute_command, menu_strip, menu_theme, move_child, native_color, open_document,
    palette, preferences, reflow, refresh_status, restore_session, select_tab_id, settings_bridge,
    shell_ops, sidebar, start_render, style, take_session,
    toolbar::{self, Toolbar},
    update_theme,
};
use crate::{
    breadcrumb::Breadcrumb,
    chrome_model::{
        ANCHOR_COPY_FAILED, ChromeCommand, DIAGNOSTICS_COPIED, DiagnosticsBar, DiagnosticsFacts,
        OutlineEntry, REPOSITORY_INCOMPLETE_NOTICE, SBOM_COPIED, SBOM_FAILED, SBOM_MISSING,
        SidebarMode, SidebarResize, TROUBLESHOOTING_FAILED, TabLocation, TreeArena, TreeNode,
        anchor_clipboard_text, anchor_copied_notice, clamp_sidebar_width, compact_transition,
        diagnostics_report, dotnet_architecture, remote_assets_notice, repository_header,
        resize_sidebar, reveal_failed_notice, route_chrome_key, same_document_path,
        sidebar_width_dip, text_diagrams_notice,
    },
    documents::{OpenError, check_document_path},
    keyboard::ShellCommand,
    layout::{Dip, PixelRect, ShellLayout},
    theme::{ColorSpec, EffectiveTheme, SystemColorRole, ThemePreference},
    tree_filter::{self, FilterEntry, FilterView},
};

/// Runs queued chrome actions outside the control notification.
const WM_CHROME_ACTION: u32 = WM_APP + 0x40;
/// A repository worker queued a result.
const WM_CHROME_WORKER: u32 = WM_APP + 0x41;

pub(super) const ID_TOGGLE_SIDEBAR: usize = 2001;
pub(super) const ID_BACK: usize = 2002;
pub(super) const ID_FORWARD: usize = 2003;
pub(super) const ID_RELOAD: usize = 2004;
pub(super) const ID_OPEN_FOLDER: usize = 2005;
pub(super) const ID_THEME_LABEL: usize = 2006;
pub(super) const ID_THEME: usize = 2007;
/// input: the find toggle (.NET `SearchToggleButton`); handled by `input`.
pub(super) const ID_FIND: usize = 2008;
pub(super) const ID_SIDEBAR_HEADER: usize = 2010;
pub(super) const ID_OUTLINE: usize = 2011;
pub(super) const ID_TREE: usize = 2012;
pub(super) const ID_RECENT: usize = 2013;
pub(super) const ID_SPLITTER: usize = 2014;
pub(super) const ID_DIAGNOSTIC_TEXT: usize = 2020;
pub(super) const ID_DIAGNOSTIC_CLOSE: usize = 2021;
pub(super) const ID_DIAGNOSTIC_ICON: usize = 2022;
/// The filter box above the repository tree. The breadcrumb row uses
/// 2060 to 2067 (`breadcrumb`).
pub(super) const ID_FILTER: usize = 2050;
/// The zero-size label that names the filter box for UI Automation.
pub(super) const ID_FILTER_LABEL: usize = 2051;
pub(super) const ID_OUTLINE_LABEL: usize = 2015;
pub(super) const ID_TREE_LABEL: usize = 2016;
pub(super) const ID_RECENT_LABEL: usize = 2017;
pub(super) const MENU_OPEN_FILE: usize = 2101;
pub(super) const MENU_OPEN_FOLDER: usize = 2102;
pub(super) const MENU_CLOSE_TAB: usize = 2103;
pub(super) const MENU_DETAILS: usize = 2104;
pub(super) const MENU_TOGGLE_SIDEBAR: usize = 2111;
pub(super) const MENU_RELOAD: usize = 2112;
/// input: View > Find in document; handled by `input`.
pub(super) const MENU_FIND: usize = 2113;
/// View > Render text diagrams (Rust edition only, TDG-8).
pub(super) const MENU_TEXT_DIAGRAMS: usize = 2114;
pub(super) const MENU_REMOTE_ASSETS: usize = 2121;
/// Settings > Reading preferences (Rust edition only, RP-7).
pub(super) const MENU_PREFERENCES: usize = 2122;
pub(super) const MENU_HELP: usize = 2131;
pub(super) const MENU_ABOUT: usize = 2132;
pub(super) const MENU_TROUBLESHOOTING: usize = 2133;
pub(super) const MENU_SBOM: usize = 2134;
pub(super) const MENU_CHECK_UPDATES: usize = 2135;
/// Help > Handbook and Help > Help for this screen (Rust edition only,
/// HELP-1 and HELP-2).
pub(super) const MENU_HANDBOOK: usize = 2136;
pub(super) const MENU_CONTEXT_HELP: usize = 2137;
/// View > Interface zoom (Rust edition only): in, out, reset and one radio
/// item per step (`marknexia_files::shell_store::ZOOM_STEPS`).
pub(super) const MENU_ZOOM_IN: usize = 2140;
pub(super) const MENU_ZOOM_OUT: usize = 2141;
pub(super) const MENU_ZOOM_RESET: usize = 2142;
pub(super) const MENU_ZOOM_STEP_FIRST: usize = 2150;
/// File > Library folders (Rust edition only).
pub(super) const MENU_LIBRARY_ADD: usize = 2170;
pub(super) const MENU_LIBRARY_REMOVE: usize = 2171;
pub(super) const MENU_LIBRARY_UP: usize = 2172;
pub(super) const MENU_LIBRARY_DOWN: usize = 2173;
pub(super) const MENU_LIBRARY_RETRY: usize = 2174;
/// View > Search documents (Rust edition only, FTS-7).
pub(super) const MENU_SEARCH_DOCUMENTS: usize = 2190;
/// The row buttons (CHROME-3): "Copy heading anchor" for the selected
/// outline row, "Reveal in File Explorer" for the selected tree row.
pub(super) const ID_COPY_ANCHOR: usize = 2018;
pub(super) const ID_REVEAL: usize = 2019;
/// The brand texts (.NET `BrandDetails`). 2030 to 2033 belong to the
/// WebView2 runtime state (`runtime`). The brand image (.NET `BrandIcon`)
/// has no window: `toolbar::paint_brand` paints it.
pub(super) const ID_BRAND_NAME: usize = 2041;
pub(super) const ID_BRAND_TAGLINE: usize = 2042;
/// `ShellControls::sidebar`, the view selector.
const ID_SELECTOR: usize = 1003;
/// `ShellControls::find` (the find box) and `ShellControls::status`.
const ID_FIND_EDIT: usize = 1004;
const ID_STATUS: usize = 1005;
/// The find bar's count text (`find::native::COUNT_ID`).
const ID_FIND_COUNT: usize = 1010;

/// `EN_CHANGE` from the filter box.
const EN_CHANGE: usize = 0x0300;
/// The debounce timer of the filter box and its delay: the tree is filtered
/// once typing pauses.
const FILTER_TIMER: usize = 0x4D58_4654;
const FILTER_DELAY_MS: u32 = 200;

const CBN_SELCHANGE: usize = 1;
const LBN_SELCHANGE: usize = 1;
const LBN_DBLCLK: usize = 2;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const TCM_GETCURSEL: u32 = 0x130B;
const TCN_SELCHANGE: u32 = 0xFFFF_FDD9;
const TVN_ITEMEXPANDINGW: u32 = 0xFFFF_FE3A;
const NM_CLICK: u32 = 0xFFFF_FFFE;
const NM_RETURN: u32 = 0xFFFF_FFFC;
const NM_CUSTOMDRAW: u32 = 0xFFFF_FFF4;
const TVE_EXPAND: u32 = 0x2;
const TVM_SETBKCOLOR: u32 = 0x111D;
const TVM_SETTEXTCOLOR: u32 = 0x111E;
const WM_SETFONT: u32 = 0x0030;
const REPOSITORY_LOAD_FAILED: &str = "The repository tree could not be loaded.";
const FILTER_FAILED: &str = "The file filter could not start.";
const FOLDER_NOT_IN_TREE: &str = "The folder is not in the repository tree.";

#[derive(Clone, Copy)]
pub(super) struct SidebarControls {
    pub header: HWND,
    /// Zero-size labels that name the lists for UIA (see `sidebar::create`).
    pub outline_label: HWND,
    pub tree_label: HWND,
    pub recent_label: HWND,
    pub outline: HWND,
    pub tree: HWND,
    pub recent: HWND,
    /// "Copy heading anchor" (outline view) and "Reveal in File Explorer"
    /// (repository view), at the right of the heading row.
    pub copy_anchor: HWND,
    pub reveal: HWND,
    pub splitter: HWND,
    /// The filter box above the repository tree (repository view only).
    pub filter: HWND,
    pub filter_label: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct ChromeControls {
    pub toolbar: Toolbar,
    pub sidebar: SidebarControls,
    pub breadcrumb: BreadcrumbControls,
    pub diagnostics: DiagnosticsControls,
    pub menu: Option<HMENU>,
    /// The tooltip window for the toolbar and sidebar buttons.
    pub tooltip: Option<HWND>,
}

/// DPI-scaled GDI objects for chrome controls, deleted on drop: the
/// system UI face (Segoe UI Variable Text, else Segoe UI) at the WinUI
/// sizes, and the icon font.
pub(super) struct Fonts {
    dpi: u32,
    /// Body text, 14 DIPs (toolbar labels, lists, tabs, find box).
    pub text: HFONT,
    /// Captions, 12 DIPs (status, find count, recent-file folders).
    pub caption: HFONT,
    /// Section headings, 12 DIPs SemiBold ("Document Map").
    pub heading: HFONT,
    /// `body_strong`, 14 DIPs SemiBold: the document name in the header.
    pub strong: HFONT,
    /// Icons, 16 DIPs.
    pub glyph: HFONT,
    /// .NET `BrandDetails`: the name and the tagline.
    brand_name: HFONT,
    brand_tagline: HFONT,
}

impl Fonts {
    fn new(dpi: u32) -> Self {
        let (brand_name, brand_tagline) = toolbar::brand_fonts(dpi);
        Self {
            dpi,
            text: toolbar::text_font(dpi),
            caption: toolbar::caption_font(dpi),
            heading: toolbar::heading_font(dpi),
            strong: toolbar::strong_font(dpi),
            glyph: toolbar::glyph_font(dpi),
            brand_name,
            brand_tagline,
        }
    }

    fn handles(&self) -> FontSet {
        FontSet {
            text: self.text,
            caption: self.caption,
            heading: self.heading,
            strong: self.strong,
            brand_name: self.brand_name,
            brand_tagline: self.brand_tagline,
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [
            self.text,
            self.caption,
            self.heading,
            self.strong,
            self.glyph,
            self.brand_name,
            self.brand_tagline,
        ] {
            if !font.is_invalid() {
                // SAFETY: each font was created by this struct and is no
                // longer selected: controls get the replacement first.
                let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
            }
        }
    }
}

/// Font handles for the shell window's background paint.
#[derive(Clone, Copy)]
pub(super) struct PaintFonts {
    pub glyph: Option<HFONT>,
    pub caption: Option<HFONT>,
}

/// Font handles copied out of the state for `WM_SETFONT`.
#[derive(Clone, Copy)]
struct FontSet {
    text: HFONT,
    caption: HFONT,
    heading: HFONT,
    strong: HFONT,
    brand_name: HFONT,
    brand_tagline: HFONT,
}

enum ChromeAction {
    Command(ChromeCommand),
    SetMode(SidebarMode),
    OutlineJump(usize),
    OpenRecent(usize),
    Open(PathBuf),
    DismissDiagnostic,
    /// The "Copy heading anchor" button (.NET `CopyAnchor_Click`).
    CopyAnchor,
    /// The "Reveal in File Explorer" button (.NET `RevealFile_Click`).
    Reveal,
    /// A worker gathered the troubleshooting facts: show the dialog.
    ShowTroubleshooting(DiagnosticsFacts),
    /// A worker read the SBOM: show the dialog or the failure.
    ShowSbom(Result<(String, Vec<String>), shell_ops::SbomFailure>),
    /// An update check or install finished (`updater`).
    Update(updater::UpdateResult),
    /// A failed link render restored the tab's previous document: its
    /// header follows.
    TabTitle(u64),
    /// The filter box text changed: the debounce timer starts again.
    FilterChanged,
    /// A breadcrumb folder button: reveal its folder in the tree.
    RevealCrumb(usize),
    /// A link of the home page (COL-6).
    Home(crate::documents::HomeLink),
    /// A page link of the handbook tab (HELP-4): that page is shown.
    HelpPage(crate::help::HelpPage),
    /// The context menu of the tree: the screen point of a right click, or
    /// `None` for the keyboard (Shift+F10, the menu key).
    TreeMenu(Option<(i32, i32)>),
    Sync,
}

// A troubleshooting or software components dialog is open (.NET
// `_isSelfHelpDialogOpen`, `_isSbomDialogOpen`): a second request is
// ignored. Kept outside the state, so the check never borrows it.
thread_local! {
    static HELP_DIALOG_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// File-system work done off the UI thread, so an offline UNC path never
/// blocks the window. Every path passed the lexical gate first.
enum WorkerResult {
    Tree {
        generation: u64,
        result: Result<TreeArena, ScanError>,
    },
    /// The tree reduced to the files that match the filter box text. Dropped
    /// when the text or the tree changed meanwhile.
    Filtered {
        generation: u64,
        tree_generation: u64,
        view: FilterView,
    },
    DetectedRoot(Option<PathBuf>),
    /// One library folder scanned: its tree, or `None` when it is unavailable.
    LibraryRoot {
        id: u64,
        tree: Option<TreeArena>,
    },
    /// The visible recent files (gated, existing), for one listing request.
    Recent {
        generation: u64,
        visible: Vec<String>,
    },
    /// A document to open from the sidebar, after its existence check.
    /// `fragment` is the heading to show (a search result, FTS-8).
    OpenChecked {
        path: PathBuf,
        exists: bool,
        fragment: Option<String>,
    },
    /// A folder to open as the repository, with its README if one exists.
    FolderChecked {
        folder: PathBuf,
        exists: bool,
        readme: Option<PathBuf>,
    },
    /// The saved repository root at startup.
    RootChecked {
        root: PathBuf,
        exists: bool,
    },
    /// The facts for the troubleshooting dialog (the SBOM check touches
    /// the file system).
    Troubleshooting(DiagnosticsFacts),
    /// The SBOM text and its component list, for the dialog.
    Sbom(Result<(String, Vec<String>), shell_ops::SbomFailure>),
    /// An update check or install finished (`updater`).
    Update(updater::UpdateResult),
    /// File Explorer opened, or the error message.
    Revealed(Result<(), String>),
    /// The data folder opened, or the error message.
    DataFolderOpened(Result<(), String>),
    /// A followed link, resolved (`links`).
    LinkResolved {
        tab: u64,
        epoch: u64,
        generation: u64,
        intent: marknexia_navigation::NavigationOutcome,
    },
    /// An external link was handed to the system, or the error message.
    ExternalOpened(Result<(), String>),
}

// Chrome actions are queued outside `AppState`, so queueing never needs a
// `RefCell` borrow and a busy borrow can never strand the queue.
thread_local! {
    static ACTIONS: RefCell<VecDeque<ChromeAction>> = const { RefCell::new(VecDeque::new()) };
    static ACTION_POSTED: Cell<bool> = const { Cell::new(false) };
    static ACTION_WINDOW: Cell<isize> = const { Cell::new(0) };
}

/// Queues `action` and posts `WM_CHROME_ACTION` once per batch.
fn queue_action(action: ChromeAction) {
    ACTIONS.with(|actions| actions.borrow_mut().push_back(action));
    let window = ACTION_WINDOW.with(Cell::get);
    if window != 0 && !ACTION_POSTED.with(Cell::get) {
        ACTION_POSTED.with(|posted| posted.set(true));
        // SAFETY: posts to this thread's own window; no pointers.
        let posted = unsafe {
            PostMessageW(
                Some(HWND(window as *mut c_void)),
                WM_CHROME_ACTION,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            ACTION_POSTED.with(|flag| flag.set(false));
        }
    }
}

fn next_action() -> Option<ChromeAction> {
    ACTIONS.with(|actions| actions.borrow_mut().pop_front())
}

/// How a worker thread reports back: the result channel, the shell window,
/// and a flag cleared when the window is destroyed.
#[derive(Clone)]
struct WorkerLink {
    window: isize,
    alive: Arc<AtomicBool>,
    sender: mpsc::Sender<WorkerResult>,
}

impl WorkerLink {
    fn deliver(&self, result: WorkerResult) {
        if !self.alive.load(Ordering::Acquire) || self.sender.send(result).is_err() {
            return;
        }
        let window = HWND(self.window as *mut c_void);
        let mut owner = 0;
        // SAFETY: plain window queries and a post without pointers. The
        // alive flag is cleared at WM_DESTROY; IsWindow and the owning
        // process guard against a recycled handle.
        unsafe {
            if !self.alive.load(Ordering::Acquire) || !IsWindow(Some(window)).as_bool() {
                return;
            }
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner != std::process::id() {
                return;
            }
            let _ = PostMessageW(Some(window), WM_CHROME_WORKER, WPARAM(0), LPARAM(0));
        }
    }

    /// Runs `work` on a named thread; `false` when the thread could not
    /// start.
    fn spawn(
        &self,
        name: &str,
        work: impl FnOnce() -> Option<WorkerResult> + Send + 'static,
    ) -> bool {
        let link = self.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                if let Some(result) = work() {
                    link.deliver(result);
                }
            })
            .is_ok()
    }
}

/// Chrome state inside the shell's `AppState`.
pub(super) struct ChromeState {
    link: WorkerLink,
    worker_results: mpsc::Receiver<WorkerResult>,
    pub(super) controls: Option<ChromeControls>,
    store: Option<SettingsStore>,
    /// The Rust-only file next to the settings: library folders and zoom.
    shell: Option<ShellStore>,
    /// The library folders, in display order; empty: the single-repository
    /// sidebar.
    library: Vec<library::LibrarySlot>,
    library_ids: u64,
    allow_remote_assets: bool,
    /// The "Render text diagrams" setting (TDG-8).
    render_text_diagrams: bool,
    /// The stored reading preferences (RP-2 to RP-6).
    reading: ReadingPreferences,
    mode: SidebarMode,
    sidebar_width: f64,
    dragging: bool,
    diagnostics: DiagnosticsBar,
    /// Whether the last layout had the diagnostics bar open.
    diagnostics_laid_out: bool,
    /// The last message announced to assistive technology.
    announced: Option<String>,
    outlines: BTreeMap<u64, (u64, Vec<OutlineEntry>)>,
    outline_generation: u64,
    shown_outline: Option<(u64, u64)>,
    locations: BTreeMap<u64, TabLocation>,
    /// Tabs whose first render of their path has not succeeded yet; the
    /// path joins the recent files only after it does.
    recent_pending: BTreeSet<u64>,
    reloading: BTreeSet<u64>,
    pending_scroll: BTreeSet<u64>,
    /// Tabs showing a followed link (or back / forward) whose render has not
    /// finished, with the location to restore if it fails.
    navigating: BTreeMap<u64, TabLocation>,
    /// Scroll offsets to restore once the tab's new document loaded.
    pending_top: BTreeMap<u64, u32>,
    /// The newest link resolution; older results are dropped.
    link_generation: u64,
    /// A search result that is opening in a new tab: its path and heading
    /// (FTS-8). `note_render` gives the new tab that location.
    search_open: Option<(PathBuf, String)>,
    /// Tabs opened from a search result whose first render has not
    /// finished: they scroll to the heading, not to the saved position.
    search_tabs: BTreeSet<u64>,
    repository_root: Option<PathBuf>,
    /// The saved root, restored after startup when no document was given.
    saved_root: Option<PathBuf>,
    detecting_root: bool,
    root_cancel: Option<Arc<AtomicBool>>,
    /// Shared with the filter worker, which reads it off the UI thread.
    tree: Arc<TreeArena>,
    tree_populated: BTreeSet<usize>,
    tree_dirty: bool,
    tree_generation: u64,
    /// The normalized filter box text the tree follows; empty: no filter.
    filter_query: String,
    filter_generation: u64,
    /// The tree reduced to `filter_query`, once the worker finished.
    filter_view: Option<FilterView>,
    /// The match count of a new filter result, for assistive technology.
    filter_announce: Option<String>,
    /// The path row of the active document, when it has one. The controls
    /// show it after the next `sync_ui`.
    breadcrumb: Option<Breadcrumb>,
    /// The generation of the tree shown in the control (item lParams).
    tree_shown: u32,
    tree_cancel: Option<Arc<AtomicBool>>,
    recent_dirty: bool,
    recent_generation: u64,
    recent_fill: bool,
    shown_recent: Vec<String>,
    fonts: Option<Fonts>,
    /// Dynamic MSAA/UIA annotations (accessible names and roles).
    names: Option<IAccPropServices>,
    /// The last layout was below the 720-DIP breakpoint (.NET
    /// `CompactWindow`); `None` before the first layout after `install`.
    pub(super) compact: Option<bool>,
}

impl ChromeState {
    pub(super) fn new() -> Self {
        let (sender, worker_results) = mpsc::channel();
        Self {
            link: WorkerLink {
                window: 0,
                alive: Arc::new(AtomicBool::new(true)),
                sender,
            },
            worker_results,
            controls: None,
            store: None,
            shell: None,
            library: Vec::new(),
            library_ids: 0,
            allow_remote_assets: false,
            render_text_diagrams: true,
            reading: ReadingPreferences::default(),
            mode: SidebarMode::Outline,
            sidebar_width: clamp_sidebar_width(f64::NAN),
            dragging: false,
            diagnostics: DiagnosticsBar::default(),
            diagnostics_laid_out: false,
            announced: None,
            outlines: BTreeMap::new(),
            outline_generation: 0,
            shown_outline: None,
            locations: BTreeMap::new(),
            recent_pending: BTreeSet::new(),
            reloading: BTreeSet::new(),
            pending_scroll: BTreeSet::new(),
            navigating: BTreeMap::new(),
            pending_top: BTreeMap::new(),
            link_generation: 0,
            search_open: None,
            search_tabs: BTreeSet::new(),
            repository_root: None,
            saved_root: None,
            detecting_root: false,
            root_cancel: None,
            tree: Arc::default(),
            tree_populated: BTreeSet::new(),
            tree_dirty: false,
            tree_generation: 0,
            filter_query: String::new(),
            filter_generation: 0,
            filter_view: None,
            filter_announce: None,
            breadcrumb: None,
            tree_shown: 0,
            tree_cancel: None,
            recent_dirty: true,
            recent_generation: 0,
            recent_fill: false,
            shown_recent: Vec::new(),
            fonts: None,
            names: None,
            compact: None,
        }
    }

    /// input: the open tab showing `path` (ordinal, case-insensitive), for
    /// .NET's "already open" check in every open path.
    pub(super) fn tab_for_path(&self, path: &Path) -> Option<u64> {
        self.locations
            .iter()
            // split: the right pane's document is not a tab.
            .filter(|(tab, _)| **tab != crate::split::PANE_TAB_ID)
            .find(|(_, location)| same_document_path(location.path(), path))
            .map(|(tab, _)| *tab)
    }

    /// The (icon, text) fonts for owner-drawn buttons and the (text,
    /// caption) fonts for the tab strip; `None` before `install`.
    pub(super) fn button_fonts(&self) -> Option<(HFONT, HFONT)> {
        self.fonts.as_ref().map(|fonts| (fonts.glyph, fonts.text))
    }

    /// The fonts the shell window's own paint uses for its GDI fallback
    /// (the find field glyph, the status bar zoom text).
    pub(super) fn paint_fonts(&self) -> PaintFonts {
        PaintFonts {
            glyph: self.fonts.as_ref().map(|fonts| fonts.glyph),
            caption: self.fonts.as_ref().map(|fonts| fonts.caption),
        }
    }

    pub(super) fn text_fonts(&self) -> Option<(HFONT, HFONT)> {
        self.fonts.as_ref().map(|fonts| (fonts.text, fonts.caption))
    }

    /// The GDI fonts of the sidebar rows' fallback paint.
    pub(super) fn row_fonts(&self) -> Option<sidebar::RowFonts> {
        self.fonts.as_ref().map(|fonts| sidebar::RowFonts {
            text: fonts.text,
            strong: fonts.strong,
            caption: fonts.caption,
            heading: fonts.heading,
            glyph: fonts.glyph,
        })
    }

    /// split: forgets everything about `tab` (the right pane closed).
    pub(super) fn forget_tab(&mut self, tab: u64) {
        self.locations.remove(&tab);
        self.outlines.remove(&tab);
        self.recent_pending.remove(&tab);
        self.reloading.remove(&tab);
        self.pending_scroll.remove(&tab);
        self.navigating.remove(&tab);
        self.pending_top.remove(&tab);
    }

    /// split: `tab` re-renders for a reload; its location is restored once
    /// the new document has loaded.
    pub(super) fn note_reloading(&mut self, tab: u64) {
        self.reloading.insert(tab);
    }

    /// editing: the document path that `tab` shows, if any.
    pub(super) fn tab_path(&self, tab: u64) -> Option<PathBuf> {
        self.locations
            .get(&tab)
            .map(|location| location.path().to_path_buf())
    }

    /// Whether `tab` shows a document (not a startup placeholder).
    pub(super) fn has_document(&self, tab: u64) -> bool {
        self.locations.contains_key(&tab)
    }

    /// The shell window, once `install` ran.
    pub(super) fn window(&self) -> Option<HWND> {
        (self.link.window != 0).then_some(HWND(self.link.window as *mut c_void))
    }

    /// The library folder or repository that may hold `document` (the link
    /// resolver's root): the render worker uses it as the document's asset
    /// root when it holds the document.
    pub(super) fn asset_root_hint(&self, document: &Path) -> Option<PathBuf> {
        self.link_root(document)
    }

    /// .NET `RenderContext.AllowRemoteAssets` for new renders.
    pub(super) fn allow_remote_assets(&self) -> bool {
        self.allow_remote_assets
    }

    /// `RenderContext::enable_text_diagrams` for new renders (TDG-8).
    pub(super) fn render_text_diagrams(&self) -> bool {
        self.render_text_diagrams
    }

    /// `RenderContext::reading` for new renders: the stored preferences,
    /// with reduced motion forced on while Windows animations are off
    /// (RP-6).
    pub(super) fn reading(&self) -> ReadingPreferences {
        self.reading.effective(super::animations_enabled())
    }

    /// Sidebar width and diagnostics state for `ShellLayout`. The compact
    /// layout uses the .NET `CompactWindow` pane length (240 DIPs).
    pub(super) fn layout_inputs(&self) -> (Dip, bool) {
        let width = if self.compact == Some(true) {
            Dip::COMPACT_SIDEBAR_WIDTH
        } else {
            Dip(sidebar_width_dip(self.sidebar_width))
        };
        (width, self.diagnostics.is_open())
    }

    /// Whether the breadcrumb row has a document to show (for
    /// `ShellLayoutRequest`).
    pub(super) fn breadcrumb_visible(&self) -> bool {
        self.breadcrumb.is_some()
    }

    /// The severity of the diagnostics message on show, for the card
    /// colours the shell window paints (spec 5.8).
    pub(super) fn diagnostic_severity(&self) -> Option<DiagnosticSeverity> {
        self.diagnostics.current().map(|message| message.severity)
    }

    /// Follows the filter box: `query` (already normalized) replaces the
    /// current one. An empty query brings the full tree back at once; any
    /// other starts a worker that reduces the tree off the UI thread.
    fn set_filter(&mut self, query: String) {
        if query == self.filter_query {
            return;
        }
        self.filter_query = query;
        self.filter_generation = self.filter_generation.wrapping_add(1);
        self.filter_view = None;
        if self.filter_query.is_empty() {
            self.show_full_tree();
        } else {
            self.start_filter();
        }
    }

    /// Fills the control with the unfiltered tree: the root and its
    /// children; deeper folders fill on expansion.
    fn show_full_tree(&mut self) {
        self.tree_populated.clear();
        if self.tree.root().is_some() {
            self.tree_populated.insert(0);
        }
        self.tree_dirty = true;
        self.post(ChromeAction::Sync);
    }

    /// Reduces the tree to `filter_query` on a worker. A tree still being
    /// scanned is filtered when it arrives.
    fn start_filter(&mut self) {
        if self.tree.root().is_none() {
            return;
        }
        let generation = self.filter_generation;
        let tree_generation = self.tree_generation;
        let tree = Arc::clone(&self.tree);
        let query = self.filter_query.clone();
        let started = self.link.spawn("marknexia-tree-filter", move || {
            let view = tree_filter::filter_tree(&tree, &query, tree_filter::MAX_MATCHES);
            Some(WorkerResult::Filtered {
                generation,
                tree_generation,
                view,
            })
        });
        if !started {
            // Without a worker the full tree comes back; say so.
            self.filter_query.clear();
            self.show_full_tree();
            self.diagnostic(FILTER_FAILED, DiagnosticSeverity::Warning);
        }
    }

    /// Records the document a render is for. The first render of a path in
    /// a tab is an open: once it succeeds, the path joins the recent files
    /// (`filter_render_outcome`); without a repository, the document's
    /// repository root is looked for off the UI thread. Data only; no
    /// control is touched, because `start_render` holds the state borrow.
    pub(super) fn note_render(&mut self, tab_id: u64, path: &Path) {
        if self
            .locations
            .get(&tab_id)
            .is_some_and(|location| same_document_path(location.path(), path))
        {
            return;
        }
        let fragment = self
            .search_open
            .take_if(|(target, _)| same_document_path(target, path))
            .map(|(_, fragment)| fragment);
        if fragment.is_some() {
            self.search_tabs.insert(tab_id);
        }
        self.locations.insert(
            tab_id,
            TabLocation::new(path.to_path_buf()).with_fragment(fragment.as_deref()),
        );
        self.recent_pending.insert(tab_id);
        if self.repository_root.is_none() && !self.detecting_root && !self.library_active() {
            self.spawn_root_detection(path.to_string_lossy().into_owned());
        }
        self.post(ChromeAction::Sync);
    }

    /// Stops repository work and worker notifications when the window
    /// closes (WM_DESTROY).
    pub(super) fn shutdown(&mut self) {
        self.link.alive.store(false, Ordering::Release);
        toolbar::clear_brand();
        // Annotations are cleared while the controls still exist; oleacc
        // keeps them per HWND otherwise.
        if let (Some(names), Some(controls)) = (self.names.take(), self.controls) {
            for window in all_windows(&controls) {
                // SAFETY: plain COM call on the UI thread; no callback into
                // the shell.
                let _ = unsafe {
                    names.ClearHwndProps(
                        window,
                        OBJID_CLIENT.0 as u32,
                        CHILDID_SELF,
                        &[
                            PROPID_ACC_NAME,
                            Name_Property_GUID,
                            IsControlElement_Property_GUID,
                            IsContentElement_Property_GUID,
                        ],
                    )
                };
            }
        }
        for cancel in [self.tree_cancel.take(), self.root_cancel.take()]
            .into_iter()
            .flatten()
        {
            cancel.store(true, Ordering::Release);
        }
        ACTION_WINDOW.with(|window| window.set(0));
    }

    fn post(&mut self, action: ChromeAction) {
        queue_action(action);
    }

    pub(super) fn diagnostic(&mut self, message: impl Into<String>, severity: DiagnosticSeverity) {
        self.diagnostics.show(message, severity);
        self.post(ChromeAction::Sync);
    }

    fn save(&mut self, change: impl FnOnce(&mut marknexia_core::settings::AppSettings)) {
        if let Some(error) = settings_bridge::update(self.store.as_mut(), change) {
            self.diagnostic(error, DiagnosticSeverity::Warning);
        }
    }

    fn add_recent(&mut self, path: &Path) {
        let text = path.to_string_lossy().into_owned();
        if let Some(error) = settings_bridge::add_recent_file(self.store.as_mut(), &text) {
            self.diagnostics.show(error, DiagnosticSeverity::Warning);
        }
        self.recent_dirty = true;
        self.post(ChromeAction::Sync);
    }

    /// .NET `DetectRepositoryRoot` for the first document without a
    /// repository. Cancelled when a repository is opened or the window
    /// closes; the result is then dropped.
    fn spawn_root_detection(&mut self, document: String) {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let started = self.link.spawn("marknexia-repository-root", move || {
            // `detect_repository_root` gates the path before any access.
            // Errors (other than access denied) mean no root.
            let root = detect_repository_root(&document).ok().flatten();
            (!worker_cancel.load(Ordering::Acquire)).then_some(WorkerResult::DetectedRoot(root))
        });
        self.detecting_root = started;
        self.root_cancel = started.then_some(cancel);
    }

    fn cancel_root_detection(&mut self) {
        if let Some(cancel) = self.root_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.detecting_root = false;
    }

    /// Starts a repository scan (.NET `RefreshRepositoryFilesAsync`): any
    /// earlier scan is cancelled and its result discarded.
    fn start_tree(&mut self, root: &Path) {
        if let Some(cancel) = self.tree_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.tree_generation = self.tree_generation.wrapping_add(1);
        let generation = self.tree_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.tree_cancel = Some(Arc::clone(&cancel));
        let root = root.to_string_lossy().into_owned();
        // `build_repository_tree` gates the root before any access.
        let started = self.link.spawn("marknexia-repository", move || {
            let result = build_repository_tree(&root, &ScanLimits::default(), &|| {
                cancel.load(Ordering::Acquire)
            })
            .map(TreeArena::from_tree);
            Some(WorkerResult::Tree { generation, result })
        });
        if !started {
            self.diagnostic(REPOSITORY_LOAD_FAILED, DiagnosticSeverity::Warning);
        }
    }

    /// Makes `arena` the sidebar tree (the caller bumped `tree_generation`).
    /// With a filter the new tree shows once it is filtered.
    fn install_tree(&mut self, arena: TreeArena) {
        self.tree = Arc::new(arena);
        self.tree_populated.clear();
        self.tree_populated.insert(0);
        self.filter_view = None;
        if self.filter_query.is_empty() {
            self.tree_dirty = true;
        } else {
            // Until then the items in the control belong to the old tree:
            // none matches the shown generation.
            self.tree_shown = 0;
            self.filter_generation = self.filter_generation.wrapping_add(1);
            self.start_filter();
        }
        self.post(ChromeAction::Sync);
    }

    /// Lists the recent files that pass the document path gate and exist,
    /// off the UI thread (.NET `RefreshRecentFiles`).
    fn start_recent_listing(&mut self) {
        self.recent_dirty = false;
        self.recent_generation = self.recent_generation.wrapping_add(1);
        let generation = self.recent_generation;
        let recent = settings_bridge::current(self.store.as_ref()).recent_files;
        self.link.spawn("marknexia-recent-files", move || {
            let settings = marknexia_core::settings::AppSettings {
                recent_files: recent,
                ..Default::default()
            };
            let visible = settings
                .visible_recent_files(|path| {
                    check_document_path(path).is_ok() && Path::new(path).is_file()
                })
                .into_iter()
                .map(str::to_owned)
                .collect();
            Some(WorkerResult::Recent {
                generation,
                visible,
            })
        });
    }

    /// runtime: every tab's document path, to render again once WebView2
    /// is installed.
    pub(super) fn document_tabs(&self) -> Vec<(u64, PathBuf)> {
        self.locations
            .iter()
            .map(|(tab, location)| (*tab, location.path().to_path_buf()))
            .collect()
    }

    fn active_location(&self, active: Option<u64>) -> Option<&TabLocation> {
        active.and_then(|tab| self.locations.get(&tab))
    }
}

// ---------------------------------------------------------------------------
// Small Win32 helpers shared by the chrome modules.
// ---------------------------------------------------------------------------

pub(super) fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> LRESULT {
    // SAFETY: synchronous message to a control on this thread. Callers hold
    // no AppState borrow; pointer arguments point to live locals.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }
}

pub(super) fn dip(value: u32, dpi: u32) -> u32 {
    Dip(value).to_pixels(dpi)
}

pub(super) fn set_bounds(window: HWND, rect: PixelRect) {
    move_child(window, rect);
}

pub(super) fn show(window: HWND, visible: bool) {
    // SAFETY: shows or hides a child window of this thread.
    let _ = unsafe { ShowWindow(window, if visible { SW_SHOWNA } else { SW_HIDE }) };
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_text(window: HWND, text: &str) {
    let text = wide(text);
    // SAFETY: NUL-terminated buffer that outlives the call; no borrow held.
    let _ = unsafe { SetWindowTextW(window, PCWSTR::from_raw(text.as_ptr())) };
}

fn key_down(key: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    let state = unsafe { GetKeyState(i32::from(key)) };
    state < 0
}

/// Whether a non-modifier key is down: a list selection that changed
/// meanwhile came from the keyboard (arrows, paging, type-ahead), not from
/// a click. Mouse buttons and Shift, Ctrl and Alt are ignored.
fn keyboard_input_active() -> bool {
    (0x08_u16..=0xFE).any(|key| !matches!(key, 0x10..=0x12 | 0xA0..=0xA5) && key_down(key))
}

fn state_of(hwnd: HWND) -> Option<Rc<RefCell<AppState>>> {
    // SAFETY: `hwnd` is this thread's shell window; the helper returns a
    // scoped strong reference and no borrow.
    unsafe { app_state_handle(hwnd) }
}

fn to_stored(theme: ThemePreference) -> StoredTheme {
    match theme {
        ThemePreference::System => StoredTheme::System,
        ThemePreference::Light => StoredTheme::Light,
        ThemePreference::Dark => StoredTheme::Dark,
        ThemePreference::Sepia => StoredTheme::Sepia,
        ThemePreference::Dusk => StoredTheme::Dusk,
    }
}

fn from_stored(theme: StoredTheme) -> ThemePreference {
    match theme {
        StoredTheme::System => ThemePreference::System,
        StoredTheme::Light => ThemePreference::Light,
        StoredTheme::Dark => ThemePreference::Dark,
        StoredTheme::Sepia => ThemePreference::Sepia,
        StoredTheme::Dusk => ThemePreference::Dusk,
    }
}

fn theme_index(theme: ThemePreference) -> usize {
    theme.index()
}

fn post_action(_hwnd: HWND, action: ChromeAction) {
    queue_action(action);
}

// ---------------------------------------------------------------------------
// Hooks called from window.rs.
// ---------------------------------------------------------------------------

/// Creates the chrome controls and the menu bar and applies the saved
/// settings (.NET `MainWindow` constructor: `ApplySavedTheme`, pane state,
/// sidebar mode, remote assets). Runs before startup documents render, so
/// they use the saved theme and remote-image policy.
pub(super) fn install(
    hwnd: HWND,
    instance: HINSTANCE,
    state: &Rc<RefCell<AppState>>,
) -> Result<(), WindowError> {
    sidebar::register_splitter(instance)?;
    let toolbar = toolbar::create(hwnd, instance)?;
    let sidebar_controls = sidebar::create(hwnd, instance)?;
    let breadcrumb_controls = crumbs::create(hwnd, instance)?;
    let diagnostics_controls = diagnostics::create(hwnd, instance)?;
    let menu = toolbar::create_menu(hwnd, updater::menu_enabled());
    // .NET `ToolTipService.ToolTip` texts; a missing tooltip window only
    // loses the tooltips.
    let tooltip = toolbar::create_tooltips(
        hwnd,
        instance,
        &toolbar,
        &[
            (sidebar_controls.splitter, "Drag to resize sidebar"),
            (sidebar_controls.copy_anchor, "Copy anchor"),
            (sidebar_controls.reveal, "Reveal in File Explorer"),
            (breadcrumb_controls.favorite, crumbs::FAVORITE_TIP),
            (breadcrumb_controls.side_by_side, crumbs::SIDE_BY_SIDE_TIP),
        ],
    );
    let (store, notice) = match settings_bridge::open() {
        Some((store, notice)) => (Some(store), notice),
        None => (None, None),
    };
    let settings = settings_bridge::current(store.as_ref());
    // frame: with `UseIntegratedFrame` on a build that can show Mica, the
    // tab strip becomes a DirectComposition window (phase 6c, UI-46),
    // before anything else holds its handle.
    super::adopt_composited_tab_strip(hwnd, instance, state, settings.use_integrated_frame);
    // D-4: the new-tab button's tooltip is a rectangle of the (final) tab
    // strip.
    if let Some(strip) = state
        .try_borrow()
        .ok()
        .and_then(|state| state.controls)
        .map(|controls| controls.tabs)
    {
        toolbar::add_new_tab_tool(strip);
    }
    // The library and the interface zoom (Rust edition only): the zoom is
    // known before the first fonts and layout.
    let shell_notice = state
        .borrow_mut()
        .chrome
        .open_shell_store(store.as_ref().map(SettingsStore::path));
    let (portable, shell, dpi) = {
        let mut state = state.borrow_mut();
        state.dpi = crate::zoom::chrome_dpi(state.window_dpi);
        (Rc::clone(&state.portable), state.controls, state.dpi)
    };
    {
        let mut app = portable.borrow_mut();
        app.set_theme(from_stored(settings.theme));
        app.set_sidebar_visible(settings.is_sidebar_open);
    }
    let mode = SidebarMode::from_setting(settings.sidebar_mode);
    // The menu strip (UI-36): created hidden; `apply_mode` below and on
    // every theme change shows it in place of the menu bar when the
    // temporary setting is on, outside high contrast.
    let theme_now = state.borrow().theme;
    menu_strip::register(instance)?;
    // The integrated frame (UI-39) implies the strip: with its setting on
    // (Windows 11), the strip is the menu whenever high contrast is off.
    menu_strip::create(
        hwnd,
        instance,
        menu,
        settings.use_menu_strip || caption::possible(settings.use_integrated_frame),
        theme_now,
        dpi,
    )?;
    let fonts = Fonts::new(dpi);
    let controls = ChromeControls {
        toolbar,
        sidebar: sidebar_controls,
        breadcrumb: breadcrumb_controls,
        diagnostics: diagnostics_controls,
        menu,
        tooltip,
    };
    let wordmark = controls.toolbar.brand_name;
    if let Some(shell) = shell {
        apply_fonts(&controls, shell, None, fonts.handles());
        order_controls(&controls, shell, false);
        sidebar::select_mode(shell.sidebar, mode);
        // Pointer hover for the owner-drawn buttons and lists, and the flat
        // pivot of the view selector.
        for button in [
            shell.command,
            controls.sidebar.copy_anchor,
            controls.sidebar.reveal,
            controls.diagnostics.close,
        ]
        .into_iter()
        .chain(controls.breadcrumb.crumbs)
        .chain([
            controls.breadcrumb.favorite,
            controls.breadcrumb.side_by_side,
        ]) {
            style::track_hover(button, style::HoverKind::Button);
        }
        for list in [controls.sidebar.outline, controls.sidebar.recent] {
            style::track_hover(list, style::HoverKind::List);
        }
        sidebar::flatten_selector(shell.sidebar);
    }
    {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        chrome.link.window = hwnd.0 as isize;
        ACTION_WINDOW.with(|window| window.set(hwnd.0 as isize));
        chrome.allow_remote_assets = settings.allow_remote_assets;
        chrome.render_text_diagrams = settings.render_text_diagrams;
        chrome.reading = settings.reading;
        chrome.mode = mode;
        chrome.sidebar_width = clamp_sidebar_width(settings.sidebar_width);
        // Restored in `after_startup`; until then a startup document may
        // set the root from its own repository, as in .NET.
        chrome.saved_root = settings.repository_root.as_ref().map(PathBuf::from);
        chrome.store = store;
        chrome.fonts = Some(fonts);
        chrome.controls = Some(controls);
        if let Some(notice) = notice {
            chrome
                .diagnostics
                .show(notice.to_string(), DiagnosticSeverity::Warning);
        }
        if let Some(notice) = shell_notice {
            chrome
                .diagnostics
                .show(notice.to_string(), DiagnosticSeverity::Warning);
        }
    }
    // No borrow is held: `SetMenu` resizes the client area at once.
    let _ = menu_strip::apply_mode(theme_now);
    // The frame last, once the menu bar is gone (UI-39): the frame change
    // lays the window out again; the tabs then lead the tab order.
    caption::install(
        hwnd,
        settings.use_integrated_frame,
        theme_now == EffectiveTheme::HighContrast,
        wordmark,
    );
    if caption::integrated() {
        reorder_controls(hwnd);
    }
    // Optional editing (EDIT-1): its File menu items exist only while the
    // setting is on.
    super::editing::install(hwnd, settings.enable_editing);
    Ok(())
}

/// Restores the tab order for the frame now in use: in the integrated
/// frame the document tabs come first (they are in the title band, above
/// the command bar); in the classic frame they follow the command bar.
pub(super) fn reorder_controls(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let shell = state.try_borrow().ok().and_then(|state| state.controls);
    if let Some(shell) = shell {
        with_controls(&state, |controls| {
            order_controls(controls, shell, caption::integrated());
        });
    }
}

/// After startup documents were queued: without them, restore the saved
/// repository (.NET `RestoreSavedRepositoryRootAsync`); then show state.
pub(super) fn after_startup(hwnd: HWND, state: &Rc<RefCell<AppState>>, document_mode: bool) {
    annotate_controls(state);
    if let Ok(state) = state.try_borrow() {
        super::anim::set_allowed(super::anim::motion_allowed(
            super::animations_enabled(),
            state.chrome.reading().reduce_motion,
        ));
    }
    // The find bar exists now (`input::initialize` runs after `install`).
    let fonts = state
        .try_borrow()
        .ok()
        .and_then(|state| state.chrome.fonts.as_ref().map(Fonts::handles));
    if let (Some(find), Some(fonts)) = (super::input::find_windows(state), fonts) {
        send(find.label, WM_SETFONT, fonts.text.0 as usize, 1);
        send(find.count, WM_SETFONT, fonts.caption.0 as usize, 1);
        for button in [find.previous, find.next, find.close] {
            style::track_hover(button, style::HoverKind::Button);
        }
    }
    {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        // The library replaces the single repository: its folders scan now.
        chrome.start_library_scans();
        // With a startup document .NET resolves the root from that document
        // instead (see `note_render`).
        let saved_root = if chrome.library_active() {
            chrome.saved_root.take();
            None
        } else {
            chrome.saved_root.take()
        };
        if let (false, Some(root)) = (document_mode, saved_root) {
            if GatedPath::new(&root.to_string_lossy()).is_ok() {
                // The existence check can block on an offline share.
                let started = chrome.link.spawn("marknexia-repository-restore", move || {
                    let exists = root.is_dir();
                    Some(WorkerResult::RootChecked { root, exists })
                });
                if !started {
                    chrome.diagnostic(REPOSITORY_LOAD_FAILED, DiagnosticSeverity::Warning);
                }
            } else {
                chrome.save(|settings| settings.repository_root = None);
            }
        }
    }
    sync_ui(hwnd);
}

/// The chrome's window messages; `None` leaves the message to window.rs.
pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if let Some(result) = links::handle_message(hwnd, message, wparam, lparam) {
        return Some(result);
    }
    match message {
        WM_COMMAND => on_command(hwnd, wparam, lparam),
        WM_NOTIFY => on_notify(hwnd, lparam),
        // SAFETY: for WM_DRAWITEM, lParam points to a DRAWITEMSTRUCT that is
        // valid for the duration of this message.
        WM_DRAWITEM => unsafe { (lparam.0 as *const DRAWITEMSTRUCT).as_ref() }
            .and_then(|item| on_draw_item(hwnd, item)),
        // SAFETY: for WM_MEASUREITEM, lParam points to a MEASUREITEMSTRUCT
        // that is valid and writable for the duration of this message.
        WM_MEASUREITEM => unsafe { (lparam.0 as *mut MEASUREITEMSTRUCT).as_mut() }
            .is_some_and(|item| measure_theme(hwnd, item) || menu_theme::measure(hwnd, item))
            .then_some(LRESULT(1)),
        WM_MENUCHAR => menu_theme::menu_char(menu_handle(hwnd), wparam, lparam),
        // The menu strip follows the selection for Left and Right across
        // its popups. Not consumed.
        WM_MENUSELECT => {
            menu_strip::note_menu_select(wparam, lparam);
            None
        }
        // File > Library folders: gray out what does not apply. Not
        // consumed; the window procedure carries on.
        WM_INITMENUPOPUP => {
            library::update_menu(hwnd, HMENU(wparam.0 as *mut c_void));
            None
        }
        // The tree's context menu (right click, Shift+F10, the menu key).
        WM_CONTEXTMENU if tree_window(hwnd) == Some(HWND(wparam.0 as *mut c_void)) => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            let point = (lparam.0 != -1 && !(x == -1 && y == -1)).then_some((x, y));
            queue_action(ChromeAction::TreeMenu(point));
            Some(LRESULT(0))
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLOREDIT => {
            control_color(hwnd, message, HDC(wparam.0 as *mut c_void), lparam)
        }
        // The brand symbol and the command-bar dividers (no child windows);
        // reads the theme only when the state is free.
        WM_PAINT => {
            let theme =
                state_of(hwnd).and_then(|state| state.try_borrow().ok().map(|state| state.theme));
            toolbar::paint_brand(hwnd, theme);
            Some(LRESULT(0))
        }
        // Dispatched by a nested pump while an outer frame holds the state:
        // run from the message loop instead (input's deferred work).
        WM_CHROME_ACTION | WM_CHROME_WORKER
            if state_of(hwnd).is_some_and(|state| !super::shell_free(&state)) =>
        {
            super::input::defer_chrome(message == WM_CHROME_WORKER);
            Some(LRESULT(0))
        }
        WM_CHROME_ACTION => {
            run_actions(hwnd);
            Some(LRESULT(0))
        }
        WM_CHROME_WORKER => {
            apply_worker_results(hwnd);
            Some(LRESULT(0))
        }
        // The filter box paused: filter the tree. A busy state leaves the
        // timer running, so it fires again.
        WM_TIMER if wparam.0 == FILTER_TIMER => {
            if apply_filter_now(hwnd) {
                // SAFETY: stops this thread's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), FILTER_TIMER) };
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// The tree control, read from the window (no borrow kept).
fn tree_window(hwnd: HWND) -> Option<HWND> {
    filter_controls(hwnd).map(|(_, tree)| tree)
}

/// The text of a control of this thread.
pub(super) fn window_text(window: HWND) -> String {
    // SAFETY: plain queries of a control of this thread; the buffer is
    // writable and one unit longer than the text.
    unsafe {
        let length = usize::try_from(GetWindowTextLengthW(window)).unwrap_or(0);
        let mut buffer = vec![0_u16; length + 1];
        let copied = usize::try_from(GetWindowTextW(window, &mut buffer)).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..copied.min(length)])
    }
}

/// The filter box and the tree, copied out of the state.
fn filter_controls(hwnd: HWND) -> Option<(HWND, HWND)> {
    let state = state_of(hwnd)?;
    let state = state.try_borrow().ok()?;
    state
        .chrome
        .controls
        .map(|controls| (controls.sidebar.filter, controls.sidebar.tree))
}

/// Applies the filter box text to the tree. `false` when the state was
/// busy and nothing was applied.
fn apply_filter_now(hwnd: HWND) -> bool {
    let Some((edit, _)) = filter_controls(hwnd) else {
        return true;
    };
    let query = tree_filter::normalize_query(&window_text(edit));
    let Some(state) = state_of(hwnd) else {
        return true;
    };
    let Ok(mut state) = state.try_borrow_mut() else {
        return false;
    };
    state.chrome.set_filter(query);
    true
}

/// Keys in the filter box, tried before the shell's own key routing:
/// Escape clears the text (and does not close the find bar), Enter and the
/// Down arrow filter at once and move to the tree. An empty box leaves
/// Escape to the shell.
pub(super) fn translate_filter_key(hwnd: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let key = msg.wParam.0 as u16;
    if ![VK_ESCAPE.0, VK_RETURN.0, VK_DOWN.0].contains(&key) {
        return false;
    }
    let Some((edit, tree)) = filter_controls(hwnd) else {
        return false;
    };
    if msg.hwnd != edit || key_down(VK_CONTROL.0) || key_down(VK_MENU.0) || key_down(VK_SHIFT.0) {
        return false;
    }
    if key == VK_ESCAPE.0 {
        if window_text(edit).is_empty() {
            return false;
        }
        set_text(edit, "");
        let _ = apply_filter_now(hwnd);
        return true;
    }
    let _ = apply_filter_now(hwnd);
    // SAFETY: focus change among this window's own children.
    unsafe {
        let _ = SetFocus(Some(tree));
    }
    true
}

/// The shell's menu bar, read from the window (no state borrow).
fn menu_handle(hwnd: HWND) -> Option<HMENU> {
    // SAFETY: plain query of this thread's window.
    let menu = unsafe { windows::Win32::UI::WindowsAndMessaging::GetMenu(hwnd) };
    (!menu.is_invalid()).then_some(menu)
}

/// Keyboard handling from the message loop, before dispatch: the .NET
/// accelerators, Tab traversal between chrome controls, and Enter/Space on
/// the outline and recent lists. Runs with no borrow held.
pub(super) fn translate_message(hwnd: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    // SAFETY: plain window relationship query.
    if msg.hwnd != hwnd && !unsafe { IsChild(hwnd, msg.hwnd) }.as_bool() {
        return false;
    }
    let key = msg.wParam.0 as u16;
    let ctrl = key_down(VK_CONTROL.0);
    let shift = key_down(VK_SHIFT.0);
    let alt = msg.message == WM_SYSKEYDOWN || key_down(VK_MENU.0);
    if let Some(command) = route_chrome_key(key, ctrl, shift, alt) {
        run_command(hwnd, command);
        return true;
    }
    // The library folders: Delete removes the folder of the selected row,
    // Alt+Up and Alt+Down move it. Only in the tree.
    if !ctrl
        && !shift
        && tree_window(hwnd) == Some(msg.hwnd)
        && state_of(hwnd).is_some_and(|state| {
            state
                .try_borrow()
                .is_ok_and(|state| state.chrome.library_active())
        })
    {
        let library = match (key, alt) {
            (0x2E, false) => Some(ChromeCommand::RemoveLibraryFolder),
            (0x26, true) => Some(ChromeCommand::MoveLibraryFolderUp),
            (0x28, true) => Some(ChromeCommand::MoveLibraryFolderDown),
            _ => None,
        };
        if let Some(command) = library {
            run_command(hwnd, command);
            return true;
        }
    }
    if msg.message != WM_KEYDOWN || ctrl || alt {
        return false;
    }
    if key == VK_TAB.0 {
        return move_focus(hwnd, shift);
    }
    // D-4: Enter or Space on the focused new-tab button opens a file in a
    // new tab, as Ctrl+T.
    if (key == VK_RETURN.0 || key == VK_SPACE.0)
        && crate::accessibility::native::new_tab_focused()
        && super::input::tab_strip_window() == Some(msg.hwnd)
    {
        super::input::open_in_new_tab(hwnd);
        return true;
    }
    if key == VK_RETURN.0 {
        // Space presses a breadcrumb button natively; Enter does the same.
        // SAFETY: reads this thread's focus window and its control id.
        let focused = unsafe { GetFocus() };
        let id = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(focused) }
            .ok()
            .filter(|parent| *parent == hwnd)
            .and_then(|_| {
                usize::try_from(unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(focused)
                })
                .ok()
            });
        // D-5: Enter presses a header toggle as Space does.
        if id.is_some_and(crumbs::is_toggle) {
            /// `BM_CLICK`.
            const BM_CLICK: u32 = 0x00F5;
            send(focused, BM_CLICK, 0, 0);
            return true;
        }
        let slot = id.and_then(crumbs::crumb_slot);
        if let Some(slot) = slot {
            run_action(hwnd, ChromeAction::RevealCrumb(slot));
            return true;
        }
    }
    if key == VK_RETURN.0 || key == VK_SPACE.0 {
        let lists = state_of(hwnd).and_then(|state| {
            state.try_borrow().ok().and_then(|state| {
                state
                    .chrome
                    .controls
                    .as_ref()
                    .map(|c| (c.sidebar.outline, c.sidebar.recent))
            })
        });
        // SAFETY: reads this thread's focus window.
        let focus = unsafe { GetFocus() };
        if let Some((outline, recent)) = lists {
            if focus == outline {
                if let Some(index) = sidebar::list_selection(outline) {
                    run_action(hwnd, ChromeAction::OutlineJump(index));
                }
                return true;
            }
            if focus == recent {
                if let Some(index) = sidebar::list_selection(recent) {
                    run_action(hwnd, ChromeAction::OpenRecent(index));
                }
                return true;
            }
        }
    }
    false
}

/// A shell accelerator pressed inside the document that `route_key` did
/// not handle.
pub(super) fn route_accelerator(hwnd: HWND, chord: ShellAccelerator) {
    // F10 from the document: the menu strip's menu mode, or the native
    // menu bar's (what the default window procedure does for F10).
    if menu_strip::chord(chord.virtual_key, chord.ctrl, chord.shift, chord.alt)
        == Some(menu_strip::Chord::MenuMode)
    {
        if !menu_strip::enter_menu_mode() {
            const SC_KEYMENU: usize = 0xF100;
            // SAFETY: posts to this thread's own window.
            let _ = unsafe {
                windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(hwnd),
                    windows::Win32::UI::WindowsAndMessaging::WM_SYSCOMMAND,
                    WPARAM(SC_KEYMENU),
                    LPARAM(0),
                )
            };
        }
        return;
    }
    // Optional editing (EDIT-6): Ctrl+E, Ctrl+S, Ctrl+N and F2 from the
    // document, only while editing is on.
    if super::editing::route_chord(hwnd, chord.virtual_key, chord.ctrl, chord.shift, chord.alt) {
        return;
    }
    if let Some(command) = route_chrome_key(chord.virtual_key, chord.ctrl, chord.shift, chord.alt) {
        run_command(hwnd, command);
    }
}

/// Selection or tab set changed: refresh the outline and history buttons.
pub(super) fn tabs_changed(_state: &Rc<RefCell<AppState>>) {
    // The action queue lives outside the state: this never borrows it, so
    // a refresh from a reentrant path is not lost.
    queue_action(ChromeAction::Sync);
}

/// Applies a render result's chrome effects before window.rs hosts it.
/// Returns `None` when the result must not replace the tab's document: a
/// failed reload keeps the previous document, as .NET `Reload_Click` does.
pub(super) fn filter_render_outcome(
    state: &Rc<RefCell<AppState>>,
    tab_id: u64,
    result: Result<marknexia_webview::policy::HostDocument, OpenError>,
    outline: Vec<OutlineEntry>,
) -> Option<Result<marknexia_webview::policy::HostDocument, OpenError>> {
    let mut state = state.borrow_mut();
    let chrome = &mut state.chrome;
    let reloading = chrome.reloading.remove(&tab_id);
    let navigated = chrome.navigating.remove(&tab_id);
    match &result {
        Ok(_) => {
            chrome.outline_generation = chrome.outline_generation.wrapping_add(1);
            chrome
                .outlines
                .insert(tab_id, (chrome.outline_generation, outline));
            let from_search = chrome.search_tabs.remove(&tab_id);
            if reloading || navigated.is_some() || from_search {
                // .NET `PendingScroll`: restore the location after the load.
                // A search result scrolls to its heading (FTS-8).
                chrome.pending_scroll.insert(tab_id);
            }
            if navigated.is_some() {
                // .NET `OpenDocumentInTabCoreAsync`: the document joins the
                // recent files, and sets the repository when none is open.
                if let Some(path) = chrome
                    .locations
                    .get(&tab_id)
                    .map(|location| location.path().to_path_buf())
                {
                    chrome.add_recent(&path);
                    if chrome.repository_root.is_none() && !chrome.detecting_root {
                        chrome.spawn_root_detection(path.to_string_lossy().into_owned());
                    }
                    // reading: a followed link is opened, never resumed.
                    super::reading_state::document_shown(tab_id, &path, false);
                }
            }
            if chrome.recent_pending.remove(&tab_id)
                && let Some(path) = chrome
                    .locations
                    .get(&tab_id)
                    .map(|location| location.path().to_path_buf())
            {
                chrome.add_recent(&path);
                // reading: an opened document resumes where it was left,
                // unless a search result opened it at a heading.
                super::reading_state::document_shown(tab_id, &path, !from_search);
            }
            chrome.post(ChromeAction::Sync);
            Some(result)
        }
        Err(error) if navigated.is_some() => {
            // .NET `ReplaceActiveDocumentAsync` restores the tab's previous
            // document and reports "Unable to open document".
            if let Some(previous) = navigated {
                chrome.locations.insert(tab_id, previous);
            }
            chrome.pending_top.remove(&tab_id);
            chrome.post(ChromeAction::TabTitle(tab_id));
            chrome.diagnostic(
                format!("Unable to open document: {error}"),
                DiagnosticSeverity::Error,
            );
            None
        }
        Err(error) if reloading => {
            chrome.diagnostic(
                format!("Unable to reload document: {error}"),
                DiagnosticSeverity::Error,
            );
            None
        }
        Err(error) => {
            chrome.recent_pending.remove(&tab_id);
            chrome.search_tabs.remove(&tab_id);
            chrome.outlines.remove(&tab_id);
            chrome.diagnostic(
                format!("Unable to open document: {error}"),
                DiagnosticSeverity::Error,
            );
            Some(result)
        }
    }
}

/// Scrolls reloaded documents to their stored location once they loaded.
pub(super) fn after_poll(state: &Rc<RefCell<AppState>>) {
    // Links followed without the link adapter (LNK-7).
    if let Some(session) = take_session(state) {
        let requests = session.drain_navigation_requests();
        restore_session(state, session);
        if !requests.is_empty()
            && let Some(hwnd) = state
                .try_borrow()
                .ok()
                .and_then(|state| state.chrome.window())
        {
            links::navigation_requests(hwnd, requests);
        }
    }
    let pending: Vec<(u64, Option<String>, u32)> = {
        let Ok(state) = state.try_borrow() else {
            return;
        };
        if state.chrome.pending_scroll.is_empty() {
            return;
        }
        state
            .chrome
            .pending_scroll
            .iter()
            .map(|tab| {
                (
                    *tab,
                    state
                        .chrome
                        .locations
                        .get(tab)
                        .and_then(|location| location.fragment().map(str::to_owned)),
                    state.chrome.pending_top.get(tab).copied().unwrap_or(0),
                )
            })
            .collect()
    };
    let Some(session) = take_session(state) else {
        return;
    };
    let mut done = Vec::new();
    for (tab, fragment, top) in pending {
        match session.host(tab) {
            Some(host) if host.document_loaded() => {
                links::timing_loaded(tab);
                // .NET `ApplyPendingLocationAsync`; back and forward restore
                // the scroll offset instead (LNK-3).
                if top > 0 {
                    let _ = host.scroll_to_offset(top);
                } else if fragment.is_some() {
                    let _ = host.scroll_to_anchor(fragment.as_deref());
                }
                done.push(tab);
            }
            Some(_) => {}
            // The controller is being created for the tab's document.
            None if session.has_document(tab) => {}
            // The tab closed or lost its controller.
            None => done.push(tab),
        }
    }
    restore_session(state, session);
    let mut state = state.borrow_mut();
    for tab in done {
        state.chrome.pending_scroll.remove(&tab);
        state.chrome.pending_top.remove(&tab);
    }
}

/// `reflow`, before the layout: applies the .NET `WideWindow` and
/// `CompactWindow` visual states for a client `width` at `dpi`. Crossing
/// the 720-DIP breakpoint closes the pane (compact) or opens it (wide),
/// without saving `IsSidebarOpen`. The caller checked `is_free`.
pub(super) fn update_compact(state: &Rc<RefCell<AppState>>, width: u32, dpi: u32) {
    let Ok(mut app) = state.try_borrow_mut() else {
        return;
    };
    // Before `install` the saved pane state is not applied yet.
    if app.chrome.controls.is_none() || width == 0 {
        return;
    }
    let compact = crate::layout::is_compact(width, dpi);
    let previous = app.chrome.compact;
    let Some(visible) = compact_transition(previous, compact) else {
        app.chrome.compact = Some(compact);
        return;
    };
    // The state is recorded only once the pane follows it; otherwise the
    // next layout retries the transition.
    let portable = Rc::clone(&app.portable);
    if let Ok(mut portable) = portable.try_borrow_mut() {
        portable.set_sidebar_visible(visible);
        app.chrome.compact = Some(compact);
    }
}

/// Positions the chrome controls after window.rs placed the shell controls.
pub(super) fn layout_children(hwnd: HWND, layout: &ShellLayout) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let (shell, dpi, mode, diagnostics_open, refont, compact, theme) = {
        let Ok(state) = state.try_borrow() else {
            return;
        };
        let refont = state
            .chrome
            .fonts
            .as_ref()
            .is_none_or(|fonts| fonts.dpi != state.dpi);
        (
            state.controls,
            state.dpi,
            state.chrome.mode,
            state.chrome.diagnostics.is_open(),
            refont,
            state.chrome.compact == Some(true),
            state.theme,
        )
    };
    let Some(shell) = shell else {
        return;
    };
    let find = super::input::find_windows(&state);
    if refont {
        let fonts = Fonts::new(dpi);
        let selected = fonts.handles();
        // The new fonts are installed before the old ones are deleted.
        let previous = {
            let mut state = state.borrow_mut();
            state.chrome.fonts.replace(fonts)
        };
        with_controls(&state, |controls| {
            apply_fonts(controls, shell, find, selected);
            // The menu font follows the DPI too.
            if let Some(menu) = controls.menu {
                menu_theme::apply(hwnd, menu, theme, dpi);
            }
        });
        drop(previous);
    }
    // The path row model and its font, copied out of the state.
    let breadcrumb = state.try_borrow().ok().and_then(|state| {
        state.chrome.fonts.as_ref().map(|fonts| {
            (
                state.chrome.breadcrumb.clone().unwrap_or_default(),
                (fonts.text, fonts.strong),
            )
        })
    });
    with_controls(&state, |controls| {
        toolbar::layout(
            controls,
            shell.command,
            layout.command_bar,
            dpi,
            compact,
            (layout.title_band.height > 0).then_some(layout.title_brand),
        );
        sidebar::layout(
            shell.sidebar,
            &controls.sidebar,
            layout.sidebar,
            layout.splitter,
            mode,
            dpi,
        );
        // The compact pane has the fixed .NET length: no resize handle.
        if compact {
            show(controls.sidebar.splitter, false);
        }
        // SAFETY: repaint requests for children of this thread; the Open
        // and Folder faces follow the compact state.
        unsafe {
            let _ = InvalidateRect(Some(shell.command), None, true);
            let _ = InvalidateRect(Some(controls.toolbar.folder), None, true);
        }
        if let Some((model, fonts)) = &breadcrumb {
            crumbs::layout(
                hwnd,
                &controls.breadcrumb,
                model,
                layout.breadcrumb,
                *fonts,
                dpi,
            );
        }
        diagnostics::layout(&controls.diagnostics, layout.diagnostics, dpi);
        let open = diagnostics_open && layout.diagnostics.height > 0;
        show(controls.diagnostics.icon, open);
        show(controls.diagnostics.text, open);
        show(controls.diagnostics.close, open);
    });
    if let Ok(mut state) = state.try_borrow_mut() {
        state.chrome.diagnostics_laid_out = diagnostics_open;
    }
}

/// Theme-dependent control styles (dark variants in the dark theme, system
/// defaults otherwise, so high contrast uses system colors).
pub(super) fn theme_changed(state: &Rc<RefCell<AppState>>) {
    let (theme, dpi, window) = {
        let state = state.borrow();
        (state.theme, state.dpi, ACTION_WINDOW.with(Cell::get))
    };
    let colors = palette(theme);
    with_controls(state, |controls| {
        // The dark menu bar (owner-drawn items) or the system one.
        if let Some(menu) = controls.menu
            && window != 0
        {
            menu_theme::apply(HWND(window as *mut c_void), menu, theme, dpi);
        }
        let dark = theme.is_dark();
        let tree = controls.sidebar.tree;
        let explorer = if dark {
            w!("DarkMode_Explorer")
        } else if theme != EffectiveTheme::HighContrast {
            w!("Explorer")
        } else {
            PCWSTR::null()
        };
        // Tooltips follow the theme as the lists do.
        for window in [tree, controls.sidebar.outline, controls.sidebar.recent]
            .into_iter()
            .chain(controls.tooltip)
        {
            // SAFETY: theme names are static strings.
            let _ = unsafe { SetWindowTheme(window, explorer, PCWSTR::null()) };
        }
        // The theme combo and the filter box use the dark edit visuals in
        // Dusk as well as Dark (`is_dark`); Sepia and Light use the default.
        for window in [controls.toolbar.theme, controls.sidebar.filter] {
            // SAFETY: as above.
            let _ = unsafe {
                SetWindowTheme(
                    window,
                    if dark {
                        w!("DarkMode_CFD")
                    } else {
                        PCWSTR::null()
                    },
                    PCWSTR::null(),
                )
            };
        }
        // The tree on the sidebar color (system colors in high contrast).
        let sidebar = style::sidebar_colors(theme, colors);
        let (background, text) = if theme == EffectiveTheme::HighContrast {
            (-1, -1)
        } else {
            (
                super::native_color(sidebar.background).0 as isize,
                super::native_color(sidebar.text).0 as isize,
            )
        };
        // Common controls cache the system colors and refresh them only on
        // WM_SYSCOLORCHANGE, which Windows sends to top-level windows; the
        // documented rule is to forward it (a runtime high-contrast switch).
        send(
            tree,
            windows::Win32::UI::WindowsAndMessaging::WM_SYSCOLORCHANGE,
            0,
            0,
        );
        send(tree, TVM_SETBKCOLOR, 0, background);
        send(tree, TVM_SETTEXTCOLOR, 0, text);
        for window in all_windows(controls) {
            // SAFETY: repaint request for a child of this thread.
            let _ = unsafe { InvalidateRect(Some(window), None, true) };
        }
    });
    // The menu strip or the native menu bar: high contrast keeps the bar
    // (spec 5.4). A change moves the command bar's items.
    if menu_strip::apply_mode(theme) && window != 0 {
        relayout(HWND(window as *mut c_void), state);
    }
}

// ---------------------------------------------------------------------------
// Messages.
// ---------------------------------------------------------------------------

fn on_command(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let id = wparam.0 & 0xffff;
    let code = (wparam.0 >> 16) & 0xffff;
    let clicked = code == 0;
    let action = match id {
        ID_TOGGLE_SIDEBAR | MENU_TOGGLE_SIDEBAR if clicked => {
            ChromeAction::Command(ChromeCommand::ToggleSidebar)
        }
        ID_BACK if clicked => ChromeAction::Command(ChromeCommand::Back),
        ID_FORWARD if clicked => ChromeAction::Command(ChromeCommand::Forward),
        ID_RELOAD | MENU_RELOAD if clicked => ChromeAction::Command(ChromeCommand::Reload),
        ID_OPEN_FOLDER | MENU_OPEN_FOLDER if clicked => {
            ChromeAction::Command(ChromeCommand::OpenFolder)
        }
        MENU_OPEN_FILE if clicked => ChromeAction::Command(ChromeCommand::OpenFile),
        MENU_CLOSE_TAB if clicked => ChromeAction::Command(ChromeCommand::CloseTab),
        MENU_DETAILS if clicked => ChromeAction::Command(ChromeCommand::ShowDetails),
        MENU_FAVORITE if clicked => ChromeAction::Command(ChromeCommand::ToggleFavorite),
        MENU_BOOKMARK if clicked => ChromeAction::Command(ChromeCommand::BookmarkSection),
        MENU_COLLECTIONS if clicked => ChromeAction::Command(ChromeCommand::ShowLibrary),
        MENU_REMOTE_ASSETS if clicked => ChromeAction::Command(ChromeCommand::ToggleRemoteAssets),
        MENU_PREFERENCES if clicked => ChromeAction::Command(ChromeCommand::ShowPreferences),
        MENU_TEXT_DIAGRAMS if clicked => ChromeAction::Command(ChromeCommand::ToggleTextDiagrams),
        MENU_HELP if clicked => ChromeAction::Command(ChromeCommand::ShowHelp),
        MENU_ABOUT if clicked => ChromeAction::Command(ChromeCommand::ShowAbout),
        MENU_TROUBLESHOOTING if clicked => {
            ChromeAction::Command(ChromeCommand::ShowTroubleshooting)
        }
        MENU_SBOM if clicked => ChromeAction::Command(ChromeCommand::ShowSbom),
        MENU_CHECK_UPDATES if clicked => ChromeAction::Command(ChromeCommand::CheckForUpdates),
        MENU_HANDBOOK if clicked => ChromeAction::Command(ChromeCommand::ShowHandbook),
        MENU_CONTEXT_HELP if clicked => ChromeAction::Command(ChromeCommand::ShowContextHelp),
        MENU_ZOOM_IN if clicked => ChromeAction::Command(ChromeCommand::ZoomIn),
        MENU_ZOOM_OUT if clicked => ChromeAction::Command(ChromeCommand::ZoomOut),
        MENU_ZOOM_RESET if clicked => ChromeAction::Command(ChromeCommand::ZoomReset),
        MENU_LIBRARY_ADD if clicked => ChromeAction::Command(ChromeCommand::AddLibraryFolder),
        MENU_LIBRARY_REMOVE if clicked => ChromeAction::Command(ChromeCommand::RemoveLibraryFolder),
        MENU_LIBRARY_UP if clicked => ChromeAction::Command(ChromeCommand::MoveLibraryFolderUp),
        MENU_LIBRARY_DOWN if clicked => ChromeAction::Command(ChromeCommand::MoveLibraryFolderDown),
        MENU_LIBRARY_RETRY if clicked => ChromeAction::Command(ChromeCommand::RetryLibraryFolders),
        MENU_SEARCH_DOCUMENTS if clicked => ChromeAction::Command(ChromeCommand::SearchDocuments),
        _ if clicked
            && id >= MENU_ZOOM_STEP_FIRST
            && id < MENU_ZOOM_STEP_FIRST + marknexia_files::shell_store::ZOOM_STEPS.len() =>
        {
            ChromeAction::Command(ChromeCommand::SetZoom(
                marknexia_files::shell_store::ZOOM_STEPS[id - MENU_ZOOM_STEP_FIRST],
            ))
        }
        ID_COPY_ANCHOR if clicked => ChromeAction::CopyAnchor,
        ID_REVEAL if clicked => ChromeAction::Reveal,
        ID_FILTER if code == EN_CHANGE => ChromeAction::FilterChanged,
        _ if clicked && crumbs::crumb_slot(id).is_some() => {
            ChromeAction::RevealCrumb(id - crumbs::ID_CRUMB_FIRST)
        }
        // D-5: the header toggles run the menu items' commands.
        crumbs::ID_FAVORITE_TOGGLE if clicked => {
            ChromeAction::Command(ChromeCommand::ToggleFavorite)
        }
        crumbs::ID_SIDE_BY_SIDE_TOGGLE if clicked => {
            ChromeAction::Command(ChromeCommand::ToggleSideBySide)
        }
        ID_DIAGNOSTIC_CLOSE if clicked => ChromeAction::DismissDiagnostic,
        ID_THEME if code == CBN_SELCHANGE => {
            let selected = send(HWND(lparam.0 as *mut c_void), CB_GETCURSEL, 0, 0).0;
            let theme = ThemePreference::from_index(selected);
            ChromeAction::Command(ChromeCommand::SetTheme(theme))
        }
        ID_OUTLINE | ID_RECENT if code == LBN_DBLCLK || code == LBN_SELCHANGE => {
            // Keyboard selection only moves focus (.NET `IsItemClickEnabled`);
            // a click or Enter opens the item.
            if code == LBN_SELCHANGE && keyboard_input_active() {
                return Some(LRESULT(0));
            }
            let Some(index) = sidebar::list_selection(HWND(lparam.0 as *mut c_void)) else {
                return Some(LRESULT(0));
            };
            if id == ID_OUTLINE {
                ChromeAction::OutlineJump(index)
            } else {
                ChromeAction::OpenRecent(index)
            }
        }
        _ => return None,
    };
    post_action(hwnd, action);
    Some(LRESULT(0))
}

fn on_notify(hwnd: HWND, lparam: LPARAM) -> Option<LRESULT> {
    // SAFETY: for WM_NOTIFY, lParam points to an NMHDR (or a larger
    // structure that starts with one) valid for this message.
    let header = unsafe { (lparam.0 as *const NMHDR).as_ref() }?;
    match (header.idFrom, header.code) {
        (ID_SELECTOR, TCN_SELCHANGE) => {
            let index = send(header.hwndFrom, TCM_GETCURSEL, 0, 0).0;
            if let Some(mode) = usize::try_from(index)
                .ok()
                .and_then(SidebarMode::from_index)
            {
                post_action(hwnd, ChromeAction::SetMode(mode));
            }
            Some(LRESULT(0))
        }
        (ID_TREE, NM_CUSTOMDRAW) => Some(LRESULT(tree_custom_draw(hwnd, lparam))),
        (ID_TREE, NM_CLICK) => {
            let item = sidebar::tree_item_at_cursor(header.hwndFrom);
            open_tree_item(hwnd, header.hwndFrom, item);
            Some(LRESULT(0))
        }
        (ID_TREE, NM_RETURN) => {
            let item = sidebar::tree_selection(header.hwndFrom);
            open_tree_item(hwnd, header.hwndFrom, item);
            Some(LRESULT(1))
        }
        (ID_TREE, TVN_ITEMEXPANDINGW) => {
            // SAFETY: TVN_ITEMEXPANDINGW carries an NMTREEVIEWW.
            let view = unsafe { (lparam.0 as *const NMTREEVIEWW).as_ref() }?;
            if view.action.0 & TVE_EXPAND != 0 {
                expand_tree_item(
                    hwnd,
                    header.hwndFrom,
                    view.itemNew.hItem,
                    view.itemNew.lParam,
                );
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// `NM_CUSTOMDRAW` from the repository tree (spec 5.5, UI-22): item
/// notifications for the whole paint, then each row painted by
/// `sidebar::draw_tree_item` instead of the control. Without the shell
/// state (a busy borrow) the control paints the row itself.
fn tree_custom_draw(hwnd: HWND, lparam: LPARAM) -> isize {
    use windows::Win32::UI::Controls::NMTVCUSTOMDRAW;
    const CDDS_PREPAINT: u32 = 0x1;
    const CDDS_ITEMPREPAINT: u32 = 0x1_0001;
    const CDRF_DODEFAULT: isize = 0x0;
    const CDRF_SKIPDEFAULT: isize = 0x4;
    const CDRF_NOTIFYITEMDRAW: isize = 0x20;
    // SAFETY: NM_CUSTOMDRAW from a tree view carries an NMTVCUSTOMDRAW
    // valid for this message.
    let Some(draw) = (unsafe { (lparam.0 as *const NMTVCUSTOMDRAW).as_ref() }) else {
        return CDRF_DODEFAULT;
    };
    match draw.nmcd.dwDrawStage.0 {
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW,
        CDDS_ITEMPREPAINT => {
            let paint = state_of(hwnd).and_then(|state| {
                let state = state.try_borrow().ok()?;
                Some((
                    state.theme,
                    palette(state.theme),
                    state.chrome.row_fonts()?,
                    state.dpi,
                ))
            });
            let Some((theme, colors, fonts, dpi)) = paint else {
                return CDRF_DODEFAULT;
            };
            // No borrow is held: the row's paint queries the tree.
            sidebar::draw_tree_item(draw, theme, colors, fonts, dpi);
            CDRF_SKIPDEFAULT
        }
        _ => CDRF_DODEFAULT,
    }
}

/// The outline's reading thread follows the reader (UI-20): the heading
/// of the active document's newest scroll report (`reading_state`) is the
/// outline's current row. Called after each scroll report and each sync.
pub(super) fn refresh_outline_current(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let Ok(state) = state.try_borrow() else {
        return;
    };
    let chrome = &state.chrome;
    let Some(list) = chrome.controls.map(|controls| controls.sidebar.outline) else {
        return;
    };
    let found = chrome.shown_outline.and_then(|(tab, _)| {
        let path = chrome.locations.get(&tab)?.path().to_path_buf();
        let slugs: Vec<String> = chrome
            .outlines
            .get(&tab)
            .map(|(_, entries)| entries.iter().map(|entry| entry.slug.clone()).collect())
            .unwrap_or_default();
        Some((tab, path, slugs))
    });
    drop(state);
    // No shown outline or no document location: no row is current, so a
    // marker left from the previous document must not stay (UI-31).
    let Some((tab, path, slugs)) = found else {
        sidebar::set_outline_current(list, None);
        return;
    };
    let anchor = super::reading_state::current_anchor(tab, &path);
    let current = anchor.and_then(|anchor| {
        let anchor = anchor.trim_start_matches('#');
        slugs.iter().position(|slug| slug == anchor)
    });
    sidebar::set_outline_current(list, current);
}

fn open_tree_item(hwnd: HWND, tree: HWND, item: HTREEITEM) {
    let Some((generation, index)) = sidebar::tree_item_index(tree, item) else {
        return;
    };
    let path = state_of(hwnd).and_then(|state| {
        let state = state.try_borrow().ok()?;
        // An item of an earlier tree is stale.
        if generation != state.chrome.tree_shown {
            return None;
        }
        let node = state.chrome.tree.node(index)?;
        (!node.is_folder).then(|| node.path.clone())
    });
    if let Some(path) = path {
        post_action(hwnd, ChromeAction::Open(path));
    }
}

/// Fills a folder on first expansion (children are inserted lazily).
fn expand_tree_item(hwnd: HWND, tree: HWND, item: HTREEITEM, data: LPARAM) {
    let (generation, index) = sidebar::decode_tree_item(data);
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let children: Vec<(usize, TreeNode)> = {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        let chrome = &mut state.chrome;
        if generation != chrome.tree_shown || !chrome.tree_populated.insert(index) {
            return;
        }
        let Some(node) = chrome.tree.node(index) else {
            return;
        };
        node.children
            .iter()
            .filter_map(|child| chrome.tree.node(*child).map(|node| (*child, node.clone())))
            .collect()
    };
    sidebar::insert_children(
        tree,
        item,
        generation,
        children
            .iter()
            .map(|(index, node)| (*index, node))
            .collect(),
    );
}

fn on_draw_item(hwnd: HWND, item: &DRAWITEMSTRUCT) -> Option<LRESULT> {
    // The dark menu bar's items (no state borrow).
    if menu_theme::draw(item) {
        return Some(LRESULT(1));
    }
    let id = item.CtlID as usize;
    if !(matches!(
        id,
        ID_DIAGNOSTIC_ICON
            | ID_DIAGNOSTIC_CLOSE
            | ID_OUTLINE
            | ID_RECENT
            | ID_COPY_ANCHOR
            | ID_REVEAL
            | ID_THEME
    ) || crumbs::crumb_slot(id).is_some()
        || crumbs::is_toggle(id))
        && toolbar::button_face(id, false).is_none()
    {
        return None;
    }
    // Copy what painting needs, then release the borrow: painting the
    // lists sends LB_GETTEXT to the list box.
    let (theme, colors, fonts, row_fonts, dpi, message, compact, crumb_label) = {
        let state = state_of(hwnd)?;
        let state = state.try_borrow().ok()?;
        let row_fonts = state.chrome.row_fonts()?;
        let fonts = state.chrome.fonts.as_ref()?;
        (
            state.theme,
            palette(state.theme),
            (fonts.glyph, fonts.text, fonts.caption),
            row_fonts,
            state.dpi,
            matches!(id, ID_DIAGNOSTIC_ICON | ID_DIAGNOSTIC_CLOSE)
                .then(|| state.chrome.diagnostics.current().cloned())
                .flatten(),
            state.chrome.compact == Some(true),
            // The window text of a breadcrumb button is its accessible
            // name; the visible label comes from the model.
            crumbs::crumb_slot(id)
                .and_then(|slot| {
                    state
                        .chrome
                        .breadcrumb
                        .as_ref()
                        .and_then(|path| path.crumbs.get(slot))
                })
                .map(|crumb| crumb.label.clone()),
        )
    };
    let face = toolbar::button_face(id, compact);
    let sidebar = style::sidebar_colors(theme, colors);
    let buttons = (fonts.0, fonts.1);
    match (id, face) {
        (ID_DIAGNOSTIC_ICON, _) => {
            diagnostics::draw_icon(item, theme, colors, message.as_ref(), fonts.0, dpi);
        }
        (ID_DIAGNOSTIC_CLOSE, _) => toolbar::draw_button(
            item,
            theme,
            colors,
            diagnostics::card_colors(
                theme,
                colors,
                message.as_ref().map(|message| message.severity),
            )
            .fill,
            '\u{E711}',
            None,
            buttons,
            dpi,
        ),
        // .NET glyphs: Copy (E8C8) and OpenInNewWindow (E8B7).
        (ID_COPY_ANCHOR, _) => toolbar::draw_button(
            item,
            theme,
            colors,
            sidebar.background,
            '\u{E8C8}',
            None,
            buttons,
            dpi,
        ),
        (ID_REVEAL, _) => toolbar::draw_button(
            item,
            theme,
            colors,
            sidebar.background,
            '\u{E8B7}',
            None,
            buttons,
            dpi,
        ),
        (slot, _) if crumbs::crumb_slot(slot).is_some() => {
            crumbs::draw_crumb(
                item,
                theme,
                colors,
                fonts.1,
                dpi,
                crumb_label.as_deref().unwrap_or(""),
            );
        }
        (toggle, _) if crumbs::is_toggle(toggle) => {
            crumbs::draw_toggle(item, theme, colors, fonts.0, dpi);
        }
        (ID_OUTLINE, _) => sidebar::draw_outline_item(item, theme, colors, row_fonts, dpi),
        (ID_RECENT, _) => sidebar::draw_recent_item(item, theme, colors, row_fonts, dpi),
        (ID_THEME, _) => toolbar::draw_theme_item(item, theme, colors, fonts.1, dpi, compact),
        (_, Some((glyph, label))) => {
            // No rule under the command bar (UI-8).
            toolbar::draw_button(item, theme, colors, colors.deck, glyph, label, buttons, dpi);
        }
        _ => return None,
    }
    Some(LRESULT(1))
}

/// `WM_MEASUREITEM` for the owner-drawn theme selector: the field and the
/// drop-down items meet the 44-DIP target (the field height is set again
/// on every layout, with `CB_SETITEMHEIGHT`).
fn measure_theme(hwnd: HWND, item: &mut MEASUREITEMSTRUCT) -> bool {
    const ODT_COMBOBOX: u32 = 3;
    if item.CtlType.0 != ODT_COMBOBOX || item.CtlID as usize != ID_THEME {
        return false;
    }
    let dpi = state_of(hwnd)
        .and_then(|state| state.try_borrow().ok().map(|state| state.dpi))
        .unwrap_or(96);
    item.itemHeight = dip(44, dpi);
    true
}

/// `WM_CTLCOLOR*` for the chrome's text controls in every theme: the brand
/// texts on the command bar, the sidebar heading and lists on the sidebar
/// color, the status bar and the find bar's count and box. High contrast
/// uses system colors only. Other controls keep the shell's handling.
fn control_color(hwnd: HWND, message: u32, dc: HDC, lparam: LPARAM) -> Option<LRESULT> {
    let control = HWND(lparam.0 as *mut c_void);
    // SAFETY: plain query of a child window of this thread.
    let id =
        usize::try_from(unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(control) })
            .ok()?;
    let (theme, colors, severity) = {
        let state = state_of(hwnd)?;
        let state = state.try_borrow().ok()?;
        (
            state.theme,
            palette(state.theme),
            state.chrome.diagnostic_severity(),
        )
    };
    let sidebar = style::sidebar_colors(theme, colors);
    let window_pair = (
        ColorSpec::System(SystemColorRole::Window),
        ColorSpec::System(SystemColorRole::WindowText),
    );
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let (background, text) = match (message, id) {
        (WM_CTLCOLORSTATIC, ID_SIDEBAR_HEADER) => (sidebar.background, sidebar.muted),
        (WM_CTLCOLORLISTBOX, ID_OUTLINE | ID_RECENT) => (sidebar.background, sidebar.text),
        (
            WM_CTLCOLORSTATIC,
            ID_BRAND_NAME
            | ID_BRAND_TAGLINE
            | ID_STATUS
            | ID_FIND_COUNT
            | ID_DIAGNOSTIC_TEXT
            | crumbs::ID_CRUMB_DOCUMENT,
        )
        | (WM_CTLCOLOREDIT, ID_FIND_EDIT | ID_FILTER)
            if high_contrast =>
        {
            window_pair
        }
        // The command bar and the status bar are on the deck; the find bar
        // and the document header are on the sheet (UI-1).
        (WM_CTLCOLORSTATIC, ID_BRAND_NAME) => (colors.deck, colors.text),
        (WM_CTLCOLORSTATIC, crumbs::ID_CRUMB_DOCUMENT) => (colors.sheet, colors.text),
        (WM_CTLCOLORSTATIC, ID_BRAND_TAGLINE | ID_STATUS) => (colors.deck, colors.text_secondary),
        // "No matches" in the danger colour (spec 5.7).
        (WM_CTLCOLORSTATIC, ID_FIND_COUNT) => (
            colors.sheet,
            if window_text(control) == crate::find::NO_MATCHES {
                colors.danger
            } else {
                colors.text_secondary
            },
        ),
        // The message on the diagnostics card (spec 5.8).
        (WM_CTLCOLORSTATIC, ID_DIAGNOSTIC_TEXT) => {
            let card = diagnostics::card_colors(theme, colors, severity);
            (card.fill, card.text)
        }
        (WM_CTLCOLOREDIT, ID_FIND_EDIT | ID_FILTER) => (colors.sheet, colors.text),
        _ => return None,
    };
    let (background, text) = (native_color(background), native_color(text));
    // SAFETY: the DC belongs to this WM_CTLCOLOR* message.
    unsafe {
        SetTextColor(dc, text);
        SetBkColor(dc, background);
    }
    Some(LRESULT(style::brush(background).0 as isize))
}

// ---------------------------------------------------------------------------
// Actions and commands (message loop, no borrow held).
// ---------------------------------------------------------------------------

pub(super) fn run_actions(hwnd: HWND) {
    ACTION_POSTED.with(|posted| posted.set(false));
    while let Some(action) = next_action() {
        run_action(hwnd, action);
    }
}

fn run_action(hwnd: HWND, action: ChromeAction) {
    run_action_inner(hwnd, action);
    open_requested_help(hwnd);
}

fn run_action_inner(hwnd: HWND, action: ChromeAction) {
    match action {
        ChromeAction::HelpPage(page) => super::handbook::open(hwnd, page),
        ChromeAction::Command(command) => run_command(hwnd, command),
        ChromeAction::SetMode(mode) => set_mode(hwnd, mode),
        ChromeAction::OutlineJump(index) => outline_jump(hwnd, index),
        ChromeAction::OpenRecent(index) => {
            let path = state_of(hwnd).and_then(|state| {
                state
                    .try_borrow()
                    .ok()
                    .and_then(|state| state.chrome.shown_recent.get(index).cloned())
            });
            if let Some(path) = path {
                open_or_select(hwnd, PathBuf::from(path));
            }
        }
        ChromeAction::Open(path) => open_or_select(hwnd, path),
        ChromeAction::DismissDiagnostic => {
            if let Some(state) = state_of(hwnd) {
                state.borrow_mut().chrome.diagnostics.dismiss();
            }
            sync_ui(hwnd);
        }
        ChromeAction::CopyAnchor => copy_anchor(hwnd),
        ChromeAction::Reveal => reveal_selected(hwnd),
        ChromeAction::ShowTroubleshooting(facts) => show_troubleshooting(hwnd, &facts),
        ChromeAction::ShowSbom(result) => show_sbom(hwnd, result),
        ChromeAction::Update(result) => updater::apply(hwnd, result),
        ChromeAction::TabTitle(tab) => {
            let path = state_of(hwnd).and_then(|state| {
                state.try_borrow().ok().and_then(|state| {
                    state
                        .chrome
                        .locations
                        .get(&tab)
                        .map(|location| location.path().to_path_buf())
                })
            });
            if let (Some(state), Some(path)) = (state_of(hwnd), path) {
                links::rename_tab(&state, tab, &path);
            }
        }
        ChromeAction::FilterChanged => {
            // Every change starts the delay again, so the tree is filtered
            // once typing pauses. SetTimer with the same id replaces it.
            // SAFETY: a timer of this thread's own window; no callback.
            let _ = unsafe { SetTimer(Some(hwnd), FILTER_TIMER, FILTER_DELAY_MS, None) };
        }
        ChromeAction::RevealCrumb(slot) => reveal_crumb(hwnd, slot),
        ChromeAction::Home(link) => bookmarks::run_home_link(hwnd, link),
        ChromeAction::TreeMenu(point) => library::show_tree_menu(hwnd, point),
        ChromeAction::Sync => sync_ui(hwnd),
    }
}

/// A breadcrumb folder button: shows its folder in the repository tree.
/// The tree view opens first, a filter that hides the folder is cleared,
/// the folders above it expand, and the folder is selected with focus.
fn reveal_crumb(hwnd: HWND, slot: usize) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let target = state.try_borrow().ok().and_then(|state| {
        state.chrome.breadcrumb.as_ref().and_then(|path| {
            path.crumbs
                .get(slot)
                .map(|crumb| (crumb.folder.clone(), path.root.clone()))
        })
    });
    let Some((folder, crumb_root)) = target else {
        return;
    };
    // Any filter goes first: the folder may not match it.
    if let Some((edit, _)) = filter_controls(hwnd)
        && !window_text(edit).is_empty()
    {
        set_text(edit, "");
        let _ = apply_filter_now(hwnd);
    }
    // The tree view and the pane are open, so the tree can take focus.
    let portable = Rc::clone(&state.borrow().portable);
    if !portable.borrow().sidebar_visible() {
        portable.borrow_mut().set_sidebar_visible(true);
    }
    set_mode(hwnd, SidebarMode::Repository);
    relayout(hwnd, &state);
    sync_ui(hwnd);
    let (tree, generation, chain) = {
        let Ok(state) = state.try_borrow() else {
            return;
        };
        let chrome = &state.chrome;
        (
            chrome.controls.map(|controls| controls.sidebar.tree),
            chrome.tree_shown,
            if chrome.tree.is_library() {
                // The first crumb of a library path is the library folder.
                chrome
                    .tree
                    .library_folder_chain(Path::new(&crumb_root), &folder)
            } else {
                chrome.tree.folder_chain(&folder)
            },
        )
    };
    let Some(tree) = tree else {
        return;
    };
    let revealed = chain.is_some_and(|chain| sidebar::reveal_chain(tree, generation, &chain));
    if revealed {
        // SAFETY: focus change among this window's own children.
        unsafe {
            let _ = SetFocus(Some(tree));
        }
    } else {
        with_chrome(hwnd, |chrome| {
            chrome.diagnostic(FOLDER_NOT_IN_TREE, DiagnosticSeverity::Warning);
        });
    }
}

/// .NET `CopyAnchor_Click` for the selected outline row: the clipboard gets
/// `#slug` and nothing else; the diagnostics bar confirms it.
fn copy_anchor(hwnd: HWND) {
    let Some(state) = state_of(hwnd).filter(|state| super::shell_free(state)) else {
        return;
    };
    let Some(outline) = state
        .try_borrow()
        .ok()
        .and_then(|state| state.chrome.controls.map(|c| c.sidebar.outline))
    else {
        return;
    };
    // Control query and clipboard calls run with no borrow held.
    let Some(index) = sidebar::list_selection(outline) else {
        return;
    };
    let Some(active) = active_tab(&state) else {
        return;
    };
    let slug = state.try_borrow().ok().and_then(|state| {
        state
            .chrome
            .outlines
            .get(&active)
            .and_then(|(_, entries)| entries.get(index))
            .map(|entry| entry.slug.clone())
    });
    let Some(slug) = slug else {
        return;
    };
    let copied = shell_ops::copy_text(hwnd, &anchor_clipboard_text(&slug));
    with_chrome(hwnd, |chrome| match copied {
        Ok(()) => chrome.diagnostic(anchor_copied_notice(&slug), DiagnosticSeverity::Info),
        Err(_) => chrome.diagnostic(ANCHOR_COPY_FAILED, DiagnosticSeverity::Warning),
    });
}

/// .NET `RevealFile_Click` for the selected tree row: the path passes the
/// gate and must lie in the repository; File Explorer opens on a worker
/// with the item selected in its folder.
fn reveal_selected(hwnd: HWND) {
    let Some(state) = state_of(hwnd).filter(|state| super::shell_free(state)) else {
        return;
    };
    let Some(tree) = state
        .try_borrow()
        .ok()
        .and_then(|state| state.chrome.controls.map(|c| c.sidebar.tree))
    else {
        return;
    };
    let selected = sidebar::tree_selection(tree);
    let Some((generation, index)) = sidebar::tree_item_index(tree, selected) else {
        return;
    };
    with_chrome(hwnd, |chrome| {
        if generation != chrome.tree_shown {
            return;
        }
        let Some(path) = chrome.tree.node(index).map(|node| node.path.clone()) else {
            return;
        };
        let Some(target) = shell_ops::RevealTarget::new(&path, chrome.link_root(&path).as_deref())
        else {
            chrome.diagnostic(
                reveal_failed_notice("The path is not supported."),
                DiagnosticSeverity::Warning,
            );
            return;
        };
        let started = chrome.link.spawn("marknexia-reveal", move || {
            Some(WorkerResult::Revealed(shell_ops::reveal(&target)))
        });
        if !started {
            chrome.diagnostic(
                reveal_failed_notice("the request could not start."),
                DiagnosticSeverity::Warning,
            );
        }
    });
}

/// .NET `ShowSelfHelp_Click`: gathers the facts (the SBOM check on a
/// worker), then shows the dialog from `apply_worker_results`.
fn request_troubleshooting(hwnd: HWND) {
    if HELP_DIALOG_OPEN.with(Cell::get) {
        return;
    }
    with_chrome(hwnd, |chrome| {
        let remote_images = chrome.allow_remote_assets;
        let started = chrome.link.spawn("marknexia-troubleshooting", move || {
            let app = shell_ops::app_folder();
            let sbom_present = shell_ops::sbom_path().is_some_and(|path| {
                GatedPath::new(&path.to_string_lossy()).is_ok()
                    && crate::documents::probe_is_file(&path)
            });
            let local = shell_ops::data_folder();
            Some(WorkerResult::Troubleshooting(DiagnosticsFacts {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                os: shell_ops::os_version(),
                architecture: dotnet_architecture(std::env::consts::ARCH).to_owned(),
                app_path: app
                    .as_deref()
                    .map(shell_ops::with_trailing_separator)
                    .unwrap_or_default(),
                local_data: local
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
                webview_data: super::webview_folder().display().to_string(),
                sbom_present,
                remote_images,
            }))
        });
        if !started {
            chrome.diagnostic(TROUBLESHOOTING_FAILED, DiagnosticSeverity::Warning);
        }
    });
}

/// The troubleshooting dialog, with no borrow held (a nested modal loop).
fn show_troubleshooting(hwnd: HWND, facts: &DiagnosticsFacts) {
    if HELP_DIALOG_OPEN.with(|open| open.replace(true)) {
        return;
    }
    let choice = dialogs::show_troubleshooting(hwnd);
    HELP_DIALOG_OPEN.with(|open| open.set(false));
    match choice {
        Some(dialogs::Choice::Primary) => {
            let copied = shell_ops::copy_text(hwnd, &diagnostics_report(facts));
            with_chrome(hwnd, |chrome| match copied {
                Ok(()) => chrome.diagnostic(DIAGNOSTICS_COPIED, DiagnosticSeverity::Info),
                Err(_) => chrome.diagnostic(TROUBLESHOOTING_FAILED, DiagnosticSeverity::Warning),
            });
        }
        Some(dialogs::Choice::Secondary) => with_chrome(hwnd, |chrome| {
            let started = shell_ops::data_folder().is_some_and(|folder| {
                chrome.link.spawn("marknexia-data-folder", move || {
                    Some(WorkerResult::DataFolderOpened(shell_ops::open_folder(
                        &folder,
                    )))
                })
            });
            if !started {
                chrome.diagnostic(TROUBLESHOOTING_FAILED, DiagnosticSeverity::Warning);
            }
        }),
        Some(dialogs::Choice::Close) => {}
        None => with_chrome(hwnd, |chrome| {
            chrome.diagnostic(TROUBLESHOOTING_FAILED, DiagnosticSeverity::Warning);
        }),
    }
}

/// .NET `ShowSbom_Click`: reads `marknexia-sbom.spdx.json` beside the
/// executable on a worker, then shows the dialog.
fn request_sbom(hwnd: HWND) {
    if HELP_DIALOG_OPEN.with(Cell::get) {
        return;
    }
    with_chrome(hwnd, |chrome| {
        let Some(path) = shell_ops::sbom_path() else {
            chrome.diagnostic(SBOM_MISSING, DiagnosticSeverity::Warning);
            return;
        };
        let started = chrome.link.spawn("marknexia-sbom", move || {
            Some(WorkerResult::Sbom(shell_ops::read_sbom(&path)))
        });
        if !started {
            chrome.diagnostic(SBOM_FAILED, DiagnosticSeverity::Warning);
        }
    });
}

/// The software components dialog, with no borrow held.
fn show_sbom(hwnd: HWND, result: Result<(String, Vec<String>), shell_ops::SbomFailure>) {
    let (json, components) = match result {
        Ok(found) => found,
        Err(failure) => {
            let message = match failure {
                shell_ops::SbomFailure::Missing => SBOM_MISSING,
                shell_ops::SbomFailure::Failed => SBOM_FAILED,
            };
            with_chrome(hwnd, |chrome| {
                chrome.diagnostic(message, DiagnosticSeverity::Warning);
            });
            return;
        }
    };
    if HELP_DIALOG_OPEN.with(|open| open.replace(true)) {
        return;
    }
    let choice = dialogs::show_sbom(hwnd, &crate::chrome_model::sbom_rows(&components));
    HELP_DIALOG_OPEN.with(|open| open.set(false));
    let outcome = match choice {
        Some(true) => Some(shell_ops::copy_text(hwnd, &json).is_ok()),
        Some(false) => None,
        None => Some(false),
    };
    if let Some(copied) = outcome {
        with_chrome(hwnd, |chrome| {
            if copied {
                chrome.diagnostic(SBOM_COPIED, DiagnosticSeverity::Info);
            } else {
                chrome.diagnostic(SBOM_FAILED, DiagnosticSeverity::Warning);
            }
        });
    }
}

fn run_command(hwnd: HWND, command: ChromeCommand) {
    run_command_inner(hwnd, command);
    open_requested_help(hwnd);
}

/// A dialog that closed because of F1 or its Help button asked for a page
/// (HELP-3): the dialog is gone, so the handbook tab can be seen.
fn open_requested_help(hwnd: HWND) {
    if let Some(context) = dialogs::take_help_request() {
        super::handbook::open(hwnd, context.page());
    }
}

/// The part of the window that has the keyboard focus, for F1 (HELP-2). A
/// focus inside the document, or in no control of the shell, follows the
/// kind of the active tab.
fn help_context(hwnd: HWND) -> crate::help::HelpContext {
    use crate::help::{ActiveTab, HelpContext};
    // SAFETY: reads this thread's focus window.
    let focus = unsafe { GetFocus() };
    let Some(state) = state_of(hwnd) else {
        return HelpContext::Window;
    };
    let Ok(state) = state.try_borrow() else {
        return HelpContext::Window;
    };
    let active = state
        .portable
        .try_borrow()
        .ok()
        .and_then(|app| app.active_tab())
        .map(crate::tabs::TabId::get);
    let tab = match active {
        None => ActiveTab::None,
        Some(tab) if super::handbook::page_of(&state, tab).is_some() => ActiveTab::Handbook,
        Some(tab) if state.welcome_tab == Some(tab) => ActiveTab::StartPage,
        Some(_) => ActiveTab::Document,
    };
    let Some(controls) = state.chrome.controls else {
        return tab.context();
    };
    let sidebar = controls.sidebar;
    if let Some(shell) = state.controls
        && focus == shell.tabs
    {
        return HelpContext::Tabs;
    }
    if state
        .input
        .find_controls
        .is_some_and(|find| [find.edit, find.previous, find.next, find.close].contains(&focus))
    {
        return HelpContext::Find;
    }
    if [sidebar.outline, sidebar.copy_anchor].contains(&focus) {
        return HelpContext::Outline;
    }
    if [
        sidebar.tree,
        sidebar.filter,
        sidebar.filter_label,
        sidebar.reveal,
    ]
    .contains(&focus)
        || controls.breadcrumb.windows().any(|window| window == focus)
    {
        return HelpContext::LibraryFolders;
    }
    if focus == sidebar.recent {
        return HelpContext::RecentFiles;
    }
    if [controls.toolbar.theme, controls.toolbar.theme_label].contains(&focus) {
        return HelpContext::Theme;
    }
    if all_windows(&controls).contains(&focus) {
        return HelpContext::Window;
    }
    // split: the two document panes and the divider.
    if super::split::has_focus(&state, focus) {
        return HelpContext::SideBySide;
    }
    tab.context()
}

fn run_command_inner(hwnd: HWND, command: ChromeCommand) {
    match command {
        ChromeCommand::OpenFile => {
            // The existing Open dialog path (multi-select, Markdown filters).
            // SAFETY: posts to this thread's own live window; no pointers.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_OPEN_DIALOG, WPARAM(0), LPARAM(0)) };
        }
        ChromeCommand::OpenFolder => match dialogs::pick_folder(hwnd) {
            Ok(Some(folder)) => open_repository(hwnd, &folder),
            Ok(None) => {}
            Err(error) => with_chrome(hwnd, |chrome| {
                chrome.diagnostic(
                    format!("Open folder dialog failed: {error}"),
                    DiagnosticSeverity::Warning,
                );
            }),
        },
        ChromeCommand::Reload => reload_active(hwnd),
        ChromeCommand::Back => history_step(hwnd, true),
        ChromeCommand::Forward => history_step(hwnd, false),
        ChromeCommand::CloseTab => {
            let _ = execute_command(hwnd, ShellCommand::CloseTab);
        }
        ChromeCommand::ShowDetails => super::details::show(hwnd),
        ChromeCommand::ToggleFavorite => bookmarks::toggle_favorite(hwnd),
        ChromeCommand::BookmarkSection => bookmarks::bookmark_section(hwnd),
        ChromeCommand::ShowLibrary => {
            show_library_at(hwnd, super::library_page::Section::Recent);
        }
        ChromeCommand::ToggleSidebar => toggle_sidebar(hwnd),
        ChromeCommand::ToggleRemoteAssets => toggle_remote_assets(hwnd),
        ChromeCommand::ToggleTextDiagrams => toggle_text_diagrams(hwnd),
        ChromeCommand::SetTheme(theme) => set_theme(hwnd, theme),
        ChromeCommand::ShowPreferences => show_preferences(hwnd),
        ChromeCommand::ShowHelp => dialogs::show_help(hwnd),
        ChromeCommand::ShowHandbook => super::handbook::open(hwnd, crate::help::HelpPage::Index),
        ChromeCommand::ShowContextHelp => super::handbook::open(hwnd, help_context(hwnd).page()),
        ChromeCommand::ShowAbout => dialogs::show_about(hwnd),
        ChromeCommand::ShowTroubleshooting => request_troubleshooting(hwnd),
        ChromeCommand::ShowSbom => request_sbom(hwnd),
        ChromeCommand::CheckForUpdates => updater::request_check(hwnd),
        ChromeCommand::ToggleSideBySide => {
            super::split::run(hwnd, super::split::SplitCommand::Toggle);
        }
        ChromeCommand::OpenInRightPane => {
            super::split::run(hwnd, super::split::SplitCommand::OpenRight);
        }
        ChromeCommand::ZoomIn
        | ChromeCommand::ZoomOut
        | ChromeCommand::ZoomReset
        | ChromeCommand::SetZoom(_)
        | ChromeCommand::AddLibraryFolder
        | ChromeCommand::RemoveLibraryFolder
        | ChromeCommand::MoveLibraryFolderUp
        | ChromeCommand::MoveLibraryFolderDown
        | ChromeCommand::RetryLibraryFolders => library::run_command(hwnd, command),
        ChromeCommand::SearchDocuments => search::show(hwnd),
    }
}

fn with_chrome(hwnd: HWND, change: impl FnOnce(&mut ChromeState)) {
    if let Some(state) = state_of(hwnd)
        && let Ok(mut state) = state.try_borrow_mut()
    {
        change(&mut state.chrome);
    }
}

fn with_controls(state: &Rc<RefCell<AppState>>, apply: impl FnOnce(&ChromeControls)) {
    // Control handles are copied out so no borrow is held while the
    // controls are sent messages.
    let controls = state
        .try_borrow()
        .ok()
        .and_then(|state| state.chrome.controls);
    if let Some(controls) = controls {
        apply(&controls);
    }
}

fn all_windows(c: &ChromeControls) -> Vec<HWND> {
    let mut windows = vec![
        c.toolbar.toggle,
        c.toolbar.brand_name,
        c.toolbar.brand_tagline,
        c.toolbar.back,
        c.toolbar.forward,
        c.toolbar.reload,
        c.toolbar.folder,
        c.toolbar.find,
        c.toolbar.theme_label,
        c.toolbar.theme,
        c.sidebar.header,
        c.sidebar.outline_label,
        c.sidebar.tree_label,
        c.sidebar.recent_label,
        c.sidebar.outline,
        c.sidebar.tree,
        c.sidebar.recent,
        c.sidebar.copy_anchor,
        c.sidebar.reveal,
        c.sidebar.splitter,
        c.sidebar.filter,
        c.sidebar.filter_label,
        c.diagnostics.icon,
        c.diagnostics.text,
        c.diagnostics.close,
    ];
    windows.extend(c.breadcrumb.windows());
    windows
}

/// The chrome fonts: body text for controls and lists, the heading font
/// for the sidebar heading, captions for the status bar and the find
/// count, and the brand fonts for the name and tagline.
fn apply_fonts(
    controls: &ChromeControls,
    shell: ShellControls,
    find: Option<crate::find::native::FindControls>,
    fonts: FontSet,
) {
    for window in all_windows(controls)
        .into_iter()
        .chain([shell.sidebar, shell.find])
    {
        let font = if window == controls.toolbar.brand_name {
            fonts.brand_name
        } else if window == controls.toolbar.brand_tagline {
            fonts.brand_tagline
        } else if window == controls.sidebar.header {
            fonts.heading
        } else if window == controls.breadcrumb.document {
            // The document name in `body_strong` (spec 5.6).
            fonts.strong
        } else {
            fonts.text
        };
        send(window, WM_SETFONT, font.0 as usize, 1);
    }
    send(shell.status, WM_SETFONT, fonts.caption.0 as usize, 1);
    if let Some(find) = find {
        send(find.label, WM_SETFONT, fonts.text.0 as usize, 1);
        send(find.count, WM_SETFONT, fonts.caption.0 as usize, 1);
    }
}

/// Tab order follows the visual order: toolbar, tab strip, sidebar, find
/// bar, breadcrumb path, diagnostics, status; the document follows the last
/// chrome control.
fn order_controls(c: &ChromeControls, shell: ShellControls, tabs_first: bool) {
    let mut order = vec![
        c.toolbar.toggle,
        c.toolbar.brand_name,
        c.toolbar.brand_tagline,
        c.toolbar.back,
        c.toolbar.forward,
        c.toolbar.reload,
        shell.command,
        c.toolbar.folder,
        c.toolbar.find,
        c.toolbar.theme_label,
        c.toolbar.theme,
        shell.tabs,
        shell.sidebar,
        c.sidebar.header,
        // Each list follows its own label: the UIA and MSAA proxies name a
        // list box or tree view from the static label just before it.
        c.sidebar.outline_label,
        c.sidebar.outline,
        c.sidebar.copy_anchor,
        // The filter box is before the tree's label: the label must stay
        // the control just before the tree.
        c.sidebar.filter_label,
        c.sidebar.filter,
        c.sidebar.tree_label,
        c.sidebar.tree,
        c.sidebar.reveal,
        c.sidebar.recent_label,
        c.sidebar.recent,
        c.sidebar.splitter,
        shell.find,
    ];
    // The menu strip right after Toggle sidebar (spec section 8); hidden
    // (and so skipped by Tab) while the native menu bar is used.
    if let Some(strip) = menu_strip::window() {
        order.insert(1, strip);
    }
    // The integrated frame: the tabs in the title band lead (UI-41).
    if tabs_first && let Some(index) = order.iter().position(|window| *window == shell.tabs) {
        let tabs = order.remove(index);
        order.insert(0, tabs);
    }
    order.extend(c.breadcrumb.windows());
    order.extend([
        c.diagnostics.icon,
        c.diagnostics.text,
        c.diagnostics.close,
        shell.status,
    ]);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: z-order changes among this window's own children.
    let _ = unsafe { SetWindowPos(order[0], Some(HWND_TOP), 0, 0, 0, 0, flags) };
    for pair in order.windows(2) {
        // SAFETY: as above.
        let _ = unsafe { SetWindowPos(pair[1], Some(pair[0]), 0, 0, 0, 0, flags) };
    }
}

/// Tab and Shift+Tab move between the shell's tab stops (F6 cycles the
/// surfaces, the WebView document included; the `uia-native-keyboard` gate
/// records that Tab also enters the document after the last chrome stop).
fn move_focus(hwnd: HWND, backward: bool) -> bool {
    // Tab is keyboard input: focus indicators show from here on.
    if let Some(portable) = state_of(hwnd)
        .and_then(|state| crate::reentry::read(&state, |state| Rc::clone(&state.portable)))
    {
        let _ = crate::reentry::write(&portable, |app| app.note_keyboard_input());
    }
    // SAFETY: focus queries and changes on this thread's own windows.
    unsafe {
        let focus = GetFocus();
        let current = if focus == hwnd || !IsChild(hwnd, focus).as_bool() {
            None
        } else {
            // A control's inner window (for example a combo box edit) maps
            // to the direct child of the shell window.
            let mut child = focus;
            while let Ok(parent) = windows::Win32::UI::WindowsAndMessaging::GetParent(child) {
                if parent == hwnd {
                    break;
                }
                child = parent;
            }
            Some(child)
        };
        // D-4: inside the tab strip, Tab goes from the tabs to the "Open
        // file in new tab" button, Shift+Tab back; Shift+Tab into the strip
        // lands on the button.
        let strip = super::input::tab_strip_window();
        if let Some(strip) = strip.filter(|strip| current == Some(*strip)) {
            if !backward
                && !crate::accessibility::native::new_tab_focused()
                && new_tab_shown(hwnd, strip)
            {
                crate::accessibility::native::set_new_tab_focused(true);
                new_tab_focus_moved(hwnd, strip);
                return true;
            }
            if backward && crate::accessibility::native::new_tab_focused() {
                crate::accessibility::native::set_new_tab_focused(false);
                new_tab_focus_moved(hwnd, strip);
                return true;
            }
        }
        // From the shell window itself (no control has focus),
        // `GetNextDlgTabItem` finds nothing backward: Shift+Tab goes to the
        // control before the first one, the last tab stop.
        let next = match current {
            None if backward => GetNextDlgTabItem(hwnd, None, false)
                .and_then(|first| GetNextDlgTabItem(hwnd, Some(first), true)),
            _ => GetNextDlgTabItem(hwnd, current, backward),
        };
        match next {
            Ok(next) => {
                if Some(next) == strip {
                    crate::accessibility::native::set_new_tab_focused(
                        backward && new_tab_shown(hwnd, next),
                    );
                }
                let _ = SetFocus(Some(next));
                true
            }
            Err(_) => false,
        }
    }
}

/// The new-tab button fits in the strip `strip` now (D-4).
fn new_tab_shown(hwnd: HWND, strip: HWND) -> bool {
    let mut client = windows::Win32::Foundation::RECT::default();
    // SAFETY: plain query of this thread's tab strip.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(strip, &mut client) }
        .is_err()
    {
        return false;
    }
    // SAFETY: plain DPI query.
    let dpi = crate::zoom::chrome_dpi(
        unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(strip) }.max(96),
    );
    let count = state_of(hwnd).map_or(0, |state| {
        crate::reentry::read(&state, |state| Rc::clone(&state.portable))
            .and_then(|portable| crate::reentry::read(&portable, |app| app.tabs().tabs().len()))
            .unwrap_or(0)
    });
    crate::accessibility::new_tab_slot(
        client.right - client.left,
        count,
        i32::try_from(Dip::TAB_MAX_WIDTH.to_pixels(dpi)).unwrap_or(i32::MAX),
        i32::try_from(Dip::INTERACTION_TARGET.to_pixels(dpi)).unwrap_or(44),
    )
    .is_some()
}

/// The strip's focus moved between its tabs and the new-tab button: repaint
/// the focus ring and tell UI Automation clients (D-4).
fn new_tab_focus_moved(hwnd: HWND, strip: HWND) {
    // SAFETY: repaint request for this thread's tab strip.
    let _ = unsafe { InvalidateRect(Some(strip), None, false) };
    let provider = state_of(hwnd)
        .and_then(|state| crate::reentry::read(&state, |state| state.accessibility.clone()))
        .flatten();
    if let Some(provider) = provider {
        provider.notify_focused();
    }
}

/// The active tab. Chrome actions run only when neither the shell state
/// nor the portable state is borrowed (`shell_free` in `handle_message`),
/// so the reads cannot conflict; they still never panic.
fn active_tab(state: &Rc<RefCell<AppState>>) -> Option<u64> {
    let portable = crate::reentry::read(state, |state| Rc::clone(&state.portable))?;
    crate::reentry::read(&portable, |app| {
        app.active_tab().map(crate::tabs::TabId::get)
    })
    .flatten()
}

/// .NET `Reload_Click`: re-read and re-render the active document; on
/// failure the previous document stays.
fn reload_active(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let Some(active) = active_tab(&state) else {
        return;
    };
    let path = {
        let mut state = state.borrow_mut();
        let Some(path) = state
            .chrome
            .locations
            .get(&active)
            .map(|location| location.path().to_path_buf())
        else {
            return;
        };
        state.chrome.reloading.insert(active);
        path
    };
    start_render(hwnd, &state, active, path);
    // split: the right pane's document follows a reload too.
    super::split::reload_pane(hwnd, &state);
    refresh_status(&state);
}

/// Back or forward within the tab's history (.NET `Back_Click`,
/// `Forward_Click`), across documents (`links`).
fn history_step(hwnd: HWND, back: bool) {
    links::history_step(hwnd, back);
}

fn scroll_tab(state: &Rc<RefCell<AppState>>, tab: u64, fragment: Option<&str>) {
    if let Some(session) = take_session(state) {
        if let Some(host) = session.host(tab) {
            let _ = host.scroll_to_anchor(fragment);
        }
        restore_session(state, session);
    }
}

/// .NET `OutlineItem_Click`: the same document at the heading's anchor.
fn outline_jump(hwnd: HWND, index: usize) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let Some(active) = active_tab(&state) else {
        return;
    };
    let target = {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        let slug = chrome
            .outlines
            .get(&active)
            .and_then(|(_, entries)| entries.get(index))
            .map(|entry| entry.slug.clone());
        match (slug, chrome.locations.get_mut(&active)) {
            (Some(slug), Some(location)) => location.navigate_to_anchor(&slug).then_some(slug),
            _ => None,
        }
    };
    if let Some(slug) = target {
        scroll_tab(&state, active, Some(&slug));
    }
    sync_ui(hwnd);
}

/// .NET `OpenDocumentInTabAsync(path)` from the recent list, the tree and
/// a repository README: a missing file is reported; an open document is
/// selected and scrolled to its top; otherwise a new tab opens.
pub(super) fn open_or_select(hwnd: HWND, path: PathBuf) {
    open_at(hwnd, path, None);
}

/// `open_or_select`, then the heading `fragment` (a search result, FTS-8):
/// an open document is selected and scrolled to it; a new tab opens there.
/// Reading progress is not resumed for a document opened this way.
fn open_at(hwnd: HWND, path: PathBuf, fragment: Option<String>) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let mut state = state.borrow_mut();
    let chrome = &mut state.chrome;
    if let Err(error) = check_document_path(&path.to_string_lossy()) {
        chrome.diagnostic(
            format!("Unable to open document: {error}"),
            DiagnosticSeverity::Error,
        );
        return;
    }
    // The existence check can block on an offline share.
    let started = chrome.link.spawn("marknexia-open-check", move || {
        // input: identification-only QoS open, after the gate above.
        let exists = crate::documents::probe_is_file(&path);
        Some(WorkerResult::OpenChecked {
            path,
            exists,
            fragment,
        })
    });
    if !started {
        chrome.diagnostic(
            "Unable to open document: the file check could not start.",
            DiagnosticSeverity::Error,
        );
    }
}

/// The rest of `open_or_select` once the file is known to exist: an open
/// document is selected and scrolled to its top; otherwise a new tab opens.
fn finish_open(hwnd: HWND, path: PathBuf, exists: bool, fragment: Option<String>) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    if !exists {
        state.borrow_mut().chrome.diagnostic(
            format!("File not found: {}", path.display()),
            DiagnosticSeverity::Error,
        );
        return;
    }
    let existing = {
        let state = state.borrow();
        state
            .chrome
            .locations
            .iter()
            .find(|(_, location)| same_document_path(location.path(), &path))
            .map(|(tab, _)| *tab)
    };
    let open_tabs: Vec<u64> = {
        let portable = Rc::clone(&state.borrow().portable);
        portable
            .borrow()
            .tabs()
            .tabs()
            .iter()
            .map(|tab| tab.id().get())
            .collect()
    };
    match existing.filter(|tab| open_tabs.contains(tab)) {
        Some(tab) => {
            {
                let mut state = state.borrow_mut();
                let chrome = &mut state.chrome;
                // .NET adds the path again; only a document that rendered.
                if chrome.outlines.contains_key(&tab) {
                    chrome.add_recent(&path);
                }
            }
            if !select_tab_id(hwnd, tab, false) {
                // The worker result can arrive in a nested pump while the
                // WebView session is checked out (a WebView2 call in
                // progress, slower on ARM64); the switch then fails and was
                // dropped. Apply it from the message loop once the session
                // is back, as for a deferred UIA selection.
                let id = state
                    .borrow()
                    .portable
                    .borrow()
                    .tabs()
                    .tabs()
                    .iter()
                    .find_map(|candidate| (candidate.id().get() == tab).then(|| candidate.id()));
                if let Some(id) = id {
                    super::input::defer_automation_select(id);
                }
            }
            let changed = state
                .borrow_mut()
                .chrome
                .locations
                .get_mut(&tab)
                .is_some_and(|location| location.navigate_to(fragment.as_deref()));
            if fragment.is_some() {
                // A search result: always show its heading, also when the
                // location did not change (the reader may have scrolled).
                links::scroll_location(&state, tab, fragment.as_deref(), 0);
            } else if changed {
                scroll_tab(&state, tab, None);
            }
            sync_ui(hwnd);
        }
        None => {
            if let Some(fragment) = fragment {
                state.borrow_mut().chrome.search_open = Some((path.clone(), fragment));
            }
            open_document(hwnd, path);
            // `note_render` took it, unless the document did not render.
            state.borrow_mut().chrome.search_open = None;
        }
    }
}

/// .NET `OpenRepositoryFolderAsync`: the folder passes the root gate here;
/// its existence and README are checked on a worker.
pub(super) fn open_repository(hwnd: HWND, folder: &Path) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let mut state = state.borrow_mut();
    let chrome = &mut state.chrome;
    if let Err(error) = GatedPath::new(&folder.to_string_lossy()) {
        chrome.diagnostic(
            format!("{}", ScanError::InvalidRoot(error)),
            DiagnosticSeverity::Error,
        );
        return;
    }
    let folder = folder.to_path_buf();
    let started = chrome.link.spawn("marknexia-folder-check", move || {
        // input: identification-only QoS opens, after the gates.
        let exists = crate::documents::probe_is_dir(&folder);
        let readme = folder.join("README.md");
        let readme = (exists
            && check_document_path(&readme.to_string_lossy()).is_ok()
            && crate::documents::probe_is_file(&readme))
        .then_some(readme);
        Some(WorkerResult::FolderChecked {
            folder,
            exists,
            readme,
        })
    });
    if !started {
        chrome.diagnostic(REPOSITORY_LOAD_FAILED, DiagnosticSeverity::Warning);
    }
}

fn finish_open_repository(hwnd: HWND, folder: &Path, exists: bool, readme: Option<PathBuf>) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    if !exists {
        state.borrow_mut().chrome.diagnostic(
            format!("Folder not found: {}", folder.display()),
            DiagnosticSeverity::Error,
        );
        return;
    }
    // With library folders, "Open repository" adds the folder to the
    // library (LIB-6); the README still opens.
    let library_mode = state.borrow().chrome.library_active();
    if library_mode {
        library::add_folder(hwnd, folder);
        if let Some(readme) = readme {
            finish_open(hwnd, readme, true, None);
        }
        return;
    }
    let (selector, portable) = {
        let mut state = state.borrow_mut();
        let selector = state.controls.map(|c| c.sidebar);
        let portable = Rc::clone(&state.portable);
        let chrome = &mut state.chrome;
        let root = folder.to_string_lossy().into_owned();
        // A detection still running for an earlier document must not
        // replace the chosen folder.
        chrome.cancel_root_detection();
        chrome.repository_root = Some(folder.to_path_buf());
        chrome.save(|settings| {
            settings.repository_root = Some(root.clone());
            settings.sidebar_mode = 1;
        });
        if let Some(error) = settings_bridge::add_recent_folder(chrome.store.as_mut(), &root) {
            chrome.diagnostics.show(error, DiagnosticSeverity::Warning);
        }
        chrome.start_tree(folder);
        chrome.mode = SidebarMode::Repository;
        (selector, portable)
    };
    // .NET opens the pane without saving `IsSidebarOpen`.
    portable.borrow_mut().set_sidebar_visible(true);
    if let Some(selector) = selector {
        sidebar::select_mode(selector, SidebarMode::Repository);
    }
    relayout(hwnd, &state);
    if let Some(readme) = readme {
        finish_open(hwnd, readme, true, None);
    }
    sync_ui(hwnd);
}

fn relayout(hwnd: HWND, state: &Rc<RefCell<AppState>>) {
    let dpi = state.borrow().window_dpi;
    reflow(hwnd, dpi);
}

fn set_mode(hwnd: HWND, mode: SidebarMode) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        if chrome.mode == mode {
            return;
        }
        chrome.mode = mode;
        if let Some(value) = mode.setting_value() {
            chrome.save(|settings| settings.sidebar_mode = value);
        }
        if mode == SidebarMode::Recent {
            chrome.recent_dirty = true;
        }
    }
    relayout(hwnd, &state);
    sync_ui(hwnd);
}

/// .NET `ToggleSidebar_Click`: toggles and saves `IsSidebarOpen`.
fn toggle_sidebar(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let portable = Rc::clone(&state.borrow().portable);
    let visible = !portable.borrow().sidebar_visible();
    portable.borrow_mut().set_sidebar_visible(visible);
    state
        .borrow_mut()
        .chrome
        .save(|settings| settings.is_sidebar_open = visible);
    relayout(hwnd, &state);
}

/// .NET `RemoteAssetsMenuItem_Click`.
fn toggle_remote_assets(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        let enabled = !chrome.allow_remote_assets;
        chrome.allow_remote_assets = enabled;
        chrome.save(|settings| settings.allow_remote_assets = enabled);
        chrome.diagnostic(remote_assets_notice(enabled), DiagnosticSeverity::Info);
    }
    reload_active(hwnd);
    sync_ui(hwnd);
}

/// View > Render text diagrams (Rust edition only, TDG-8): saves the
/// setting and reloads the active document, like the remote-images toggle.
fn toggle_text_diagrams(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    {
        let mut state = state.borrow_mut();
        let chrome = &mut state.chrome;
        let enabled = !chrome.render_text_diagrams;
        chrome.render_text_diagrams = enabled;
        chrome.save(|settings| settings.render_text_diagrams = enabled);
        chrome.diagnostic(text_diagrams_notice(enabled), DiagnosticSeverity::Info);
    }
    reload_active(hwnd);
    sync_ui(hwnd);
}

/// File > Collections (COL-5) at `section`, with no borrow held (a nested
/// modal loop). A second request while a dialog is open is ignored.
fn show_library_at(hwnd: HWND, section: super::library_page::Section) {
    if HELP_DIALOG_OPEN.with(|open| open.replace(true)) {
        return;
    }
    bookmarks::show_library(hwnd, section);
    HELP_DIALOG_OPEN.with(|open| open.set(false));
}

/// Settings > Reading preferences (RP-7), with no borrow held (a nested
/// modal loop). OK saves the choices; the theme goes through
/// [`set_theme`], the reading choices apply to the open documents at once.
fn show_preferences(hwnd: HWND) {
    let Some(current) = state_of(hwnd).map(|state| {
        let state = state.borrow();
        let theme = state.portable.borrow().theme();
        preferences::Choices {
            theme,
            reading: state.chrome.reading,
        }
    }) else {
        return;
    };
    if HELP_DIALOG_OPEN.with(|open| open.replace(true)) {
        return;
    }
    // No state reference is held across the modal loop.
    let chosen = preferences::show(hwnd, current);
    HELP_DIALOG_OPEN.with(|open| open.set(false));
    let (Some(chosen), Some(state)) = (chosen, state_of(hwnd)) else {
        return;
    };
    if chosen.reading != current.reading {
        {
            let mut state = state.borrow_mut();
            let chrome = &mut state.chrome;
            chrome.reading = chosen.reading;
            chrome.save(|settings| settings.reading = chosen.reading);
        }
        refresh_reading(hwnd);
    }
    if chosen.theme != current.theme {
        set_theme(hwnd, chosen.theme);
    }
    sync_ui(hwnd);
}

/// Puts the current reading style into every loaded document (RP-8): no
/// reload, so the scroll position and the find state stay. A document
/// that is still loading was rendered with the preferences of its render
/// start; the next render uses the new ones.
pub(super) fn refresh_reading(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    // Setting broadcasts may arrive inside a nested pump or a modal loop:
    // the refresh then runs from the tail of the message loop.
    if !super::shell_free(&state) || state.borrow().webview_checked_out {
        super::input::defer_reading();
        return;
    }
    let (tabs, reading) = {
        let state = state.borrow();
        (
            state.chrome.locations.keys().copied().collect::<Vec<_>>(),
            state.chrome.reading(),
        )
    };
    // Spec 3.9: the chrome's motion follows "Reduce motion" and the
    // Windows animation setting (UI-58).
    let allowed = super::anim::motion_allowed(super::animations_enabled(), reading.reduce_motion);
    let was_allowed = super::anim::allowed();
    super::anim::set_allowed(allowed);
    if was_allowed && !allowed {
        // A layout transition that was cut short ends in the final layout.
        // SAFETY: plain query of this thread's window.
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) }.max(96);
        super::reflow(hwnd, dpi);
    }
    if let Some(session) = take_session(&state) {
        for tab in tabs {
            if let Some(host) = session.host(tab) {
                let _ = host.set_reading_style(&reading);
            }
        }
        restore_session(&state, session);
    }
}

/// .NET `ThemeSelector_SelectionChanged`.
fn set_theme(hwnd: HWND, theme: ThemePreference) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let portable = Rc::clone(&state.borrow().portable);
    if portable.borrow().theme() == theme {
        return;
    }
    portable.borrow_mut().set_theme(theme);
    state
        .borrow_mut()
        .chrome
        .save(|settings| settings.theme = to_stored(theme));
    update_theme(hwnd);
    relayout(hwnd, &state);
    reload_active(hwnd);
    // The start page follows the theme too.
    super::rerender_shell_pages(hwnd);
}

/// Splitter drag start (.NET `SidebarResizeHandle_PointerPressed`).
pub(super) fn begin_sidebar_drag(hwnd: HWND) {
    // A press while an outer frame holds the state starts no drag (the
    // splitter keeps its capture until the release, which ends nothing).
    if state_of(hwnd).is_some_and(|state| !super::shell_free(&state)) {
        return;
    }
    let visible = state_of(hwnd).is_some_and(|state| {
        let portable = Rc::clone(&state.borrow().portable);
        portable.borrow().sidebar_visible()
    });
    // The compact pane keeps the .NET length (its handle is hidden).
    with_chrome(hwnd, |chrome| {
        chrome.dragging = visible && chrome.compact != Some(true);
    });
    drag_sidebar(hwnd);
}

/// .NET `UpdateSidebarWidth`: the pane width follows the pointer.
pub(super) fn drag_sidebar(hwnd: HWND) {
    // Moves while an outer frame holds the state are ignored; the next move
    // continues the drag from the pointer position.
    let Some(state) = state_of(hwnd).filter(|state| super::shell_free(state)) else {
        return;
    };
    let (dragging, dpi, window_dpi) = {
        let state = state.borrow();
        (state.chrome.dragging, state.dpi, state.window_dpi)
    };
    if !dragging {
        return;
    }
    let mut point = windows::Win32::Foundation::POINT::default();
    // SAFETY: point conversion for this thread's own window.
    let converted = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).is_ok()
            && windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point).as_bool()
    };
    if !converted {
        return;
    }
    let width = clamp_sidebar_width(f64::from(point.x) * 96.0 / f64::from(dpi.max(1)));
    let changed = {
        let mut state = state.borrow_mut();
        let changed = sidebar_width_dip(state.chrome.sidebar_width) != sidebar_width_dip(width);
        state.chrome.sidebar_width = width;
        changed
    };
    if changed {
        reflow(hwnd, window_dpi);
    }
}

/// .NET `StopSidebarResize`: saves the width.
pub(super) fn end_sidebar_drag(hwnd: HWND) {
    if state_of(hwnd).is_some_and(|state| !super::shell_free(&state)) {
        // Never left dragging: the end runs from the message loop.
        super::input::defer_sidebar_drag_end();
        return;
    }
    with_chrome(hwnd, |chrome| {
        if chrome.dragging {
            chrome.dragging = false;
            let width = chrome.sidebar_width;
            chrome.save(|settings| settings.sidebar_width = width);
        }
    });
}

/// Keyboard resize on the focused splitter; saved after each step.
pub(super) fn resize_sidebar_by_key(hwnd: HWND, step: SidebarResize) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    if !super::shell_free(&state) {
        super::input::defer_sidebar_key(step);
        return;
    }
    let (portable, compact) = {
        let state = state.borrow();
        (
            Rc::clone(&state.portable),
            state.chrome.compact == Some(true),
        )
    };
    if compact || !portable.borrow().sidebar_visible() {
        return;
    }
    let dpi = {
        let mut state = state.borrow_mut();
        let width = resize_sidebar(state.chrome.sidebar_width, step);
        state.chrome.sidebar_width = width;
        state.chrome.save(|settings| settings.sidebar_width = width);
        state.window_dpi
    };
    reflow(hwnd, dpi);
}

pub(super) fn apply_worker_results(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    let results: Vec<WorkerResult> = state.borrow().chrome.worker_results.try_iter().collect();
    for result in results {
        // Opening continues outside the borrow: it selects tabs, starts
        // renders and talks to WebView2.
        match result {
            WorkerResult::OpenChecked {
                path,
                exists,
                fragment,
            } => {
                finish_open(hwnd, path, exists, fragment);
                continue;
            }
            WorkerResult::FolderChecked {
                folder,
                exists,
                readme,
            } => {
                finish_open_repository(hwnd, &folder, exists, readme);
                continue;
            }
            // The dialogs run nested modal loops: they run as chrome actions
            // after this batch, so the modal pump never re-enters it.
            WorkerResult::Troubleshooting(facts) => {
                queue_action(ChromeAction::ShowTroubleshooting(facts));
                continue;
            }
            WorkerResult::Sbom(result) => {
                queue_action(ChromeAction::ShowSbom(result));
                continue;
            }
            WorkerResult::Update(result) => {
                updater::deliver(result);
                continue;
            }
            WorkerResult::LinkResolved {
                tab,
                epoch,
                generation,
                intent,
            } => {
                links::finish_link(hwnd, tab, epoch, generation, &intent);
                continue;
            }
            result => apply_worker_result(&mut state.borrow_mut().chrome, result),
        }
    }
    sync_ui(hwnd);
}

fn apply_worker_result(chrome: &mut ChromeState, result: WorkerResult) {
    match result {
        WorkerResult::Tree { generation, result }
            if generation == chrome.tree_generation && !chrome.library_active() =>
        {
            chrome.tree_cancel = None;
            match result {
                Ok(arena) => {
                    if arena.incomplete() {
                        chrome
                            .diagnostics
                            .show(REPOSITORY_INCOMPLETE_NOTICE, DiagnosticSeverity::Warning);
                    }
                    chrome.install_tree(arena);
                }
                Err(ScanError::Cancelled) => {}
                Err(_) => chrome
                    .diagnostics
                    .show(REPOSITORY_LOAD_FAILED, DiagnosticSeverity::Warning),
            }
        }
        WorkerResult::Filtered {
            generation,
            tree_generation,
            view,
        } if generation == chrome.filter_generation
            && tree_generation == chrome.tree_generation =>
        {
            chrome.filter_announce = Some(tree_filter::match_summary(view.matches, view.truncated));
            // Every folder of the view is filled: expanding one inserts
            // nothing more.
            chrome.tree_populated = view.folder_indices().collect();
            chrome.filter_view = Some(view);
            chrome.tree_dirty = true;
        }
        WorkerResult::LibraryRoot { id, tree } => chrome.apply_library_root(id, tree),
        WorkerResult::DetectedRoot(root) => {
            chrome.detecting_root = false;
            chrome.root_cancel = None;
            // .NET: the first document with a repository sets the root
            // when none is open, and saves it. The library replaces the
            // single repository while it has folders.
            if chrome.repository_root.is_none()
                && !chrome.library_active()
                && let Some(root) = root
            {
                let text = root.to_string_lossy().into_owned();
                chrome.repository_root = Some(root.clone());
                chrome.save(|settings| settings.repository_root = Some(text));
                chrome.start_tree(&root);
                // The path row of the open document follows the root.
                chrome.post(ChromeAction::Sync);
            }
        }
        WorkerResult::RootChecked { root, exists } => {
            if !exists {
                chrome.save(|settings| settings.repository_root = None);
            } else if chrome.repository_root.is_none() && !chrome.library_active() {
                chrome.repository_root = Some(root.clone());
                chrome.start_tree(&root);
            }
        }
        WorkerResult::Recent {
            generation,
            visible,
        } if generation == chrome.recent_generation => {
            chrome.shown_recent = visible;
            chrome.recent_fill = true;
        }
        WorkerResult::Revealed(Err(error)) => {
            chrome.diagnostic(reveal_failed_notice(&error), DiagnosticSeverity::Warning)
        }
        WorkerResult::DataFolderOpened(Err(_)) => {
            chrome.diagnostic(TROUBLESHOOTING_FAILED, DiagnosticSeverity::Warning);
        }
        WorkerResult::ExternalOpened(Err(error)) => links::external_failed(chrome, &error),
        WorkerResult::Tree { .. }
        | WorkerResult::Filtered { .. }
        | WorkerResult::Recent { .. }
        | WorkerResult::OpenChecked { .. }
        | WorkerResult::FolderChecked { .. }
        | WorkerResult::Troubleshooting(_)
        | WorkerResult::Sbom(_)
        | WorkerResult::Update(_)
        | WorkerResult::Revealed(Ok(()))
        | WorkerResult::DataFolderOpened(Ok(()))
        | WorkerResult::LinkResolved { .. }
        | WorkerResult::ExternalOpened(Ok(())) => {}
    }
}

/// The tree root and its children, copied for filling the control.
type TreeSnapshot = (TreeNode, Vec<(usize, TreeNode)>);

/// What to put into the tree control.
enum TreeFill {
    /// The unfiltered tree (`None`: no repository).
    Full(Option<TreeSnapshot>),
    /// The tree reduced by the filter box, every folder filled. The flag
    /// is true for a library tree (entry 0 is the hidden container).
    Filtered(Vec<FilterEntry>, bool),
    /// The library folders, as top-level items.
    Library(Vec<(usize, TreeNode)>),
}

/// Gives the chrome controls their accessible names. List boxes, tree
/// views, combo boxes and tab controls take their MSAA/UIA name from a
/// preceding label, not their window text, so the names are set as
/// dynamic annotations (`IAccPropServices`). The diagnostics message is an
/// owner-drawn static, which oleacc would report as a graphic: its role is
/// set to static text. Runs after the STA is entered; without COM the
/// controls keep the platform defaults.
fn annotate_controls(state: &Rc<RefCell<AppState>>) {
    let (controls, shell) = {
        let state = state.borrow();
        (state.chrome.controls, state.controls)
    };
    let Some(controls) = controls else {
        return;
    };
    // SAFETY: in-process COM object created on the UI thread's STA.
    let Ok(names) = (unsafe {
        CoCreateInstance::<_, IAccPropServices>(&CAccPropServices, None, CLSCTX_INPROC_SERVER)
    }) else {
        return;
    };
    let mut named = vec![
        (controls.sidebar.outline, SidebarMode::Outline.list_name()),
        (controls.sidebar.tree, SidebarMode::Repository.list_name()),
        (controls.sidebar.recent, SidebarMode::Recent.list_name()),
        (controls.sidebar.splitter, "Resize sidebar"),
        (controls.sidebar.filter, "Filter repository files"),
        (controls.toolbar.theme, "Theme"),
    ];
    if let Some(shell) = shell {
        named.push((shell.sidebar, "Sidebar view"));
        // An edit control is named by a preceding label, which the find bar
        // has none of (.NET `SearchInputBox` name).
        named.push((shell.find, "Find in document"));
    }
    for (window, name) in named {
        set_accessible_name(&names, window, name);
    }
    for label in [
        controls.sidebar.outline_label,
        controls.sidebar.tree_label,
        controls.sidebar.recent_label,
        controls.sidebar.filter_label,
    ] {
        // The list carries the name; its label is not a separate element.
        for property in [
            IsControlElement_Property_GUID,
            IsContentElement_Property_GUID,
        ] {
            // SAFETY: as above; the VARIANT outlives the call.
            let _ = unsafe {
                names.SetHwndProp(
                    label,
                    OBJID_CLIENT.0 as u32,
                    CHILDID_SELF,
                    property,
                    &VARIANT::from(false),
                )
            };
        }
    }
    state.borrow_mut().chrome.names = Some(names);
}

fn set_accessible_name(names: &IAccPropServices, window: HWND, name: &str) {
    let text = wide(name);
    // The MSAA name and the UI Automation Name (direct annotation of UIA
    // properties, Windows 8 and later).
    for property in [PROPID_ACC_NAME, Name_Property_GUID] {
        // SAFETY: the buffer is NUL-terminated and outlives the call
        // (oleacc copies it); no callback into the shell.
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
}

/// Brings every chrome control in line with the state. Lists are refilled
/// only when their content changed.
fn sync_ui(hwnd: HWND) {
    let Some(state) = state_of(hwnd) else {
        return;
    };
    // Reached re-entrantly (a message pumped while a caller holds the shell
    // state or the portable state mutably), the sync runs again from the
    // queue instead of panicking on the busy borrow.
    if !crate::reentry::is_free_nested(&state, |state| &*state.portable) {
        queue_action(ChromeAction::Sync);
        return;
    }
    let active = active_tab(&state);
    let portable = Rc::clone(&state.borrow().portable);
    let theme = portable.borrow().theme();
    struct Snapshot {
        controls: Option<ChromeControls>,
        selector: Option<HWND>,
        outline: Option<Vec<OutlineEntry>>,
        recent: Option<Vec<String>>,
        tree: Option<TreeFill>,
        back: bool,
        forward: bool,
        reload: bool,
        remote: bool,
        text_diagrams: bool,
        mode: SidebarMode,
        header: String,
        /// The path row to show, when it changed (`Some(None)`: none).
        breadcrumb: Option<Option<Breadcrumb>>,
        names: Option<IAccPropServices>,
        filter_announce: Option<String>,
        diagnostic: Option<String>,
        announce: Option<String>,
        severity: Option<&'static str>,
        tree_generation: u32,
        relayout: bool,
        copy_anchor: bool,
        reveal: bool,
        /// The active document, for the library menu items (COL-1).
        active_path: Option<PathBuf>,
    }
    let mut open_tabs: BTreeSet<u64> = portable
        .borrow()
        .tabs()
        .tabs()
        .iter()
        .map(|tab| tab.id().get())
        .collect();
    // split: the right pane's document is kept while the window is split.
    if state.try_borrow().is_ok_and(|state| state.split.enabled()) {
        open_tabs.insert(crate::split::PANE_TAB_ID);
    }
    let snapshot = {
        let Ok(mut state_ref) = state.try_borrow_mut() else {
            return;
        };
        let selector = state_ref.controls.map(|c| c.sidebar);
        let chrome = &mut state_ref.chrome;
        // Forget closed tabs (tab ids are never reused).
        chrome.locations.retain(|tab, _| open_tabs.contains(tab));
        chrome.outlines.retain(|tab, _| open_tabs.contains(tab));
        chrome.reloading.retain(|tab| open_tabs.contains(tab));
        chrome.pending_scroll.retain(|tab| open_tabs.contains(tab));
        chrome.search_tabs.retain(|tab| open_tabs.contains(tab));
        chrome.navigating.retain(|tab, _| open_tabs.contains(tab));
        chrome.pending_top.retain(|tab, _| open_tabs.contains(tab));
        let outline_key = active.map(|tab| {
            (
                tab,
                chrome
                    .outlines
                    .get(&tab)
                    .map_or(0, |(generation, _)| *generation),
            )
        });
        let outline = (outline_key != chrome.shown_outline).then(|| {
            chrome.shown_outline = outline_key;
            active
                .and_then(|tab| chrome.outlines.get(&tab))
                .map(|(_, entries)| entries.clone())
                .unwrap_or_default()
        });
        if chrome.recent_dirty {
            chrome.start_recent_listing();
        }
        let recent = std::mem::take(&mut chrome.recent_fill).then(|| chrome.shown_recent.clone());
        let tree = chrome.tree_dirty.then(|| {
            chrome.tree_dirty = false;
            // Only the low 32 bits travel in item lParams.
            chrome.tree_shown = chrome.tree_generation as u32;
            if let Some(view) = &chrome.filter_view {
                return TreeFill::Filtered(view.entries.clone(), chrome.tree.is_library());
            }
            if chrome.tree.is_library() {
                return TreeFill::Library(
                    chrome
                        .tree
                        .library_roots()
                        .iter()
                        .filter_map(|index| chrome.tree.node(*index).map(|n| (*index, n.clone())))
                        .collect(),
                );
            }
            TreeFill::Full(chrome.tree.root().map(|root| {
                let children = root
                    .children
                    .iter()
                    .filter_map(|index| chrome.tree.node(*index).map(|n| (*index, n.clone())))
                    .collect();
                (root.clone(), children)
            }))
        });
        let tree_header = if chrome.tree.is_library() {
            crate::chrome_model::library_header(chrome.tree.incomplete())
        } else {
            repository_header(chrome.tree.incomplete())
        };
        let header = match (chrome.mode, &chrome.filter_view) {
            (SidebarMode::Repository, Some(view)) => view.heading(tree_header),
            (SidebarMode::Repository, None) => tree_header.to_owned(),
            (mode, _) => mode.header().to_owned(),
        };
        // The path row of the active document: inside the repository it
        // shows the folders, outside only the file name.
        let library_mode = chrome.library_active();
        let breadcrumb = chrome.active_location(active).map(|location| {
            // The library folder (or the open repository) that holds the
            // document; the first crumb names it in library mode.
            let root = chrome
                .link_root(location.path())
                .map(|root| root.to_string_lossy().into_owned());
            let label = root
                .as_deref()
                .filter(|_| library_mode)
                .map(|root| crate::chrome_model::root_folder_name(Path::new(root)));
            crate::breadcrumb::breadcrumb_labelled(
                root.as_deref(),
                &location.path().to_string_lossy(),
                label.as_deref().unwrap_or(crate::breadcrumb::ROOT_LABEL),
            )
        });
        let breadcrumb_update = (breadcrumb != chrome.breadcrumb).then(|| breadcrumb.clone());
        if let Some(changed) = &breadcrumb_update {
            chrome.breadcrumb.clone_from(changed);
        }
        let open = chrome.diagnostics.is_open();
        let diagnostic = chrome
            .diagnostics
            .current()
            .map(crate::chrome_model::DiagnosticMessage::accessible_name);
        // Announce each new message once.
        let announce = diagnostic
            .as_ref()
            .filter(|text| chrome.announced.as_ref() != Some(*text))
            .cloned();
        chrome.announced.clone_from(&diagnostic);
        let active_path = chrome
            .active_location(active)
            .map(|location| location.path().to_path_buf());
        let location = chrome.active_location(active);
        Snapshot {
            controls: chrome.controls,
            selector,
            outline,
            recent,
            tree,
            back: location.is_some_and(TabLocation::can_go_back),
            forward: location.is_some_and(TabLocation::can_go_forward),
            reload: location.is_some(),
            remote: chrome.allow_remote_assets,
            text_diagrams: chrome.render_text_diagrams,
            mode: chrome.mode,
            header,
            breadcrumb: breadcrumb_update,
            names: chrome.names.clone(),
            filter_announce: chrome.filter_announce.take(),
            diagnostic,
            announce,
            severity: chrome
                .diagnostics
                .current()
                .map(crate::chrome_model::DiagnosticMessage::severity_label),
            tree_generation: chrome.tree_shown,
            relayout: open != chrome.diagnostics_laid_out,
            // The row buttons act on the selected row of a non-empty list.
            copy_anchor: active
                .and_then(|tab| chrome.outlines.get(&tab))
                .is_some_and(|(_, entries)| !entries.is_empty()),
            reveal: chrome.tree.root().is_some(),
            active_path,
        }
    };
    let Some(controls) = snapshot.controls else {
        return;
    };
    if let Some(entries) = snapshot.outline {
        sidebar::fill_outline(controls.sidebar.outline, &entries);
    }
    refresh_outline_current(hwnd);
    if let Some(paths) = snapshot.recent {
        sidebar::fill_recent(controls.sidebar.recent, &paths);
    }
    match snapshot.tree {
        Some(TreeFill::Full(tree)) => sidebar::fill_tree(
            controls.sidebar.tree,
            snapshot.tree_generation,
            tree.as_ref().map(|(root, children)| {
                (
                    root,
                    children
                        .iter()
                        .map(|(index, node)| (*index, node))
                        .collect(),
                )
            }),
        ),
        Some(TreeFill::Filtered(entries, library)) => {
            sidebar::fill_filtered_tree(
                controls.sidebar.tree,
                snapshot.tree_generation,
                &entries,
                library,
            );
        }
        Some(TreeFill::Library(roots)) => sidebar::fill_library_tree(
            controls.sidebar.tree,
            snapshot.tree_generation,
            roots.iter().map(|(index, node)| (*index, node)).collect(),
        ),
        None => {}
    }
    // SAFETY: enable state, menu check and combo selection of this thread's
    // own controls; no borrow is held.
    unsafe {
        let _ = EnableWindow(controls.toolbar.back, snapshot.back);
        let _ = EnableWindow(controls.toolbar.forward, snapshot.forward);
        let _ = EnableWindow(controls.toolbar.reload, snapshot.reload);
        let _ = EnableWindow(controls.sidebar.copy_anchor, snapshot.copy_anchor);
        let _ = EnableWindow(controls.sidebar.reveal, snapshot.reveal);
        if let Some(menu) = controls.menu {
            let check = if snapshot.remote {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            CheckMenuItem(menu, MENU_REMOTE_ASSETS as u32, (MF_BYCOMMAND | check).0);
            let check = if snapshot.text_diagrams {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            CheckMenuItem(menu, MENU_TEXT_DIAGRAMS as u32, (MF_BYCOMMAND | check).0);
            let zoom = crate::zoom::percent();
            for (position, step) in marknexia_files::shell_store::ZOOM_STEPS.iter().enumerate() {
                let check = if *step == zoom {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
                CheckMenuItem(
                    menu,
                    (MENU_ZOOM_STEP_FIRST + position) as u32,
                    (MF_BYCOMMAND | check).0,
                );
            }
        }
    }
    if let Some(menu) = controls.menu {
        bookmarks::sync_menu(menu, snapshot.active_path.as_deref());
    }
    // D-5: the Favorite toggle follows the menu check (Ctrl+D, the menu or
    // the toggle itself).
    crumbs::sync_toggles(
        &controls.breadcrumb,
        Some(bookmarks::is_favorite(snapshot.active_path.as_deref())),
        None,
    );
    send(controls.toolbar.theme, CB_SETCURSEL, theme_index(theme), 0);
    if let Some(selector) = snapshot.selector {
        sidebar::select_mode(selector, snapshot.mode);
    }
    set_text(controls.sidebar.header, &snapshot.header);
    set_text(
        controls.diagnostics.text,
        snapshot.diagnostic.as_deref().unwrap_or(""),
    );
    set_text(controls.diagnostics.icon, snapshot.severity.unwrap_or(""));
    // SAFETY: repaint requests for children of this thread.
    unsafe {
        let _ = InvalidateRect(Some(controls.diagnostics.icon), None, true);
        let _ = InvalidateRect(Some(controls.diagnostics.text), None, true);
        let _ = InvalidateRect(Some(controls.diagnostics.close), None, true);
    }
    // The card around them follows the severity (spec 5.8).
    super::invalidate_sheet_rows(hwnd);
    // The path row: texts and accessible names first, then the layout
    // places the buttons (and opens or closes the row).
    let breadcrumb_changed = snapshot.breadcrumb.is_some();
    if let Some(model) = snapshot.breadcrumb {
        let names = crumbs::apply_text(&controls.breadcrumb, &model.unwrap_or_default());
        if let Some(services) = &snapshot.names {
            for (window, name) in names {
                set_accessible_name(services, window, &name);
            }
        }
    }
    if snapshot.relayout || breadcrumb_changed {
        relayout(hwnd, &state);
    }
    if let Some(text) = snapshot.announce {
        diagnostics::announce(controls.diagnostics.text, &text);
    }
    if let Some(text) = snapshot.filter_announce {
        diagnostics::announce(controls.diagnostics.text, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Control ids are AutomationIds and `WM_COMMAND` sources: every
    /// shell child needs its own (the brand ids once collided with the
    /// runtime state's 2030 to 2033).
    #[test]
    fn shell_control_ids_are_unique() {
        let mut ids = vec![
            ID_FILTER,
            ID_FILTER_LABEL,
            super::crumbs::ID_CRUMB_FIRST,
            super::crumbs::ID_CRUMB_FIRST + 1,
            super::crumbs::ID_CRUMB_FIRST + 2,
            super::crumbs::ID_CRUMB_FIRST + 3,
            super::crumbs::ID_CRUMB_FIRST + 4,
            super::crumbs::ID_CRUMB_FIRST + 5,
            super::crumbs::ID_CRUMB_FIRST + 6,
            super::crumbs::ID_CRUMB_DOCUMENT,
            super::crumbs::ID_FAVORITE_TOGGLE,
            super::crumbs::ID_SIDE_BY_SIDE_TOGGLE,
            super::super::COMMAND_OPEN_ID,
            ID_SELECTOR,
            ID_TOGGLE_SIDEBAR,
            ID_BACK,
            ID_FORWARD,
            ID_RELOAD,
            ID_OPEN_FOLDER,
            ID_THEME_LABEL,
            ID_THEME,
            ID_FIND,
            ID_SIDEBAR_HEADER,
            ID_OUTLINE,
            ID_TREE,
            ID_RECENT,
            ID_SPLITTER,
            ID_OUTLINE_LABEL,
            ID_TREE_LABEL,
            ID_RECENT_LABEL,
            ID_COPY_ANCHOR,
            ID_REVEAL,
            ID_DIAGNOSTIC_TEXT,
            ID_DIAGNOSTIC_CLOSE,
            ID_DIAGNOSTIC_ICON,
            ID_BRAND_NAME,
            ID_BRAND_TAGLINE,
            super::super::runtime::ID_RUNTIME_TEXT,
            super::super::runtime::ID_RUNTIME_INSTALL,
            super::super::runtime::ID_RUNTIME_CANCEL,
            super::super::runtime::ID_RUNTIME_LINK,
        ];
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "duplicate shell control ids");
    }
}
