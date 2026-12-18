//! The integrated frame (spec 4.1 and 5.1; UI revamp phase 6b, UI-39 to
//! UI-42): behind the temporary setting `UseIntegratedFrame`, on Windows
//! 11 and outside high contrast, the system caption goes and a 44-DIP
//! title band at the top of the client area holds the brand, the document
//! tabs and the caption buttons. The pure rules are in `crate::frame`.
//!
//! * `WM_NCCALCSIZE` removes the caption only; the left, right and bottom
//!   resize borders stay, and a maximized window loses the frame thickness
//!   at the top so it does not overhang the monitor.
//! * `WM_NCHITTEST` answers `HTCAPTION` for the band, `HTTOP` for its top
//!   edge, and `HTMINBUTTON`, `HTMAXBUTTON` (the Windows 11 snap-layouts
//!   flyout) and `HTCLOSE` for the caption buttons, which the shell paints
//!   itself (no child windows). The window keeps `WS_OVERLAPPEDWINDOW`, so
//!   Aero Snap, Win+Arrow, the system menu and double-click maximize stay
//!   the system's.
//! * `WM_GETTITLEBARINFOEX` reports the band and the painted buttons, so
//!   the system's title-bar UI Automation proxy (Minimize, Maximize or
//!   Restore, Close buttons) has the right bounds (spec 5.1, risk R-6).
//! * The band is opaque (the deck) in this phase. The Mica Alt backdrop is
//!   requested where allowed, but the frame is not extended into the band:
//!   the transparent tabs (DirectComposition) are phase 6c.
//!
//! Painting and hit testing never borrow the shell state: what they need
//! lives in a thread-local copy, set by `reflow`.

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO,
            DWMSBT_TABBEDWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DEFAULT, DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        },
        Gdi::{
            ClientToScreen, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject,
            FW_NORMAL, HDC, HGDIOBJ, InvalidateRect, ScreenToClient, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT,
        },
    },
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::{
        Controls::MARGINS,
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
        WindowsAndMessaging::{
            DefWindowProcW, GetClientRect, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON,
            HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW, SC_CLOSE,
            SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXPADDEDBORDER, SM_CYSIZEFRAME,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
            TITLEBARINFOEX, WM_GETTITLEBARINFOEX, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCHITTEST,
            WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
            WM_SYSCOMMAND,
        },
    },
};
use windows::core::w;

use super::{native_color, style};
use crate::{
    frame::{
        self, CaptionButton, FrameMode, Hit, backdrop_allowed, caption_buttons, frame_mode,
        integrated_possible,
    },
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, palette},
};

/// The close button's hover fill and its pressed step (spec 5.1 item 7),
/// with a white glyph.
const CLOSE_HOVER: u32 = 0xC4_2B_1C;
const CLOSE_PRESSED: u32 = 0xA3_24_17;
const CLOSE_GLYPH: u32 = 0xFF_FF_FF;
/// The caption glyphs: 10 DIPs, as the system draws them.
const GLYPH_SIZE: u32 = 10;
/// `STATE_SYSTEM_INVISIBLE` and `STATE_SYSTEM_OFFSCREEN` (oleacc).
const STATE_INVISIBLE: u32 = 0x8000;
const STATE_OFFSCREEN: u32 = 0x0001_0000;

#[derive(Clone, Copy)]
struct Frame {
    /// The saved `UseIntegratedFrame` and the Windows build, read once.
    setting: bool,
    build: u32,
    mode: FrameMode,
    /// The band and the chrome DPI it was laid out at (client pixels).
    band: PixelRect,
    dpi: u32,
    hot: Option<CaptionButton>,
    pressed: Option<CaptionButton>,
    active: bool,
}

thread_local! {
    static FRAME: Cell<Frame> = const {
        Cell::new(Frame {
            setting: false,
            build: 0,
            mode: FrameMode::Classic,
            band: PixelRect { x: 0, y: 0, width: 0, height: 0 },
            dpi: 96,
            hot: None,
            pressed: None,
            active: true,
        })
    };
}

fn get() -> Frame {
    FRAME.with(Cell::get)
}

fn update(f: impl FnOnce(&mut Frame)) -> Frame {
    FRAME.with(|cell| {
        let mut frame = cell.get();
        f(&mut frame);
        cell.set(frame);
        frame
    })
}

/// Whether the integrated frame is in use now.
pub(super) fn integrated() -> bool {
    get().mode == FrameMode::Integrated
}

/// Whether the saved setting can give the integrated frame on this
/// Windows build (high contrast aside). The menu strip is then the menu
/// outside high contrast.
pub(super) fn possible(setting: bool) -> bool {
    integrated_possible(super::update_native::os_build(), setting)
}

