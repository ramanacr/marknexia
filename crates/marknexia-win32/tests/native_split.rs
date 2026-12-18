#![cfg(windows)]

//! Native gate for side-by-side reading (SBS-1 to SBS-9 in
//! `compat/decisions/side-by-side-reading.md`):
//!
//! * View > Side by side splits the document area into two panes named
//!   "Left document" and "Right document" for UI Automation, with a
//!   keyboard-focusable divider ("Document divider", a thumb) between them;
//! * the divider resizes the panes from the keyboard (Right arrow) and
//!   keeps both panes at least the minimum width;
//! * View > Side by side again closes the right pane and removes the pane
//!   windows (single-pane layout again).
//!
//! Ignored by default: it needs `MARKNEXIA_SHELL_EXE` and an interactive
//! desktop. The launch uses an isolated settings folder and WebView2
//! profile (`support/shell.rs`). Menu commands are posted as the menu bar
//! would send them, and the divider's arrow key is posted to the divider
//! window (a key-down with its key-up): no input is synthesized with
//! SendInput, so the test does not need the foreground.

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
                CUIAutomation, IUIAutomation, IUIAutomationElement,
                IUIAutomationLegacyIAccessiblePattern, ROLE_SYSTEM_GRIP, TreeScope_Descendants,
                UIA_AutomationIdPropertyId, UIA_CONTROLTYPE_ID, UIA_LegacyIAccessiblePatternId,
                UIA_NamePropertyId, UIA_ThumbControlTypeId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::VK_RIGHT,
            WindowsAndMessaging::{PostMessageW, WM_COMMAND, WM_KEYDOWN, WM_KEYUP},
        },
    },
    core::{BSTR, Interface},
};

#[path = "support/shell.rs"]
mod shell_support;

use shell_support::{ShellProcess, find_shell_window};

const TIMEOUT: Duration = Duration::from_secs(30);
/// How long the divider's grip role may take to show.
const GRIP_TIMEOUT: Duration = Duration::from_secs(5);
/// `MENU_SIDE_BY_SIDE` in `window/split.rs`.
const MENU_SIDE_BY_SIDE: usize = 2180;
/// The status text control.
const STATUS_ID: &str = "1005";
/// `MIN_PANE_WIDTH` in `split.rs`, in DIPs.
const MIN_PANE_DIP: f64 = 240.0;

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
            std::env::temp_dir().join(format!("marknexia-split-{}-{nanos}.md", std::process::id()));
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
    _shell: ShellProcess,
}

