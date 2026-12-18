#![cfg(windows)]

//! Native gate for favorites, section bookmarks, the library and the home
//! page (COL-1 to COL-6 in `compat/decisions/library-and-home.md`):
//!
//! * File > Favorite document and File > Bookmark this section save to the
//!   isolated `library.json`;
//! * File > Library shows a dialog whose controls are named for UI
//!   Automation, lists the open document, has full-size rows and buttons,
//!   and closes through its Close button;
//! * the home page (the start tab without files) has action links and the
//!   favorites: "Open collections" shows the dialog and a favorite opens
//!   its document in place of the start page.
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an interactive
//! desktop. The launch uses an isolated settings folder and WebView2
//! profile (`support/shell.rs`). Menu commands are posted as the menu bar
//! would send them, links and buttons are used through UI Automation
//! Invoke: no key is sent, so the test does not need the foreground.

use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use marknexia_core::library::Library;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
                TreeScope_Children, TreeScope_Descendants, UIA_AutomationIdPropertyId,
                UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID, UIA_ComboBoxControlTypeId,
                UIA_ControlTypePropertyId, UIA_HyperlinkControlTypeId, UIA_InvokePatternId,
                UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_NamePropertyId,
                UIA_ProcessIdPropertyId, UIA_TabItemControlTypeId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{PostMessageW, WM_COMMAND},
        },
    },
    core::{BSTR, Interface},
};

#[path = "support/shell.rs"]
mod shell_support;

use shell_support::{ShellProcess, find_shell_window};

const TIMEOUT: Duration = Duration::from_secs(30);
/// `MENU_FAVORITE`, `MENU_BOOKMARK` and `MENU_LIBRARY` in
/// `window/chrome/library.rs`.
const MENU_FAVORITE: usize = 2105;
const MENU_BOOKMARK: usize = 2106;
const MENU_LIBRARY: usize = 2107;
/// The status text control.
const STATUS_ID: &str = "1005";
/// The library dialog's controls (`window/library_page.rs`).
const SECTION_ID: &str = "401";
const ITEMS_ID: &str = "403";
const LIBRARY_STATUS_ID: &str = "404";
const REMOVE_ID: &str = "405";
const OPEN_ID: &str = "1";
const CLOSE_ID: &str = "2";
/// Dialog buttons and list rows: 36 DIPs (owner decision D-3, UI-50; was
/// 44 before the UI revamp P7).
const TARGET_DIP: f64 = 36.0;

const DOCUMENT: &str = "# Guide\n\nIntroduction.\n\n## Setup\n\nSteps.\n";

struct Apartment;