/// Reads the setting and the build and applies the frame for
/// `high_contrast`. Called once from `chrome::install` with no shell
/// state borrowed: the frame change sends `WM_NCCALCSIZE` and `WM_SIZE`.
pub(super) fn install(hwnd: HWND, setting: bool, high_contrast: bool) {
    let build = super::update_native::os_build();
    update(|frame| {
        frame.setting = setting;
        frame.build = build;
    });
    let _ = sync(hwnd, high_contrast);
}

/// Applies the frame mode for `high_contrast` (a live `WM_SETTINGCHANGE`
/// or `WM_THEMECHANGED`). Returns true when the mode changed: the caller
/// then lays out again and restores the tab order. Never called with the
/// shell state borrowed.
pub(super) fn sync(hwnd: HWND, high_contrast: bool) -> bool {
    let previous = get();
    let mode = frame_mode(previous.build, high_contrast, previous.setting);
    update(|frame| {
        frame.mode = mode;
        if mode == FrameMode::Classic {
            frame.band = PixelRect::default();
            frame.hot = None;
            frame.pressed = None;
        }
    });
    // With the setting off (or below Windows 11) the frame is never
    // integrated: no DWM call and no frame change, so the default shell
    // behaves exactly as before this phase.
    if !integrated_possible(previous.build, previous.setting) {
        return false;
    }
    apply_dwm(hwnd, mode, high_contrast, previous.build);
    if mode == previous.mode {
        return false;
    }
    // SAFETY: re-evaluates the non-client area of this thread's window;
    // sends WM_NCCALCSIZE and, when the client size changes, WM_SIZE.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    true
}

/// The DWM attributes of the frame: round corners and the Mica Alt
/// backdrop in the integrated frame, the system defaults in the classic
/// one. The frame is not extended into the client area: the band is
/// opaque until phase 6c (failures are ignored; Windows 10 lacks them).
fn apply_dwm(hwnd: HWND, mode: FrameMode, high_contrast: bool, build: u32) {
    let integrated = mode == FrameMode::Integrated;
    let corner = if integrated {
        DWMWCP_ROUND
    } else {
        DWMWCP_DEFAULT
    };
    let backdrop = if integrated && backdrop_allowed(build, high_contrast, transparency_enabled()) {
        DWMSBT_TABBEDWINDOW
    } else {
        DWMSBT_AUTO
    };
    // SAFETY: plain attribute writes on this thread's window with values
    // that live for the call.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast::<c_void>(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        if build >= frame::BACKDROP_BUILD {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast::<c_void>(),
                std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            );
        }
        let margins = MARGINS::default();
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

/// Windows "Transparency effects" (`EnableTransparency`, on when absent).
fn transparency_enabled() -> bool {
    let mut value = 1_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: reads one DWORD into a live local.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast::<c_void>()),
            Some(&mut size),
        )
    };
    status.is_err() || value != 0
}

/// `reflow`: the band (zero height in the classic frame) at the chrome
/// DPI. A moved band repaints the caption buttons.
pub(super) fn set_band(hwnd: HWND, band: PixelRect, dpi: u32) {
    let previous = get();
    update(|frame| {
        frame.band = band;
        frame.dpi = dpi;
    });
    if previous.band != band || previous.dpi != dpi {
        invalidate_buttons(hwnd);
    }
}

fn invalidate_buttons(hwnd: HWND) {
    let frame = get();
    if frame.band.height == 0 {
        return;
    }
    let buttons = caption_buttons(frame.band, frame.dpi);
    let area = to_rect(PixelRect {
        x: buttons[0].1.x,
        width: frame.band.right().saturating_sub(buttons[0].1.x),
        ..frame.band
    });
    // SAFETY: repaint request for this thread's window (the deck is
    // erased first).
    let _ = unsafe { InvalidateRect(Some(hwnd), Some(&area), true) };
}

fn to_rect(rect: PixelRect) -> RECT {
    RECT {
        left: i32::try_from(rect.x).unwrap_or(i32::MAX),
        top: i32::try_from(rect.y).unwrap_or(i32::MAX),
        right: i32::try_from(rect.right()).unwrap_or(i32::MAX),
        bottom: i32::try_from(rect.bottom()).unwrap_or(i32::MAX),
    }
}

fn point_of(lparam: LPARAM) -> POINT {
    POINT {
        x: i32::from((lparam.0 & 0xffff) as u16 as i16),
        y: i32::from(((lparam.0 >> 16) & 0xffff) as u16 as i16),
    }
}

