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
//! * Phase 6c (UI-44 to UI-48): where `frame::band_mode` allows Mica, the
//!   frame is extended into the band (`DwmExtendFrameIntoClientArea`, top
//!   margin = the band), the band is erased black (alpha 0) so the Mica
//!   Alt backdrop shows, and the brand, the wordmark and the caption
//!   buttons paint with alpha through `render2d::paint_glass`. DWM draws
//!   its own caption buttons in an extended frame, so the caption-button
//!   group keeps an opaque face over them (UI-48). Otherwise the band is
//!   opaque (the deck), as in phase 6b. The mode follows transparency
//!   effects, high contrast, remote sessions and the tab strip's
//!   DirectComposition surface live.
//!
//! Painting and hit testing never borrow the shell state: what they need
//! lives in a thread-local copy, set by `reflow`.

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO,
            DWMSBT_TABBEDWINDOW, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND,
            DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
        },
        Gdi::{
            BeginPaint, ClientToScreen, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
            DeleteObject, EndPaint, FW_NORMAL, GetTextColor, HDC, HGDIOBJ, InvalidateRect,
            PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow, ScreenToClient,
            SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
    },
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::{
        Controls::MARGINS,
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DefWindowProcW, GetClientRect, GetParent, GetSystemMetrics, GetWindowRect,
            GetWindowTextW, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP,
            HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW, SC_CLOSE,
            SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXPADDEDBORDER, SM_CYSIZEFRAME,
            SM_REMOTESESSION, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_NOZORDER, SendMessageW, SetPropW, SetWindowPos, TITLEBARINFOEX, WM_APP,
            WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_GETTITLEBARINFOEX, WM_NCACTIVATE, WM_NCCALCSIZE,
            WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
            WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_SYSCOMMAND,
        },
    },
};
use windows::core::w;

use super::{native_color, style};
use crate::{
    frame::{
        self, BandMode, CaptionButton, FrameMode, Hit, backdrop_allowed, band_margin, band_mode,
        caption_buttons, frame_mode, integrated_possible,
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
/// Posted to the shell when the tab strip's composition surface was lost
/// or made again: the band mode is decided again (UI-47).
const WM_BAND_REFRESH: u32 = WM_APP + 0x70;
/// `WM_DWMCOMPOSITIONCHANGED`, `WM_DWMCOLORIZATIONCOLORCHANGED` and
/// `WM_DISPLAYCHANGE` (a remote session starts or ends): the band mode is
/// decided again. None is consumed.
const WM_DWMCOMPOSITIONCHANGED: u32 = 0x031E;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;
const WM_DISPLAYCHANGE: u32 = 0x007E;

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
    /// The last high-contrast state given to `sync`.
    high_contrast: bool,
    /// How the band paints now (phase 6c).
    band_mode: BandMode,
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
            high_contrast: false,
            band_mode: BandMode::Opaque,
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
pub(super) fn install(hwnd: HWND, setting: bool, high_contrast: bool, wordmark: HWND) {
    let build = super::update_native::os_build();
    update(|frame| {
        frame.setting = setting;
        frame.build = build;
    });
    if frame::wants_composition(build, setting) {
        // The wordmark paints with alpha on the Mica band (UI-45).
        // SAFETY: subclasses this thread's own STATIC control; removed on
        // WM_NCDESTROY.
        let _ = unsafe { SetWindowSubclass(wordmark, Some(wordmark_proc), WORDMARK_SUBCLASS, 0) };
    }
    let _ = sync(hwnd, high_contrast);
}

const WORDMARK_SUBCLASS: usize = 0x4D49_4341;

/// The wordmark static (2041) on the Mica band: its text through
/// Direct2D with alpha (GDI text on glass has none). It stays a plain
/// STATIC with the same text, so UI Automation exposes it as before; with
/// the opaque band it paints as before.
unsafe extern "system" fn wordmark_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND if band_is_mica() => LRESULT(1),
        WM_PAINT if band_is_mica() => {
            paint_wordmark(window);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: removes the subclass installed above.
            let _ = unsafe { RemoveWindowSubclass(window, Some(wordmark_proc), WORDMARK_SUBCLASS) };
            // SAFETY: default processing of this message.
            unsafe { DefSubclassProc(window, message, wparam, lparam) }
        }
        // SAFETY: default processing of every other message.
        _ => unsafe { DefSubclassProc(window, message, wparam, lparam) },
    }
}