fn launch(document: &TempFile) -> Launched {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let shell = ShellProcess::launch_with_settings(&executable, &[document.0.as_os_str()], None);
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
        _shell: shell,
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

fn width(element: &IUIAutomationElement) -> i32 {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    rect.right - rect.left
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

    fn status(&self) -> String {
        let Ok(condition) = (unsafe {
            self.automation.CreatePropertyCondition(
                UIA_AutomationIdPropertyId,
                &VARIANT::from(BSTR::from(STATUS_ID)),
            )
        }) else {
            return String::new();
        };
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }
            .map(|status| name(&status))
            .unwrap_or_default()
    }

    fn post_command(&self, command: usize) {
        unsafe { PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(command), LPARAM(0)) }
            .expect("post a menu command");
    }

    fn minimum_pane(&self) -> i32 {
        let dpi = f64::from(unsafe { GetDpiForWindow(self.hwnd) });
        (MIN_PANE_DIP * dpi / 96.0 - 1.0) as i32
    }
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn side_by_side_names_both_panes_and_the_divider_resizes_them() {
    let document = TempFile::new(DOCUMENT);
    let shell = launch(&document);
    // The document has loaded once the status bar shows its share read.
    until_ready("the document facts in the status bar", || {
        shell.status().contains("% read").then_some(())
    });
    assert!(
        shell.find_named("Left document").is_none(),
        "one pane: no pane windows before the split"
    );

    shell.post_command(MENU_SIDE_BY_SIDE);
    let left = until_ready("the Left document pane", || {
        shell.find_named("Left document")
    });
    let right = until_ready("the Right document pane", || {
        shell.find_named("Right document")
    });
    // The divider's own UIA provider reports a thumb; an MSAA client sees
    // the annotated grip role. The element is looked up again until the
    // type shows, so an element read before the split finished does not
    // count.
    let mut seen = (UIA_CONTROLTYPE_ID::default(), None);
    let deadline = Instant::now() + GRIP_TIMEOUT;
    let divider = loop {
        if let Some(divider) = shell.find_named("Document divider") {
            let control_type = unsafe { divider.CurrentControlType() }.unwrap_or_default();
            let legacy_role = unsafe { divider.GetCurrentPattern(UIA_LegacyIAccessiblePatternId) }
                .ok()
                .and_then(|pattern| pattern.cast::<IUIAutomationLegacyIAccessiblePattern>().ok())
                .and_then(|pattern| unsafe { pattern.CurrentRole() }.ok());
            if control_type == UIA_ThumbControlTypeId || legacy_role == Some(ROLE_SYSTEM_GRIP) {
                break divider;
            }
            seen = (control_type, legacy_role);
        }
        assert!(
            Instant::now() < deadline,
            "the divider is a grip: last control type {:?}, role {:?}",
            seen.0,
            seen.1
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert!(
        unsafe { divider.CurrentIsKeyboardFocusable() }.is_ok_and(|value| value.as_bool()),
        "the divider is a keyboard stop"
    );
    // The divider is the 8-DIP deck gutter between the two sheets: its
    // whole width is the hit area (spec 5.10, UI-18). The panes meet it.
    let dpi = f64::from(unsafe { GetDpiForWindow(shell.hwnd) });
    let gutter = (8.0 * dpi / 96.0).ceil() as i32;
    assert!(
        (width(&divider) - gutter).abs() <= 1,
        "the divider is {} px wide; expected the {gutter}-px gutter",
        width(&divider)
    );
    let (left_box, divider_box, right_box) = unsafe {
        (
            left.CurrentBoundingRectangle().expect("left bounds"),
            divider.CurrentBoundingRectangle().expect("divider bounds"),
            right.CurrentBoundingRectangle().expect("right bounds"),
        )
    };
    assert_eq!(
        left_box.right, divider_box.left,
        "the left pane meets the divider"
    );
    assert_eq!(
        divider_box.right, right_box.left,
        "the divider meets the right pane"
    );
    let minimum = shell.minimum_pane();
    for (pane, label) in [(&left, "left"), (&right, "right")] {
        assert!(
            width(pane) >= minimum,
            "the {label} pane is {} px wide; minimum {minimum}",
            width(pane)
        );
    }

    // Right arrow on the divider widens the left pane.
    let before = width(&left);
    let divider_window = HWND(
        unsafe { divider.CurrentNativeWindowHandle() }
            .expect("the divider's window")
            .0,
    );
    for message in [WM_KEYDOWN, WM_KEYUP] {
        unsafe {
            PostMessageW(
                Some(divider_window),
                message,
                WPARAM(usize::from(VK_RIGHT.0)),
                LPARAM(0),
            )
        }
        .expect("post the arrow key");
    }
    until_ready("the left pane to widen", || {
        shell
            .find_named("Left document")
            .filter(|left| width(left) > before)
    });
    let right = shell.find_named("Right document").expect("the right pane");
    assert!(width(&right) >= minimum, "the right pane keeps its minimum");

    // View > Side by side again: one pane.
    shell.post_command(MENU_SIDE_BY_SIDE);
    until_ready("the pane windows to close", || {
        (shell.find_named("Left document").is_none()
            && shell.find_named("Right document").is_none()
            && shell.find_named("Document divider").is_none())
        .then_some(())
    });
}
