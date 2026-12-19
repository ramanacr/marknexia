#![cfg(windows)]

//! Native gate for optional editing (EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`):
//!
//! * with `EnableEditing` on, File > Edit source opens the document in a
//!   native edit control named "Markdown source" for UI Automation, which
//!   takes keyboard focus;
//! * File > Save changes writes the edited text with the file's own byte
//!   order mark and line ending;
//! * closing the window with unsaved changes asks first ("Unsaved changes"),
//!   and Cancel keeps the window open;
//! * a file over the edit limit stays read-only (no editor);
//! * with the setting off (the default) Edit source does nothing.
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an interactive
//! desktop. Each launch uses an isolated settings folder and WebView2
//! profile (`support/shell.rs`). Menu commands are posted as the menu bar
//! would send them and the text is set with `WM_SETTEXT`: no input is
//! synthesized, so the test does not need the foreground. Every file the
//! test writes is a `.md` text file in the temp folder.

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
                UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId,
                UIA_NamePropertyId, UIA_ProcessIdPropertyId, UIA_WindowControlTypeId,
            },
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::{
                IsWindow, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE,
                WM_COMMAND, WM_SETTEXT,
            },
        },
    },
    core::{BSTR, Interface},
};

#[path = "support/shell.rs"]
mod shell_support;

use shell_support::{ShellProcess, find_shell_window};

const TIMEOUT: Duration = Duration::from_secs(30);
/// `MENU_EDIT` and `MENU_SAVE` in `window/editing.rs`.
const MENU_EDIT: usize = 2240;
const MENU_SAVE: usize = 2241;
/// `ID_SOURCE` in `window/editing.rs` (the control's AutomationId).
const SOURCE_ID: &str = "2244";
/// `ID_CLOSE` in `window/dialogs.rs`: the Cancel button.
const CANCEL_ID: &str = "2";
/// The status text control.
const STATUS_ID: &str = "1005";
const ENABLED: &[u8] = b"{\"SchemaVersion\": 2, \"EnableEditing\": true}";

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
    fn new(tag: &str, contents: &[u8]) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "marknexia-edit-{tag}-{}-{nanos}.md",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write the document");
        Self(std::path::absolute(path).expect("absolute path"))
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).expect("read the document")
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

fn launch(document: &TempFile, settings: Option<&[u8]>) -> Launched {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let shell =
        ShellProcess::launch_with_settings(&executable, &[document.0.as_os_str()], settings);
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

    /// The editor, when it is open.
    fn source(&self) -> Option<IUIAutomationElement> {
        self.find_id_in(&self.root, SOURCE_ID)
    }

    /// A top-level window of the shell process named `title` (a dialog).
    fn find_dialog(&self, title: &str) -> Option<IUIAutomationElement> {
        let desktop = unsafe { self.automation.GetRootElement() }.ok()?;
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
        let by_kind = unsafe {
            self.automation.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_WindowControlTypeId.0),
            )
        }
        .ok()?;
        let named = unsafe { self.automation.CreateAndCondition(&by_name, &by_process) }.ok()?;
        let condition = unsafe { self.automation.CreateAndCondition(&named, &by_kind) }.ok()?;
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }
            .ok()
            .or_else(|| unsafe { desktop.FindFirst(TreeScope_Children, &condition) }.ok())
    }

    fn post(&self, message: u32, command: usize) {
        unsafe { PostMessageW(Some(self.hwnd), message, WPARAM(command), LPARAM(0)) }
            .expect("post a message");
    }

    fn wait_loaded(&self) {
        until_ready("the document facts in the status bar", || {
            self.status().contains("% read").then_some(())
        });
    }

    /// Replaces the editor's text (no input is synthesized).
    fn set_source_text(&self, source: &IUIAutomationElement, text: &str) {
        let handle = unsafe { source.CurrentNativeWindowHandle() }.expect("the edit HWND");
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let mut result = 0_usize;
        unsafe {
            SendMessageTimeoutW(
                HWND(handle.0),
                WM_SETTEXT,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                5_000,
                Some(&mut result),
            )
        };
        assert_ne!(result, 0, "WM_SETTEXT was accepted");
    }
}