fn paint_wordmark(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair of this WM_PAINT; the parent sets
    // the text colour on the paint DC as for the GDI paint.
    unsafe {
        let dc = BeginPaint(window, &mut paint);
        let mut client = RECT::default();
        let _ = GetClientRect(window, &mut client);
        let parent = GetParent(window).unwrap_or_default();
        SendMessageW(
            parent,
            WM_CTLCOLORSTATIC,
            Some(WPARAM(dc.0 as usize)),
            Some(LPARAM(window.0 as isize)),
        );
        let color = GetTextColor(dc);
        let mut units = [0_u16; 64];
        let length = usize::try_from(GetWindowTextW(window, &mut units)).unwrap_or(0);
        let text = String::from_utf16_lossy(&units[..length.min(units.len())]);
        let dpi = get().dpi;
        let _ = super::render2d::paint_glass(dc, &client, dpi, |canvas| {
            canvas.text(
                &text,
                &client,
                color,
                super::render2d::Font::new(
                    crate::theme::type_scale::WORDMARK,
                    super::render2d::Align::Leading,
                ),
            );
        });
        let _ = EndPaint(window, &paint);
    }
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
        frame.high_contrast = high_contrast;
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
    refresh_band(hwnd);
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
    }
}

/// The band mode for the conditions now: transparency effects, high
/// contrast, a remote session and the tab strip's composition surface.
fn decide_band(frame: Frame) -> BandMode {
    if frame.mode != FrameMode::Integrated {
        return BandMode::Opaque;
    }
    // SAFETY: a plain query.
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    band_mode(
        frame.mode,
        transparency_enabled(),
        frame.high_contrast,
        frame.build,
        remote,
        super::composition::healthy(),
    )
}

/// Decides the band mode again (a setting, DWM, display or composition
/// change) and applies it: the extended frame, a repaint of the band, its
/// children and the tab strip, and the `MarknexiaBandMode` window
/// property (1 opaque, 2 Mica) and `MarknexiaBandSurface` (1 no
/// composition surface, 2 hardware, 3 WARP) that the native gates read. Nothing at all
/// happens while the integrated frame is impossible (setting off).
pub(super) fn refresh_band(hwnd: HWND) {
    let frame = get();
    if !integrated_possible(frame.build, frame.setting) {
        return;
    }
    let mode = decide_band(frame);
    update(|frame| frame.band_mode = mode);
    apply_margins(hwnd);
    let value = match mode {
        BandMode::Opaque => 1_usize,
        BandMode::Mica => 2,
    };
    // SAFETY: a property of this thread's window; the value is a number,
    // not a handle (removed with the window).
    let _ = unsafe {
        SetPropW(
            hwnd,
            w!("MarknexiaBandMode"),
            Some(HANDLE(value as *mut c_void)),
        )
    };
    // `MarknexiaBandSurface`: 1 no composition surface, 2 hardware, 3
    // WARP (never 0: a zero property reads as absent).
    let surface = match (super::composition::healthy(), super::composition::on_warp()) {
        (false, _) => 1_usize,
        (true, false) => 2,
        (true, true) => 3,
    };
    // SAFETY: as above.
    let _ = unsafe {
        SetPropW(
            hwnd,
            w!("MarknexiaBandSurface"),
            Some(HANDLE(surface as *mut c_void)),
        )
    };
    if mode != frame.band_mode {
        redraw_band(hwnd);
    }
}

/// Posts a band-mode refresh to the shell `hwnd` (the tab strip's
/// composition surface changed health while painting).
pub(super) fn request_refresh(hwnd: HWND) {
    // SAFETY: posts to this thread's own live window.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_BAND_REFRESH, WPARAM(0), LPARAM(0)) };
}

/// The extended frame: the band with Mica, none otherwise (phase 6b).
fn apply_margins(hwnd: HWND) {
    let frame = get();
    let margins = MARGINS {
        cyTopHeight: band_margin(frame.band_mode, frame.band),
        ..MARGINS::default()
    };
    // SAFETY: a live local for this thread's window.
    let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
}

/// Repaints the band with its children (the wordmark, the tab strip).
fn redraw_band(hwnd: HWND) {
    let frame = get();
    if frame.band.height == 0 {
        return;
    }
    let area = to_rect(frame.band);
    // SAFETY: repaint request for this thread's window and its children.
    let _ = unsafe {
        RedrawWindow(
            Some(hwnd),
            Some(&area),
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        )
    };
}

