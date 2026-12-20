//! Keyboard focus across activation: the shell window keeps the control
//! that had focus when another window took the foreground, and gives it
//! back when the shell is active again, as the dialog manager does for a
//! dialog box.
//!
//! Without this, `DefWindowProcW` puts the focus on the shell window itself
//! on `WM_ACTIVATE`. That window is no tab stop: UI Automation reports a
//! bare window with keyboard focus, and Shift+Tab from it went nowhere
//! (`GetNextDlgTabItem` returns no control for a backward search from no
//! control; see `chrome::move_focus`). The ARM64 runner image starts
//! `wsl.exe` in Windows Terminal every 30 seconds; each time the terminal
//! took the foreground and was closed, the shell was activated again with
//! focus on itself, and the keyboard audit failed a few seconds after each
//! such stop (CI runs 50256746120, 50444194492, 50447186558, 50450959807).

use std::cell::Cell;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus},
        WindowsAndMessaging::{
            GetWindowThreadProcessId, IsChild, IsWindow, IsWindowVisible, PostMessageW,
            WM_ACTIVATE, WM_APP,
        },
    },
};

use super::app_state_handle;

/// Posted to the shell window: move focus back into the document once the
/// activation that asked for it has finished.
const WM_REFOCUS_DOCUMENT: u32 = WM_APP + 0x150;

/// `WM_ACTIVATE`'s low word when the window is deactivated.
const WA_INACTIVE: usize = 0;

/// Where keyboard focus was when the shell was last deactivated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Saved {
    /// A control of the shell's own (its raw window handle).
    Control(isize),
    /// A window of the WebView2 browser process: the document. WebView2
    /// takes focus through its controller, never through `SetFocus`.
    Document,
}

thread_local! {
    static SAVED: Cell<Option<Saved>> = const { Cell::new(None) };
}

pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_ACTIVATE => {
            if wparam.0 & 0xffff == WA_INACTIVE {
                remember(hwnd);
                return None;
            }
            // Activated while minimized: focus follows when it is restored.
            if (wparam.0 >> 16) & 0xffff != 0 {
                return None;
            }
            restore(hwnd).then_some(LRESULT(0))
        }
        WM_REFOCUS_DOCUMENT => {
            refocus_document(hwnd);
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// What to give focus back to, from the window that has it while the shell
/// is being deactivated.
fn saved_for(hwnd: HWND, focus: HWND) -> Option<Saved> {
    // SAFETY: plain window relationship queries.
    if focus.is_invalid() || focus == hwnd || !unsafe { IsChild(hwnd, focus) }.as_bool() {
        return None;
    }
    let mut process = 0;
    // SAFETY: writes the owning process id into a live local.
    unsafe { GetWindowThreadProcessId(focus, Some(&mut process)) };
    // SAFETY: no arguments.
    if process == unsafe { GetCurrentProcessId() } {
        Some(Saved::Control(focus.0 as isize))
    } else {
        Some(Saved::Document)
    }
}

/// `WM_ACTIVATE` with `WA_INACTIVE`: focus has not left yet.
fn remember(hwnd: HWND) {
    // SAFETY: reads this thread's focus window.
    let focus = unsafe { GetFocus() };
    SAVED.with(|saved| saved.set(saved_for(hwnd, focus)));
}

/// `WM_ACTIVATE` when the shell becomes active. True when focus was given
/// back (the default procedure must then not move it to the shell window).
fn restore(hwnd: HWND) -> bool {
    match SAVED.with(Cell::get) {
        Some(Saved::Control(raw)) => {
            let target = HWND(raw as *mut core::ffi::c_void);
            // SAFETY: window queries; a stale handle fails them.
            let usable = unsafe {
                IsWindow(Some(target)).as_bool()
                    && IsChild(hwnd, target).as_bool()
                    && IsWindowVisible(target).as_bool()
                    && IsWindowEnabled(target).as_bool()
            };
            if usable {
                // SAFETY: a live child window of this thread's shell.
                let _ = unsafe { SetFocus(Some(target)) };
            }
            usable
        }
        Some(Saved::Document) => {
            // The WebView2 controller is a COM call that can reenter: move
            // focus from the message loop instead of inside WM_ACTIVATE.
            // SAFETY: posts to this thread's own live window; no pointers.
            unsafe { PostMessageW(Some(hwnd), WM_REFOCUS_DOCUMENT, WPARAM(0), LPARAM(0)) }.is_ok()
        }
        None => false,
    }
}

/// From the message loop: the document had focus before the shell was
/// deactivated. Leaves focus alone when a click or a key has already put
/// it somewhere else; falls back to the tab strip when the document cannot
/// take it (as F6 does).
fn refocus_document(hwnd: HWND) {
    // SAFETY: reads this thread's focus window.
    let focus = unsafe { GetFocus() };
    if !(focus.is_invalid() || focus == hwnd) {
        return;
    }
    let Some(state) = (unsafe { app_state_handle(hwnd) }) else {
        return;
    };
    if super::split::refocus_document(&state) {
        return;
    }
    if let Some(controls) = crate::reentry::read(&state, |state| state.controls).flatten() {
        // SAFETY: a live child window of this thread's shell.
        let _ = unsafe { SetFocus(Some(controls.tabs)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_saved_for_no_focus_or_the_shell_itself() {
        let shell = HWND(0x1234 as *mut core::ffi::c_void);
        assert_eq!(saved_for(shell, HWND::default()), None);
        assert_eq!(saved_for(shell, shell), None);
    }
}
