#![cfg(windows)]

//! Native gate for View > Search documents (FTS-1 to FTS-12 in
//! `compat/decisions/full-text-search.md`):
//!
//! * the menu command opens a modal dialog whose controls are named for UI
//!   Automation (the query box and the scope list by their labels, the
//!   check boxes and buttons by their texts) and whose buttons are
//!   full-size targets;
//! * a search runs off the UI thread and lists the matching document of the
//!   current document's folder with its heading and line;
//! * the query joins the shared search history in `library.json`;
//! * Open closes the dialog and opens the document in a new tab.
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an interactive
//! desktop. The launch uses an isolated settings folder and WebView2
//! profile (`support/shell.rs`). The menu command is posted as the menu bar
//! would send it; text is set and buttons are used through UI Automation
//! (Value, SelectionItem and Invoke). No key is sent, so the test does not
//! need the foreground.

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
                IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, TreeScope_Children,
                TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
                UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
                UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId,
                UIA_ListItemControlTypeId, UIA_NamePropertyId, UIA_ProcessIdPropertyId,
                UIA_SelectionItemPatternId, UIA_TabItemControlTypeId, UIA_ValuePatternId,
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
/// `MENU_SEARCH_DOCUMENTS` in `window/chrome.rs`.
const MENU_SEARCH_DOCUMENTS: usize = 2190;
/// The dialog's controls (`window/chrome/search.rs`).
const SEARCH_ID: &str = "1";
const CLOSE_ID: &str = "2";
const QUERY_ID: &str = "401";
const SCOPE_ID: &str = "402";
const STATUS_ID: &str = "406";
const RESULTS_ID: &str = "407";
const OPEN_ID: &str = "408";
const TITLE: &str = "Search documents";
/// Dialog buttons and list rows: 36 DIPs (owner decision D-3, UI-50; was
/// 44 before the UI revamp P7).
const TARGET_DIP: f64 = 36.0;
/// A word only the second document holds.
const QUERY: &str = "quokka";

const OPENED: &str = "# Start\n\nThe document the shell opens.\n";
const FOUND: &str =
    "# Field notes\n\nIntroduction.\n\n## Animals seen\n\nA quokka near the path.\n";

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