/// Whether the band shows Mica now (the erase, the brand, the wordmark
/// and the tab strip paint transparent).
pub(super) fn band_is_mica() -> bool {
    get().band_mode == BandMode::Mica
}

/// The band (client pixels; zero height in the classic frame) and the
/// DPI it was laid out at.
pub(super) fn band() -> (PixelRect, u32) {
    let frame = get();
    (frame.band, frame.dpi)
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
        if previous.band_mode == BandMode::Mica {
            // The frame follows the band's height (DPI, zoom).
            apply_margins(hwnd);
            redraw_band(hwnd);
        }
    }
}

fn invalidate_buttons(hwnd: HWND) {
    let frame = get();
    if frame.band.height == 0 {
        return;
    }
    let area = button_block(hwnd, frame);
    // SAFETY: repaint request for this thread's window (the deck is
    // erased first).
    let _ = unsafe { InvalidateRect(Some(hwnd), Some(&area), true) };
}

/// The caption-button group to repaint: the three painted buttons and,
/// with Mica, the caption buttons DWM draws in the extended frame
/// (`DWMWA_CAPTION_BUTTON_BOUNDS`), which the group's opaque face covers
/// (UI-48). Client pixels, inside the band.
fn button_block(hwnd: HWND, frame: Frame) -> RECT {
    let buttons = caption_buttons(frame.band, frame.dpi);
    let mut block = to_rect(PixelRect {
        x: buttons[0].1.x,
        width: frame.band.right().saturating_sub(buttons[0].1.x),
        ..frame.band
    });
    if frame.band_mode != BandMode::Mica {
        return block;
    }
    let mut bounds = RECT::default();
    let mut window = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: reads into live locals for this thread's window.
    let known = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&mut bounds as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && GetWindowRect(hwnd, &mut window).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool()
    };
    if known && bounds.right > bounds.left && bounds.bottom > bounds.top {
        // The bounds are relative to the window's top-left corner.
        let dx = origin.x - window.left;
        let dy = origin.y - window.top;
        block.left = block.left.min(bounds.left - dx).max(0);
        let bottom = (bounds.bottom - dy).min(block.bottom);
        block.bottom = block.bottom.max(bottom);
    }
    block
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
    match message {
        WM_BAND_REFRESH => {
            refresh_band(hwnd);
            return Some(LRESULT(0));
        }
        WM_DWMCOMPOSITIONCHANGED | WM_DWMCOLORIZATIONCOLORCHANGED | WM_DISPLAYCHANGE => {
            refresh_band(hwnd);
        }
        _ => {}
    }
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
    if frame.band_mode == BandMode::Mica && paint_glass(hwnd, dc, frame, colors, zoomed) {
        return;
    }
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

/// The fill and glyph colours of `button` (spec 5.1 item 7).
fn button_colors(
    frame: Frame,
    button: CaptionButton,
    colors: &crate::theme::Palette,
) -> (Option<ColorSpec>, ColorSpec) {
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
    let glyph = if close && hot {
        ColorSpec::Rgb(CLOSE_GLYPH)
    } else if frame.active {
        colors.text
    } else {
        colors.text_tertiary
    };
    (fill, glyph)
}

/// The caption buttons on the Mica band (UI-45, UI-48): the group's
/// opaque deck face (it hides the buttons DWM draws in the extended
/// frame), the hover fills and the glyphs, with alpha, through Direct2D.
/// Returns false when nothing was drawn (the GDI path then paints).
fn paint_glass(
    hwnd: HWND,
    dc: HDC,
    frame: Frame,
    colors: crate::theme::Palette,
    zoomed: bool,
) -> bool {
    let block = button_block(hwnd, frame);
    super::render2d::paint_glass(dc, &block, frame.dpi, |canvas| {
        canvas.fill(&block, native_color(colors.deck));
        for (button, rect) in caption_buttons(frame.band, frame.dpi) {
            let area = to_rect(rect);
            let (fill, glyph) = button_colors(frame, button, &colors);
            if let Some(fill) = fill {
                canvas.fill(&area, native_color(fill));
            }
            canvas.glyph(button.glyph(zoomed), &area, native_color(glyph), GLYPH_SIZE);
        }
    })
}
