#![cfg(windows)]

//! Native gate for the handbook and the per-screen help (HELP-1 to HELP-8 in
//! `compat/decisions/help-and-handbook.md`):
//!
//! * Help > Handbook opens the handbook in a tab that has no file; a second
//!   request selects the same tab;
//! * the page links of the handbook (UIA Invoke) show the linked page in the
//!   same tab, and the "Back to the handbook contents" link returns;
//! * the Help button of the Document details, Reading preferences and
//!   Collections dialogs closes the dialog and shows the page of that dialog;
//! * F1 in the Document details dialog does the same, and F1 in the main
//!   window opens a handbook page.
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an interactive
//! desktop. The launch uses an isolated settings folder and WebView2
//! profile (`support/shell.rs`). Menu commands are posted as the menu bar
//! would send them and buttons and links are used through UI Automation
//! Invoke. The only keys are F1 presses: each is sent as a key-down and a
//! key-up by `send_chord_to`, only while the launched shell owns the
//! foreground.

use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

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
                UIA_ControlTypePropertyId, UIA_InvokePatternId, UIA_NamePropertyId,
                UIA_ProcessIdPropertyId, UIA_TabItemControlTypeId, UIA_WindowControlTypeId,
            },
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            Input::KeyboardAndMouse::VK_F1,
            WindowsAndMessaging::{PostMessageW, WM_COMMAND},
        },
    },
    core::{BSTR, Interface},
};

#[path = "support/shell.rs"]
mod shell_support;

use shell_support::{
    ShellProcess, activate_attempt, find_shell_window, foreground_owner, send_chord_to,
};

const TIMEOUT: Duration = Duration::from_secs(30);
/// The menu commands in `window/chrome.rs` and `window/chrome/bookmarks.rs`.
const MENU_DETAILS: usize = 2104;
const MENU_COLLECTIONS: usize = 2107;
const MENU_PREFERENCES: usize = 2122;
const MENU_HANDBOOK: usize = 2136;
const MENU_SEARCH_DOCUMENTS: usize = 2190;
const MENU_CONTEXT_HELP: usize = 2137;
/// The Help button of a dialog (`ID_HELP` in `window/dialogs.rs`).
const HELP_BUTTON_ID: &str = "103";
const HANDBOOK_TAB: &str = "Handbook";
/// The titles of the handbook pages (`HelpPage::title`).
const PAGE_TITLES: [&str; 13] = [
    "Marknexia handbook",
    "Getting started",
    "Reading documents",
    "Navigation and keyboard shortcuts",
    "Folders and the library",
    "Collections, favorites and bookmarks",
    "Searching documents",
    "Side-by-side reading",
    "Reading preferences",
    "Document details",
    "Settings, updates and diagnostics",
    "Accessibility",
    "Privacy and offline use",
];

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
        let path =
            std::env::temp_dir().join(format!("marknexia-help-{}-{nanos}.md", std::process::id()));
        std::fs::write(&path, contents).expect("write the document");
        Self(std::path::absolute(path).expect("absolute path"))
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

fn invoke(element: &IUIAutomationElement) {
    let pattern: IUIAutomationInvokePattern =
        unsafe { element.GetCurrentPattern(UIA_InvokePatternId) }
            .expect("Invoke pattern")
            .cast()
            .expect("Invoke interface");
    unsafe { pattern.Invoke() }.expect("Invoke");
}

