//! The status text control (1005) paints a shorter text than it holds
//! (UI-32). Its window text, and so its UI Automation name, keeps every
//! fact including the percent read ("2,101 words   10 min read   18% read
//! Modified 12 Dec 2026"); the bar draws the percent as a label next to its
//! meter, so the control paints the facts without it. The control stays a
//! plain STATIC (same style, class and UIA control type): a subclass
//! replaces only its painting.

use std::cell::RefCell;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, EndPaint,
        FillRect, HBRUSH, HDC, HGDIOBJ, PAINTSTRUCT, SelectObject,
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, GetParent, GetWindowTextLengthW, GetWindowTextW, SendMessageW,
            WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_GETFONT, WM_NCDESTROY, WM_PAINT,
        },
    },
};

const STATUS_SUBCLASS: usize = 0x5354_4154;

thread_local! {
    /// (the window text it belongs to, the text to paint): painted only
    /// while the control still holds that window text.
    static PAINTED: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

/// The status control paints `painted` while its window text is `text`.
/// Call before `SetWindowTextW`, which repaints the control.
pub(super) fn set_painted(text: &str, painted: &str) {
    PAINTED.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = (text != painted).then(|| (text.to_owned(), painted.to_owned()));
        }
    });
}

/// The text the control paints for its window text `text` (pure: the
/// stored pair applies only to the same window text).
pub(super) fn painted_for(text: &str) -> String {
    PAINTED.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|slot| {
                slot.as_ref()
                    .filter(|(full, _)| full == text)
                    .map(|(_, painted)| painted.clone())
            })
            .unwrap_or_else(|| text.to_owned())
    })
}

/// Installs the painting subclass on the status control.
pub(super) fn install(status: HWND) {
    // SAFETY: subclasses a control of this thread; the procedure removes
    // itself at WM_NCDESTROY.
    let _ = unsafe { SetWindowSubclass(status, Some(status_proc), STATUS_SUBCLASS, 0) };
}

fn window_text(window: HWND) -> String {
    // SAFETY: plain queries of this thread's control into a local buffer.
    let length = unsafe { GetWindowTextLengthW(window) }.max(0) as usize;
    let mut buffer = vec![0_u16; length + 1];
    let written = unsafe { GetWindowTextW(window, &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..written.min(length)])
}

/// Paints like the STATIC it is (SS_NOPREFIX, SS_CENTERIMAGE,
/// SS_ENDELLIPSIS): the parent's WM_CTLCOLORSTATIC colours and brush (so
/// themes and high contrast stay as before), the control's font, one
/// vertically centred line with an ellipsis at the end.
fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair on this thread's control; the
    // previous font is selected back; the brush belongs to the parent.
    unsafe {
        let dc: HDC = BeginPaint(window, &mut paint);
        if dc.is_invalid() {
            return;
        }
        let mut rect = RECT::default();
        let _ = GetClientRect(window, &mut rect);
        let brush = GetParent(window)
            .ok()
            .map(|parent| {
                SendMessageW(
                    parent,
                    WM_CTLCOLORSTATIC,
                    Some(WPARAM(dc.0 as usize)),
                    Some(LPARAM(window.0 as isize)),
                )
            })
            .map(|result| HBRUSH(result.0 as *mut _))
            .filter(|brush| !brush.is_invalid());
        if let Some(brush) = brush {
            FillRect(dc, &rect, brush);
        }
        let font = SendMessageW(window, WM_GETFONT, None, None);
        let previous = (font.0 != 0).then(|| SelectObject(dc, HGDIOBJ(font.0 as *mut _)));
        let mut text: Vec<u16> = painted_for(&window_text(window)).encode_utf16().collect();
        super::style::draw_text(
            dc,
            &mut text,
            &mut rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if let Some(previous) = previous {
            SelectObject(dc, previous);
        }
        let _ = EndPaint(window, &paint);
    }
}

unsafe extern "system" fn status_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_PAINT => {
            paint(window);
            LRESULT(0)
        }
        // WM_PAINT fills the whole control: no separate erase (no flicker).
        WM_ERASEBKGND => LRESULT(1),
        WM_NCDESTROY => {
            // SAFETY: removes this procedure from the control it was set on.
            let _ = unsafe { RemoveWindowSubclass(window, Some(status_proc), STATUS_SUBCLASS) };
            unsafe { DefSubclassProc(window, message, wparam, lparam) }
        }
        _ => unsafe { DefSubclassProc(window, message, wparam, lparam) },
    }
}