/// A temporary folder with two Markdown files.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path =
            std::env::temp_dir().join(format!("marknexia-search-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create the folder");
        std::fs::write(path.join("start.md"), OPENED).expect("write the opened document");
        std::fs::write(path.join("field-notes.md"), FOUND).expect("write the found document");
        Self(std::path::absolute(path).expect("absolute path"))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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

fn launch(args: &[&std::ffi::OsStr]) -> Launched {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let shell = ShellProcess::launch_with_settings(&executable, args, None);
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

fn height(element: &IUIAutomationElement) -> i32 {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    rect.bottom - rect.top
}

fn invoke(element: &IUIAutomationElement) {
    let pattern: IUIAutomationInvokePattern =
        unsafe { element.GetCurrentPattern(UIA_InvokePatternId) }
            .expect("Invoke pattern")
            .cast()
            .expect("Invoke interface");
    unsafe { pattern.Invoke() }.expect("Invoke");
}

fn set_value(element: &IUIAutomationElement, text: &str) {
    let pattern: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPattern(UIA_ValuePatternId) }
            .expect("Value pattern")
            .cast()
            .expect("Value interface");
    unsafe { pattern.SetValue(&BSTR::from(text)) }.expect("SetValue");
}

fn select(element: &IUIAutomationElement) {
    let pattern: IUIAutomationSelectionItemPattern =
        unsafe { element.GetCurrentPattern(UIA_SelectionItemPatternId) }
            .expect("SelectionItem pattern")
            .cast()
            .expect("SelectionItem interface");
    unsafe { pattern.Select() }.expect("Select");
}

fn read_library(path: &Path) -> Option<Library> {
    Library::parse(&std::fs::read(path).ok()?).ok()
}

impl Launched {
    fn find_in(
        &self,
        scope: &IUIAutomationElement,
        kind: UIA_CONTROLTYPE_ID,
        wanted: Option<&str>,
    ) -> Option<IUIAutomationElement> {
        let by_kind = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
        }
        .ok()?;
        let condition = match wanted {
            Some(wanted) => {
                let by_name = unsafe {
                    self.automation.CreatePropertyCondition(
                        UIA_NamePropertyId,
                        &VARIANT::from(BSTR::from(wanted)),
                    )
                }
                .ok()?;
                unsafe { self.automation.CreateAndCondition(&by_name, &by_kind) }.ok()?
            }
            None => by_kind,
        };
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
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn search_documents_finds_and_opens_a_match() {
    let folder = Folder::new();
    let opened = folder.file("start.md");
    let shell = launch(&[opened.as_os_str()]);
    until_ready("the opened document's tab", || {
        shell.find_in(&shell.root, UIA_TabItemControlTypeId, Some("start.md"))
    });

    shell.post_command(MENU_SEARCH_DOCUMENTS);
    let dialog = until_ready("the Search documents dialog", || shell.find_dialog(TITLE));

    // Every control is named: the query box and the scope list by their
    // labels, the options and buttons by their texts.
    let query = until_ready("the query box", || {
        shell
            .find_id_in(&dialog, QUERY_ID)
            .filter(|element| name(element) == "Search for")
    });
    assert_eq!(control_type(&query), UIA_ComboBoxControlTypeId);
    let scope = shell.find_id_in(&dialog, SCOPE_ID).expect("the scope list");
    assert_eq!(control_type(&scope), UIA_ComboBoxControlTypeId);
    assert_eq!(name(&scope), "Look in");
    for text in ["Headings only", "Whole words", "Match case"] {
        assert!(
            shell
                .find_in(&dialog, UIA_CheckBoxControlTypeId, Some(text))
                .is_some(),
            "the {text} check box"
        );
    }
    let minimum = shell.minimum_target();
    for (id, text) in [
        (SEARCH_ID, "Search"),
        (OPEN_ID, "Open"),
        (CLOSE_ID, "Close"),
    ] {
        let button = shell
            .find_id_in(&dialog, id)
            .unwrap_or_else(|| panic!("the {text} button"));
        assert_eq!(control_type(&button), UIA_ButtonControlTypeId, "{text}");
        assert_eq!(name(&button), text);
        assert!(
            height(&button) >= minimum,
            "{text} is {} px high; minimum {minimum}",
            height(&button)
        );
        // The shared dialog look sizes it to the 36-DIP hit height (UI-50).
        assert!(
            height(&button) <= minimum + 3,
            "{text} is {} px high; the 36-DIP button is at most {}",
            height(&button),
            minimum + 3
        );
    }
    let open = shell.find_id_in(&dialog, OPEN_ID).expect("the Open button");
    assert!(!is_enabled(&open), "Open needs a result");

    // The query goes into the edit part of the drop-down box.
    let edit = shell
        .find_in(&query, UIA_EditControlTypeId, None)
        .expect("the query box's edit field");
    set_value(&edit, QUERY);
    invoke(&shell.find_id_in(&dialog, SEARCH_ID).expect("Search"));

    let status = shell
        .find_id_in(&dialog, STATUS_ID)
        .expect("the status line");
    until_ready("the search to finish", || {
        name(&status)
            .starts_with("1 match in 1 document.")
            .then_some(())
    });
    let results = shell
        .find_id_in(&dialog, RESULTS_ID)
        .expect("the result list");
    assert_eq!(name(&results), "Results");
    let row = until_ready("the result row", || {
        shell.find_in(&results, UIA_ListItemControlTypeId, Some("field-notes.md"))
    });
    // The heading and the line appear in the row's columns.
    let texts: Vec<String> = {
        let condition = unsafe { shell.automation.CreateTrueCondition() }.expect("condition");
        let found = unsafe { row.FindAll(TreeScope_Descendants, &condition) }.expect("FindAll");
        (0..unsafe { found.Length() }.unwrap_or(0))
            .filter_map(|index| unsafe { found.GetElement(index) }.ok())
            .map(|element| name(&element))
            .collect()
    };
    assert!(
        texts.iter().any(|text| text == "Animals seen"),
        "the heading column; cells: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Line 7:") && text.contains(QUERY)),
        "the match column; cells: {texts:?}"
    );

    // The query joined the shared search history.
    let library_path = shell.shell.library_path();
    until_ready("the query in library.json", || {
        read_library(&library_path).filter(|library| {
            library
                .searches()
                .first()
                .is_some_and(|entry| entry.query() == QUERY)
        })
    });

    select(&row);
    until_ready("Open to be available", || is_enabled(&open).then_some(()));
    invoke(&open);
    until_ready("the dialog to close", || {
        shell.find_dialog(TITLE).is_none().then_some(())
    });
    until_ready("the found document's tab", || {
        shell.find_in(
            &shell.root,
            UIA_TabItemControlTypeId,
            Some("field-notes.md"),
        )
    });
}