impl Apartment {
    fn enter() -> Self {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .expect("UIA STA");
        Self
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct TempFile(PathBuf);

impl TempFile {
    fn new(contents: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "marknexia-library-{}-{nanos}.md",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write the document");
        Self(std::path::absolute(path).expect("absolute path"))
    }

    fn name(&self) -> String {
        self.0.file_name().unwrap().to_string_lossy().into_owned()
    }

    fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    /// The row text of the library and the home page: "name (folder)".
    fn label(&self) -> String {
        format!(
            "{} ({})",
            self.name(),
            self.0.parent().unwrap().to_string_lossy()
        )
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Launched {
    // Drop order: UIA objects, then the apartment, then the process.
    root: IUIAutomationElement,
    automation: IUIAutomation,
    _apartment: Apartment,
    hwnd: HWND,
    shell: ShellProcess,
}

fn launch(args: &[&std::ffi::OsStr], library: Option<&[u8]>) -> Launched {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let shell = match library {
        Some(library) => ShellProcess::launch_with_library(&executable, args, library),
        None => ShellProcess::launch_with_settings(&executable, args, None),
    };
    let hwnd = until_ready("the launched shell HWND", || find_shell_window(shell.id()));
    let apartment = Apartment::enter();
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("CUIAutomation");
    let root = shell_support::element_from_handle(&automation, hwnd);
    Launched {
        root,
        automation,
        _apartment: apartment,
        hwnd,
        shell,
    }
}

fn until_ready<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn name(element: &IUIAutomationElement) -> String {
    unsafe { element.CurrentName() }
        .map(|name| name.to_string())
        .unwrap_or_default()
}

fn control_type(element: &IUIAutomationElement) -> UIA_CONTROLTYPE_ID {
    unsafe { element.CurrentControlType() }.unwrap_or_default()
}

fn is_enabled(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsEnabled() }.is_ok_and(|enabled| enabled.as_bool())
}

fn invoke(element: &IUIAutomationElement) {
    let pattern: IUIAutomationInvokePattern =
        unsafe { element.GetCurrentPattern(UIA_InvokePatternId) }
            .expect("Invoke pattern")
            .cast()
            .expect("Invoke interface");
    unsafe { pattern.Invoke() }.expect("Invoke");
}

fn height(element: &IUIAutomationElement) -> i32 {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    rect.bottom - rect.top
}

fn read_library(path: &Path) -> Option<Library> {
    Library::parse(&std::fs::read(path).ok()?).ok()
}

impl Launched {
    fn find_in(
        &self,
        scope: &IUIAutomationElement,
        kind: UIA_CONTROLTYPE_ID,
        wanted: &str,
    ) -> Option<IUIAutomationElement> {
        let by_name = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(wanted)))
        }
        .ok()?;
        let by_kind = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
        }
        .ok()?;
        let condition = unsafe { self.automation.CreateAndCondition(&by_name, &by_kind) }.ok()?;
        unsafe { scope.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    fn find_id_in(&self, scope: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
        }
        .ok()?;
        unsafe { scope.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    /// The names of every element of `kind` under `scope` (diagnostics).
    fn names_in(&self, scope: &IUIAutomationElement, kind: UIA_CONTROLTYPE_ID) -> Vec<String> {
        let Ok(condition) = (unsafe {
            self.automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
        }) else {
            return Vec::new();
        };
        let Ok(found) = (unsafe { scope.FindAll(TreeScope_Descendants, &condition) }) else {
            return Vec::new();
        };
        (0..unsafe { found.Length() }.unwrap_or(0))
            .filter_map(|index| unsafe { found.GetElement(index) }.ok())
            .map(|element| name(&element))
            .collect()
    }

    fn status(&self) -> String {
        self.find_id_in(&self.root, STATUS_ID)
            .map(|status| name(&status))
            .unwrap_or_default()
    }

    /// A top-level window of the shell process named `title` (a dialog).
    fn find_dialog(&self, title: &str) -> Option<IUIAutomationElement> {
        let root = unsafe { self.automation.GetRootElement() }.ok()?;
        let by_name = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(title)))
        }
        .ok()?;
        let by_process = unsafe {
            self.automation.CreatePropertyCondition(
                UIA_ProcessIdPropertyId,
                &VARIANT::from(self.shell.id() as i32),
            )
        }
        .ok()?;
        let condition =
            unsafe { self.automation.CreateAndCondition(&by_name, &by_process) }.ok()?;
        // UIA shows an owned dialog under its owner; a desktop child is
        // accepted too.
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }
            .ok()
            .or_else(|| unsafe { root.FindFirst(TreeScope_Children, &condition) }.ok())
    }

    fn post_command(&self, command: usize) {
        unsafe { PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(command), LPARAM(0)) }
            .expect("post a menu command");
    }

    fn minimum_target(&self) -> i32 {
        let dpi = f64::from(unsafe { GetDpiForWindow(self.hwnd) });
        (TARGET_DIP * dpi / 96.0 - 1.0) as i32
    }

    /// Closes the library dialog with its Close button (UIA Invoke).
    fn close_library(&self, dialog: &IUIAutomationElement) {
        let close = until_ready("Close", || {
            self.find_id_in(dialog, CLOSE_ID)
                .filter(|button| name(button) == "Close")
        });
        invoke(&close);
        until_ready("the library to close", || {
            self.find_dialog("Collections").is_none().then_some(())
        });
    }
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn favorites_and_bookmarks_are_saved_and_the_library_lists_documents() {
    let document = TempFile::new(DOCUMENT);
    let shell = launch(&[document.0.as_os_str()], None);
    // The document has loaded once the status bar shows its share read.
    until_ready("the document facts in the status bar", || {
        shell.status().contains("% read").then_some(())
    });

    shell.post_command(MENU_FAVORITE);
    let library_path = shell.shell.library_path();
    until_ready("the favorite in library.json", || {
        read_library(&library_path).filter(|library| library.is_favorite(&document.text()))
    });

    // The reader is at the top: the first heading is the current section.
    shell.post_command(MENU_BOOKMARK);
    let library = until_ready("the bookmark in library.json", || {
        read_library(&library_path).filter(|library| !library.bookmarks().is_empty())
    });
    let bookmark = &library.bookmarks()[0];
    assert!(library.is_favorite(&document.text()));
    assert_eq!(bookmark.path(), document.text());
    assert_eq!(bookmark.title(), Some("Guide"));

    shell.post_command(MENU_LIBRARY);
    let dialog = until_ready("the Library dialog", || shell.find_dialog("Collections"));

    // Every control is named: the "Show" list by its label, the item list
    // by the name of the list shown, the buttons by their texts.
    let section = until_ready("the Show list", || {
        shell
            .find_id_in(&dialog, SECTION_ID)
            .filter(|element| name(element) == "Show")
    });
    assert_eq!(control_type(&section), UIA_ComboBoxControlTypeId);
    let items = until_ready("the item list", || {
        shell
            .find_id_in(&dialog, ITEMS_ID)
            .filter(|element| name(element) == "Recent documents")
    });
    assert_eq!(control_type(&items), UIA_ListControlTypeId);
    let row = until_ready("the document's row", || {
        shell.find_in(&items, UIA_ListItemControlTypeId, &document.label())
    });
    let status = shell
        .find_id_in(&dialog, LIBRARY_STATUS_ID)
        .expect("the library status line");
    assert_eq!(name(&status), "1 item");
    let minimum = shell.minimum_target();
    assert!(
        height(&row) >= minimum,
        "a row is {} px high; minimum {minimum}",
        height(&row)
    );
    for (id, text) in [
        (OPEN_ID, "Open"),
        (REMOVE_ID, "Remove"),
        (CLOSE_ID, "Close"),
    ] {
        let button = shell
            .find_id_in(&dialog, id)
            .unwrap_or_else(|| panic!("the {text} button"));
        assert_eq!(control_type(&button), UIA_ButtonControlTypeId, "{text}");
        assert_eq!(name(&button), text);
        assert!(is_enabled(&button), "{text} is enabled with a row selected");
        assert!(
            height(&button) >= minimum,
            "{text} is {} px high; minimum {minimum}",
            height(&button)
        );
    }
    shell.close_library(&dialog);
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_home_page_opens_the_library_and_a_favorite() {
    let document = TempFile::new(DOCUMENT);
    let mut library = Library::new();
    assert!(library.add_favorite(&document.text(), 1));
    let shell = launch(&[], Some(&library.to_json()));

    // The home page: the action links and the favorite.
    let open_library = until_ready("the Open the library link", || {
        shell.find_in(&shell.root, UIA_HyperlinkControlTypeId, "Open collections")
    });
    for text in ["Open a Markdown file", "Open a folder"] {
        assert!(
            shell
                .find_in(&shell.root, UIA_HyperlinkControlTypeId, text)
                .is_some(),
            "the {text} link; links: {:?}",
            shell.names_in(&shell.root, UIA_HyperlinkControlTypeId)
        );
    }
    let favorite = shell
        .find_in(&shell.root, UIA_HyperlinkControlTypeId, &document.label())
        .unwrap_or_else(|| {
            panic!(
                "the favorite's link; links: {:?}",
                shell.names_in(&shell.root, UIA_HyperlinkControlTypeId)
            )
        });

    invoke(&open_library);
    let dialog = until_ready("the Library dialog", || shell.find_dialog("Collections"));
    // Nothing was opened yet: the recent list is empty, Open and Remove are
    // unavailable, and the status line says what fills the list.
    let status = until_ready("the library status line", || {
        shell.find_id_in(&dialog, LIBRARY_STATUS_ID)
    });
    assert!(
        name(&status).starts_with("No documents yet."),
        "{}",
        name(&status)
    );
    let open = shell.find_id_in(&dialog, OPEN_ID).expect("the Open button");
    assert!(!is_enabled(&open), "Open needs a row");
    shell.close_library(&dialog);

    // The favorite opens in place of the start page.
    invoke(&favorite);
    until_ready("the favorite's tab", || {
        shell.find_in(&shell.root, UIA_TabItemControlTypeId, &document.name())
    });
    until_ready("the start page to give way", || {
        shell
            .find_in(&shell.root, UIA_TabItemControlTypeId, "Welcome")
            .is_none()
            .then_some(())
    });
}