fn button_of(code: usize) -> Option<CaptionButton> {
    match u32::try_from(code).ok()? {
        HTMINBUTTON => Some(CaptionButton::Minimize),
        HTMAXBUTTON => Some(CaptionButton::Maximize),
        HTCLOSE => Some(CaptionButton::Close),
        _ => None,
    }
}

fn maximized(hwnd: HWND) -> bool {
    // SAFETY: plain query of this thread's window.
    unsafe { IsZoomed(hwnd) }.as_bool()
}

/// The frame thickness at the window DPI: what a maximized window
/// overhangs the monitor by at the top.
fn frame_thickness(hwnd: HWND) -> i32 {
    // SAFETY: plain queries.
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// The client point of a screen point.
fn client_point(hwnd: HWND, mut point: POINT) -> POINT {
    // SAFETY: converts a live local for this thread's window.
    let _ = unsafe { ScreenToClient(hwnd, &mut point) };
    point
}

/// The non-client messages of the integrated frame; `None` leaves the
/// message to the shell (and `DefWindowProcW`). Nothing changes in the
/// classic frame.
pub(super) fn handle_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !integrated() {
        return None;
    }
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => {
            // SAFETY: for WM_NCCALCSIZE with wParam TRUE, lParam points to a
            // writable NCCALCSIZE_PARAMS for the duration of the message.
            let params = unsafe { (lparam.0 as *mut NCCALCSIZE_PARAMS).as_mut() }?;
            let top = params.rgrc[0].top;
            // The default keeps the left, right and bottom resize borders
            // (and the maximized insets on those sides).
            // SAFETY: the default processing of this message.
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            if result.0 != 0 {
                return Some(result);
            }
            // SAFETY: as above; the default processing does not free it.
            let params = unsafe { (lparam.0 as *mut NCCALCSIZE_PARAMS).as_mut() }?;
            params.rgrc[0].top = if maximized(hwnd) {
                top + frame_thickness(hwnd)
            } else {
                top
            };
            Some(LRESULT(0))
        }
        WM_NCHITTEST => {
            // The left, right and bottom borders are the system's.
            // SAFETY: the default processing of this message.
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            if result.0 != HTCLIENT as isize {
                return Some(result);
            }
            Some(LRESULT(hit_code(hwnd, point_of(lparam)) as isize))
        }
        WM_NCMOUSEMOVE => {
            let hot = button_of(wparam.0);
            let previous = get();
            if !previous.hot.eq(&hot) {
                update(|frame| frame.hot = hot);
                invalidate_buttons(hwnd);
            }
            // WM_NCMOUSELEAVE ends the hover.
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: a live local for this thread's window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            // Buttons: no default processing (it would draw the classic
            // buttons); the band: drag and the rest as the system does.
            hot.map(|_| LRESULT(0))
        }
        WM_NCMOUSELEAVE => {
            update(|frame| {
                frame.hot = None;
                frame.pressed = None;
            });
            invalidate_buttons(hwnd);
            None
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            let button = button_of(wparam.0)?;
            update(|frame| {
                frame.pressed = Some(button);
                frame.hot = Some(button);
            });
            invalidate_buttons(hwnd);
            Some(LRESULT(0))
        }
        WM_NCLBUTTONUP => {
            let button = button_of(wparam.0);
            let pressed = get().pressed;
            update(|frame| frame.pressed = None);
            invalidate_buttons(hwnd);
            let button = button?;
            if pressed == Some(button) {
                let command = match button {
                    CaptionButton::Minimize => SC_MINIMIZE,
                    CaptionButton::Maximize if maximized(hwnd) => SC_RESTORE,
                    CaptionButton::Maximize => SC_MAXIMIZE,
                    CaptionButton::Close => SC_CLOSE,
                };
                // Posted: the command runs after this message returns.
                // SAFETY: posts to this thread's own live window.
                let _ = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        WM_SYSCOMMAND,
                        WPARAM(command as usize),
                        LPARAM(0),
                    )
                };
            }
            Some(LRESULT(0))
        }
        WM_NCACTIVATE => {
            update(|frame| frame.active = wparam.0 != 0);
            invalidate_buttons(hwnd);
            None
        }
        WM_GETTITLEBARINFOEX => {
            // SAFETY: the default processing fills the caller's structure.
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            // SAFETY: for WM_GETTITLEBARINFOEX, lParam points to a writable
            // TITLEBARINFOEX (its cbSize set by the caller).
            if let Some(info) = unsafe { (lparam.0 as *mut TITLEBARINFOEX).as_mut() } {
                fill_title_bar_info(hwnd, info);
            }
            Some(result)
        }
        _ => None,
    }
}

