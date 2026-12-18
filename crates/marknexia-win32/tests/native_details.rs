#![cfg(windows)]

//! Native gate for the document statistics in the status bar and the
//! Document details dialog: the status text shows the active document's
//! facts without becoming a tab stop, the File menu command opens a modal
//! dialog whose read-only text has an accessible name and holds every fact,
//! the Close button is a full-size target, and Escape closes it.
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an unlocked
//! interactive desktop. The launch uses an isolated settings file and
//! WebView2 profile (`support/shell.rs`). The menu command is posted as the
//! menu bar would send it; the only key (Escape) is sent through
//! `send_chord_to`, which re-checks the foreground owner first.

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
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern,
                TreeScope_Children, TreeScope_Descendants, UIA_AutomationIdPropertyId,
                UIA_EditControlTypeId, UIA_NamePropertyId, UIA_ProcessIdPropertyId,
                UIA_ValuePatternId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::VK_ESCAPE,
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
/// `MENU_DETAILS` in `window/chrome.rs`: File > Document details.
const MENU_DETAILS: usize = 2104;
/// The status text control.
const STATUS_ID: &str = "1005";
/// Dialog buttons and list rows: 36 DIPs (owner decision D-3, UI-50; was
/// 44 before the UI revamp P7).
const TARGET_DIP: f64 = 36.0;

const DOCUMENT: &str =
    "---\ntitle: Plan\nstatus: draft\n---\n# Heading\n\nOne two three four five.\n";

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
            "marknexia-details-{}-{nanos}.md",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write the document");
        Self(std::path::absolute(path).expect("absolute path"))
    }

    fn name(&self) -> String {
        self.0.file_name().unwrap().to_string_lossy().into_owned()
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

impl Launched {
    fn find_id_in(&self, scope: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
        }
        .ok()?;
        unsafe { scope.FindFirst(TreeScope_Descendants, &condition) }.ok()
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
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_status_bar_shows_the_facts_and_the_dialog_lists_them() {
    let document = TempFile::new(DOCUMENT);
    let shell = launch(&[document.0.as_os_str()]);

    // Idle status: words and reading time at once, then the percent read
    // once the page reports its scroll range, then the modified date. The
    // heading and five words count; the front matter does not.
    let status = until_ready("the document facts in the status bar", || {
        let status = shell.status();
        // UI-32: facts parted by spacing; the control's text (its UIA
        // name) keeps the percent read that the bar paints by the meter.
        (status.starts_with("6 words   1 min read   ")
            && status.contains("% read")
            && status.contains("   Modified "))
        .then_some(status)
    });
    eprintln!("status: {status}");

    // The status text stays out of the tab order (A11Y-1): it is a static
    // text and not keyboard focusable.
    let status_element = shell
        .find_id_in(&shell.root, STATUS_ID)
        .expect("the status text");
    assert!(
        !unsafe { status_element.CurrentIsKeyboardFocusable() }
            .expect("IsKeyboardFocusable")
            .as_bool(),
        "the status text must not be a tab stop"
    );

    unsafe {
        PostMessageW(
            Some(shell.hwnd),
            WM_COMMAND,
            WPARAM(MENU_DETAILS),
            LPARAM(0),
        )
    }
    .expect("post the File > Document details command");
    let dialog = until_ready("the Document details dialog", || {
        shell.find_dialog("Document details")
    });

    // The read-only text is labelled by the line before it and holds the
    // facts, one per line.
    let label = format!("Details for {}", document.name());
    let text = until_ready("the details text", || {
        shell
            .find_id_in(&dialog, "102")
            .filter(|text| name(text) == label)
    });
    assert_eq!(
        unsafe { text.CurrentControlType() }.unwrap(),
        UIA_EditControlTypeId
    );
    let value: IUIAutomationValuePattern = unsafe { text.GetCurrentPattern(UIA_ValuePatternId) }
        .expect("Value pattern")
        .cast()
        .expect("Value interface");
    assert!(
        unsafe { value.CurrentIsReadOnly() }.unwrap().as_bool(),
        "the details text is read-only"
    );
    let lines = unsafe { value.CurrentValue() }.unwrap().to_string();
    eprintln!("{lines}");
    for expected in [
        format!("File name: {}", document.name()),
        "Words: 6".to_owned(),
        "Reading time: about 1 min at 220 words per minute".to_owned(),
        "Headings: 1".to_owned(),
        "Links to other documents: 0".to_owned(),
        "Web links: 0".to_owned(),
        "title (front matter): Plan".to_owned(),
        "status (front matter): draft".to_owned(),
    ] {
        assert!(
            lines.split("\r\n").any(|line| line == expected),
            "{expected:?} in the details text"
        );
    }
    let folder = document.0.parent().unwrap().to_string_lossy().into_owned();
    assert!(
        lines.contains(&format!("Folder: {folder}")),
        "the folder line"
    );

    // Close is a full-size target.
    let close = until_ready("Close", || {
        shell
            .find_id_in(&dialog, "2")
            .filter(|button| name(button) == "Close")
    });
    let rect = unsafe { close.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    let dpi = f64::from(unsafe { GetDpiForWindow(shell.hwnd) });
    let minimum = TARGET_DIP * dpi / 96.0 - 1.0;
    assert!(
        f64::from(rect.bottom - rect.top) >= minimum,
        "Close is {} px high; minimum {minimum}",
        rect.bottom - rect.top
    );
    // The shared dialog look sizes it to the 36-DIP hit height (UI-50).
    let maximum = TARGET_DIP * dpi / 96.0 + 2.0;
    assert!(
        f64::from(rect.bottom - rect.top) <= maximum,
        "Close is {} px high; the 36-DIP button is at most {maximum}",
        rect.bottom - rect.top
    );

    // Escape closes the dialog.
    assert!(
        shell.activate(),
        "the shell must own the foreground to send Escape"
    );
    send_chord_to(shell.shell.id(), &[VK_ESCAPE]);
    until_ready("the dialog to close", || {
        shell
            .find_dialog("Document details")
            .is_none()
            .then_some(())
    });
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn a_tab_without_a_file_has_no_details() {
    let shell = launch(&[]);
    // The start page has no file: the status text stays "Ready".
    until_ready("the idle status text", || {
        (shell.status() == "Ready").then_some(())
    });
    unsafe {
        PostMessageW(
            Some(shell.hwnd),
            WM_COMMAND,
            WPARAM(MENU_DETAILS),
            LPARAM(0),
        )
    }
    .expect("post the File > Document details command");
    until_ready("the notice", || {
        (shell.status() == "Document details are not available for this tab.").then_some(())
    });
    assert!(shell.find_dialog("Document details").is_none());
}