/// Edit, save with the file's encoding, then the unsaved-changes question
/// on close (Cancel keeps the window).
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn edit_source_saves_with_the_file_encoding_and_asks_before_closing() {
    // UTF-8 with a byte order mark and CRLF line endings.
    let document = TempFile::new("save", b"\xEF\xBB\xBF# Guide\r\n\r\nFirst line.\r\n");
    let shell = launch(&document, Some(ENABLED));
    shell.wait_loaded();
    assert!(shell.source().is_none(), "no editor before Edit source");

    shell.post(WM_COMMAND, MENU_EDIT);
    // The name annotation can reach UI Automation after the control
    // itself (as `wait_id` in the chrome gates allows): look the element up
    // again until it has its name, and report each name seen.
    let mut seen = None;
    let source = until_ready("the Markdown source pane named \"Markdown source\"", || {
        let source = shell.source()?;
        let current = name(&source);
        if seen.as_ref() != Some(&current) {
            eprintln!("source pane name: {current:?}");
            seen = Some(current.clone());
        }
        (current == "Markdown source").then_some(source)
    });
    assert_eq!(
        unsafe { source.CurrentControlType() }.expect("control type"),
        UIA_EditControlTypeId
    );
    assert!(
        unsafe { source.CurrentIsKeyboardFocusable() }
            .expect("IsKeyboardFocusable")
            .as_bool(),
        "the source pane is a keyboard stop"
    );

    shell.set_source_text(&source, "# Guide\r\n\r\nChanged line.\r\nSecond line.\r\n");
    shell.post(WM_COMMAND, MENU_SAVE);
    let expected: &[u8] = b"\xEF\xBB\xBF# Guide\r\n\r\nChanged line.\r\nSecond line.\r\n";
    until_ready("the saved bytes", || {
        (document.bytes() == expected).then_some(())
    });

    // Unsaved text: closing the window asks first.
    shell.set_source_text(&source, "# Guide\r\n\r\nNot saved.\r\n");
    shell.post(WM_CLOSE, 0);
    let dialog = until_ready("the Unsaved changes question", || {
        shell.find_dialog("Unsaved changes")
    });
    let cancel = until_ready("the Cancel button", || shell.find_id_in(&dialog, CANCEL_ID));
    invoke(&cancel);
    until_ready("the question to close", || {
        shell.find_dialog("Unsaved changes").is_none().then_some(())
    });
    thread::sleep(Duration::from_millis(500));
    assert!(
        unsafe { IsWindow(Some(shell.hwnd)) }.as_bool(),
        "Cancel keeps the window open"
    );
    assert_eq!(document.bytes(), expected, "Cancel does not save");
    // The saved text again: the editor is clean, so closing asks nothing.
    shell.set_source_text(&source, "# Guide\r\n\r\nChanged line.\r\nSecond line.\r\n");
}

/// A file over the edit limit stays read-only: no editor opens.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn a_file_over_the_edit_limit_stays_read_only() {
    // MAX_EDIT_BYTES (4 MiB) plus one line, plain text.
    let mut contents = b"# Large\n\n".to_vec();
    let line = b"Lorem ipsum dolor sit amet, consectetur adipiscing elit.\n";
    while contents.len() <= 4 * 1024 * 1024 {
        contents.extend_from_slice(line);
    }
    let document = TempFile::new("large", &contents);
    let shell = launch(&document, Some(ENABLED));
    shell.wait_loaded();
    shell.post(WM_COMMAND, MENU_EDIT);
    thread::sleep(Duration::from_secs(3));
    assert!(shell.source().is_none(), "no editor over the edit limit");
    assert_eq!(document.bytes(), contents, "the file is unchanged");
}

/// With the setting off (the default), Edit source does nothing.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn edit_source_does_nothing_while_editing_is_off() {
    let document = TempFile::new("off", b"# Off\n\nText.\n");
    let shell = launch(&document, None);
    shell.wait_loaded();
    shell.post(WM_COMMAND, MENU_EDIT);
    thread::sleep(Duration::from_secs(3));
    assert!(shell.source().is_none(), "no editor while editing is off");
    let settings = std::fs::read(shell.shell.settings_path()).unwrap_or_default();
    assert!(
        !String::from_utf8_lossy(&settings).contains("EnableEditing"),
        "the default settings file has no EnableEditing"
    );
}