/// The hit-test code of the screen `point` (already known to be in the
/// client area).
fn hit_code(hwnd: HWND, point: POINT) -> u32 {
    let frame = get();
    let point = client_point(hwnd, point);
    let mut client = RECT::default();
    // SAFETY: fills a live local for this thread's window.
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let width = u32::try_from(client.right.max(0)).unwrap_or(0);
    match frame::hit_test(
        point.x,
        point.y,
        width,
        frame.band,
        frame.dpi,
        window_dpi(hwnd),
        maximized(hwnd),
    ) {
        Hit::Client => HTCLIENT,
        Hit::Caption => HTCAPTION,
        Hit::Top => HTTOP,
        Hit::TopLeft => HTTOPLEFT,
        Hit::TopRight => HTTOPRIGHT,
        Hit::Button(CaptionButton::Minimize) => HTMINBUTTON,
        Hit::Button(CaptionButton::Maximize) => HTMAXBUTTON,
        Hit::Button(CaptionButton::Close) => HTCLOSE,
    }
}

/// The window DPI (not the interface zoom): the resize border follows the
/// monitor, as the system's borders do (risk R-8).
pub(super) fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: plain query.
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

/// Whether the shell window is maximized (the tab strip's hit test).
pub(super) fn is_maximized(hwnd: HWND) -> bool {
    maximized(hwnd)
}

/// The title band and the painted caption buttons in screen coordinates,
/// for the system's title-bar accessibility proxy.
fn fill_title_bar_info(hwnd: HWND, info: &mut TITLEBARINFOEX) {
    let frame = get();
    if frame.band.height == 0 {
        return;
    }
    let screen = |rect: PixelRect| {
        let mut origin = POINT::default();
        // SAFETY: converts a live local for this thread's window.
        let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
        let rect = to_rect(rect);
        RECT {
            left: rect.left + origin.x,
            top: rect.top + origin.y,
            right: rect.right + origin.x,
            bottom: rect.bottom + origin.y,
        }
    };
    info.rcTitleBar = screen(frame.band);
    // rgrect / rgstate: 0 title bar, 1 reserved, 2 minimize, 3 maximize,
    // 4 help, 5 close.
    for (button, rect) in caption_buttons(frame.band, frame.dpi) {
        let index = match button {
            CaptionButton::Minimize => 2,
            CaptionButton::Maximize => 3,
            CaptionButton::Close => 5,
        };
        info.rgrect[index] = screen(rect);
        info.rgstate[index] &= !(STATE_INVISIBLE | STATE_OFFSCREEN);
    }
    info.rgstate[0] &= !(STATE_INVISIBLE | STATE_OFFSCREEN);
}

/// Paints the caption buttons on the band in the shell window's
/// `WM_PAINT` (after `WM_ERASEBKGND` painted the deck). `theme` is `None`
/// while the state is busy: the buttons then wait for the next paint.
pub(super) fn paint(hwnd: HWND, dc: HDC, theme: Option<EffectiveTheme>) {
    let frame = get();
    let Some(theme) = theme else {
        return;
    };
    if frame.mode != FrameMode::Integrated || frame.band.height == 0 {
        return;
    }
    let colors = palette(theme);
    let zoomed = maximized(hwnd);
    let font = style::font(style::icon_face(), GLYPH_SIZE, FW_NORMAL, frame.dpi);
    // SAFETY: GDI calls on the paint DC of this WM_PAINT; the font is
    // selected, restored and deleted here.
    unsafe {
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        let _ = SetBkMode(dc, TRANSPARENT);
        for (button, rect) in caption_buttons(frame.band, frame.dpi) {
            let hot = frame.hot == Some(button);
            let pressed = hot && frame.pressed == Some(button);
            let close = button == CaptionButton::Close;
            let fill = match (close, hot, pressed) {
                (true, true, true) => Some(ColorSpec::Rgb(CLOSE_PRESSED)),
                (true, true, false) => Some(ColorSpec::Rgb(CLOSE_HOVER)),
                (false, true, true) => Some(colors.deck_pressed),
                (false, true, false) => Some(colors.deck_hover),
                _ => None,
            };
            let mut area = to_rect(rect);
            if let Some(fill) = fill {
                super::fill(dc, &area, native_color(fill));
            }
            let glyph = if close && hot {
                ColorSpec::Rgb(CLOSE_GLYPH)
            } else if frame.active {
                colors.text
            } else {
                colors.text_tertiary
            };
            let _ = SetTextColor(dc, native_color(glyph));
            let mut units = [0_u16; 2];
            let text = button.glyph(zoomed).encode_utf16(&mut units);
            style::draw_text(
                dc,
                text,
                &mut area,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        SelectObject(dc, previous);
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}