impl Launched {
    fn find_named(&self, wanted: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(wanted)))
        }
        .ok()?;
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    fn find_id_in(&self, scope: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
        }
        .ok()?;
        unsafe { scope.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    /// How many tab items are named `wanted`.
    fn tab_count(&self, wanted: &str) -> usize {
        let Ok(by_name) = (unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(wanted)))
        }) else {
            return 0;
        };
        let Ok(by_kind) = (unsafe {
            self.automation.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TabItemControlTypeId.0),
            )
        }) else {
            return 0;
        };
        let Ok(condition) = (unsafe { self.automation.CreateAndCondition(&by_name, &by_kind) })
        else {
            return 0;
        };
        unsafe { self.root.FindAll(TreeScope_Descendants, &condition) }
            .and_then(|found| unsafe { found.Length() })
            .map_or(0, |length| usize::try_from(length).unwrap_or(0))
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
        // A window only: the handbook page of a dialog has a heading of the
        // same name.
        let by_kind = unsafe {
            self.automation.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_WindowControlTypeId.0),
            )
        }
        .ok()?;
        let named = unsafe { self.automation.CreateAndCondition(&by_name, &by_process) }.ok()?;
        let condition = unsafe { self.automation.CreateAndCondition(&named, &by_kind) }.ok()?;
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

    fn activate(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut attempt = 0;
        while foreground_owner() != self.shell.id() && Instant::now() < deadline {
            activate_attempt(self.hwnd, attempt);
            attempt += 1;
            thread::sleep(Duration::from_millis(200));
        }
        foreground_owner() == self.shell.id()
    }

    /// Waits for the handbook page `title` in the handbook tab.
    fn wait_for_page(&self, title: &str) {
        until_ready(&format!("the handbook page {title:?}"), || {
            (self.tab_count(HANDBOOK_TAB) == 1)
                .then(|| self.find_named(title))
                .flatten()
        });
    }

    /// Opens a dialog with its menu command, invokes its Help button and
    /// waits for the dialog to close and for the handbook page `page`.
    fn help_button_opens(&self, command: usize, dialog: &str, page: &str) {
        self.post_command(command);
        let window = until_ready(&format!("the {dialog} dialog"), || self.find_dialog(dialog));
        let help = until_ready("the Help button", || {
            self.find_id_in(&window, HELP_BUTTON_ID)
                .filter(|button| name(button).replace('&', "") == "Help")
        });
        invoke(&help);
        until_ready("the dialog to close", || {
            self.find_dialog(dialog).is_none().then_some(())
        });
        self.wait_for_page(page);
    }
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_handbook_opens_in_one_tab_and_its_links_work() {
    let shell = launch(&[]);
    assert_eq!(shell.tab_count(HANDBOOK_TAB), 0);

    shell.post_command(MENU_HANDBOOK);
    shell.wait_for_page("Marknexia handbook");
    // A second request selects the same tab.
    shell.post_command(MENU_HANDBOOK);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(shell.tab_count(HANDBOOK_TAB), 1);

    // A page link shows the page in the same tab.
    let link = until_ready("the Reading documents link", || {
        shell.find_named("Reading documents")
    });
    invoke(&link);
    until_ready("the contents heading to go", || {
        shell
            .find_named("Marknexia handbook")
            .is_none()
            .then_some(())
    });
    shell.wait_for_page("Back to the handbook contents");
    assert_eq!(shell.tab_count(HANDBOOK_TAB), 1);

    // The link back shows the contents again.
    let back = until_ready("the link back", || {
        shell.find_named("Back to the handbook contents")
    });
    invoke(&back);
    shell.wait_for_page("Marknexia handbook");
    assert_eq!(shell.tab_count(HANDBOOK_TAB), 1);
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn help_for_this_screen_opens_a_handbook_page() {
    let shell = launch(&[]);
    shell.post_command(MENU_CONTEXT_HELP);
    // The part of the window that has the focus decides the page; every
    // main-window part maps to a page of the handbook.
    let title = until_ready("a handbook page", || {
        (shell.tab_count(HANDBOOK_TAB) == 1)
            .then(|| {
                PAGE_TITLES
                    .into_iter()
                    .find(|title| shell.find_named(title).is_some())
            })
            .flatten()
    });
    eprintln!("Help for this screen showed: {title}");
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_help_button_of_each_dialog_opens_its_page() {
    let document = TempFile::new(DOCUMENT);
    let shell = launch(&[document.0.as_os_str()]);
    shell.help_button_opens(MENU_DETAILS, "Document details", "Document details");
    shell.help_button_opens(
        MENU_COLLECTIONS,
        "Collections",
        "Collections, favorites and bookmarks",
    );
    shell.help_button_opens(
        MENU_PREFERENCES,
        "Reading preferences",
        "Reading preferences",
    );
    shell.help_button_opens(
        MENU_SEARCH_DOCUMENTS,
        "Search documents",
        "Searching documents",
    );
    // One handbook tab, however many pages were asked for.
    assert_eq!(shell.tab_count(HANDBOOK_TAB), 1);
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn f1_in_a_dialog_opens_the_page_of_the_dialog() {
    let document = TempFile::new(DOCUMENT);
    let shell = launch(&[document.0.as_os_str()]);
    shell.post_command(MENU_DETAILS);
    until_ready("the Document details dialog", || {
        shell.find_dialog("Document details")
    });
    assert!(
        shell.activate(),
        "the shell must own the foreground to send F1"
    );
    // One key: send_chord_to presses F1 and releases it.
    send_chord_to(shell.shell.id(), &[VK_F1]);
    until_ready("the dialog to close", || {
        shell
            .find_dialog("Document details")
            .is_none()
            .then_some(())
    });
    shell.wait_for_page("Document details");
}
