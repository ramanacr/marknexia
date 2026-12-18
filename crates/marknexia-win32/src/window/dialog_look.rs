//! The shared dialog look (UI revamp P7, spec 5.11 items 1 to 8, UI-49 to
//! UI-55 in `compat/decisions/ui-revamp.md`).
//!
//! Every template dialog (`dialogs::Template`) runs through [`host_proc`]:
//! it applies the look and then hands each message to the dialog's own
//! procedure, so the control IDs, texts, tab order, access keys, Enter and
//! Esc, and the UI Automation names stay those of the system dialog box.
//!
//! The look: the `sheet` surface, `text` colours, an optional painted title
//! (`dialog_title`) and section headings (`section`), 8-DIP rounded cards
//! (`sheet_subtle` with a `hairline` edge), a 64-DIP footer band
//! (`sheet_subtle`, `hairline` top edge), 36-DIP push buttons (owner
//! decision D-3) painted through `NM_CUSTOMDRAW` (32-DIP face, 6-DIP
//! corners, the primary button in brand blue #2563EB with white text, a
//! 2-DIP `primary` focus ring), check boxes painted as toggle switches, and
//! the DWM frame (rounded corners, dark caption in dark themes, caption in
//! the `deck` colour). High contrast keeps the system colours, the classic
//! frame and the native button painting; only the sizes and the heading
//! fonts apply there.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::{COLORREF, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
                DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
            },
            Gdi::{
                DT_CALCRECT, DT_CENTER, DT_HIDEPREFIX, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
                DT_WORDBREAK, DeleteObject, FW_SEMIBOLD, HDC, HFONT, HGDIOBJ, MapWindowPoints,
                RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SelectObject,
                SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
            },
        },
        UI::{
            Controls::{
                CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED,
                CDRF_SKIPDEFAULT, NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR, SetWindowTheme,
            },
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                DI_NORMAL, DLGPROC, DestroyIcon, DrawIconEx, GW_CHILD, GW_HWNDNEXT, GWL_STYLE,
                GetClassNameW, GetClientRect, GetPropW, GetWindow, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, MapDialogRect, PostMessageW, RemovePropW,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetPropW,
                SetWindowLongPtrW, SetWindowPos, WINDOW_LONG_PTR_INDEX, WM_APP, WM_CTLCOLORBTN,
                WM_CTLCOLORDLG, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC,
                WM_DPICHANGED, WM_ERASEBKGND, WM_GETFONT, WM_INITDIALOG, WM_NCDESTROY, WM_NOTIFY,
                WM_SETFONT, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::{
    native_color,
    render2d::{self, Align, Font},
    style,
};
use crate::theme::{
    ColorSpec, EffectiveTheme, Palette, SystemColorRole, metrics, palette, radius, spacing,
    type_scale,
};

thread_local! {
    /// The shell's effective theme, kept by `window::apply_theme`. A dialog
    /// reads it when it opens (the shell defers theme changes while a
    /// dialog's nested loop runs).
    static THEME: Cell<EffectiveTheme> = const { Cell::new(EffectiveTheme::Light) };
}

/// Records the shell's effective theme for the dialogs opened next.
pub(super) fn set_theme(theme: EffectiveTheme) {
    THEME.with(|current| current.set(theme));
}

/// The window property that holds the [`Host`] of a dialog.
const HOST_PROPERTY: PCWSTR = w!("MarknexiaDialogLook");
/// Re-applies the look after a DPI, colour or high-contrast change.
const WM_LOOK_REFRESH: u32 = WM_APP + 0x7A;
/// `DWLP_MSGRESULT`: the result of a message a dialog procedure handled.
const MSG_RESULT: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(0);
const BS_TYPEMASK: i32 = 0xF;
const BS_PUSHBUTTON: i32 = 0x0;
const BS_DEFPUSHBUTTON: i32 = 0x1;
const BS_CHECKBOX: i32 = 0x2;
const BS_AUTOCHECKBOX: i32 = 0x3;
const BM_GETCHECK: u32 = 0x00F0;
const CB_SETITEMHEIGHT: u32 = 0x0153;
const WM_QUERYUISTATE: u32 = 0x0129;
const UISF_HIDEFOCUS: isize = 1;
const UISF_HIDEACCEL: isize = 2;
const LVM_SETBKCOLOR: u32 = 0x1001;
const LVM_SETTEXTCOLOR: u32 = 0x1024;
const LVM_SETTEXTBKCOLOR: u32 = 0x1026;

/// How a static text of a dialog is set (its id in [`LookSpec::roles`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TextRole {
    /// `dialog_title` (20 / 28, semibold): the About wordmark.
    Title,
    /// `section` (12 / 16, semibold) in `text_secondary`: group headings.
    Section,
    /// The dialog font in `text_secondary`: notes and the tagline.
    Secondary,
}

/// What a template adds to the shared look. Rectangles are dialog units.
#[derive(Clone, Debug, Default)]
pub(super) struct LookSpec {
    /// Where the dialog's own title is painted as a `dialog_title` heading
    /// (decorative: the window title already names the dialog for UIA).
    pub(super) title: Option<[i16; 4]>,
    /// Rounded `sheet_subtle` cards painted behind controls.
    pub(super) cards: Vec<[i16; 4]>,
    /// The brand symbol: its top-left corner (dialog units) and its size
    /// (DIPs), painted as vectors so it is crisp at every DPI.
    pub(super) symbol: Option<(i16, i16, u32)>,
    /// Static texts with a role (font and colour).
    pub(super) roles: Vec<(u16, TextRole)>,
    /// Drop-down lists get a 32-DIP selection field (spec 5.11 item 6).
    pub(super) tall_fields: bool,
}

/// A template dialog's procedure, its parameter, its look and the look's
/// state; it lives on the stack of `Template::run_with` for the modal call.
pub(super) struct Host {
    pub(super) procedure: DLGPROC,
    pub(super) parameter: isize,
    pub(super) spec: LookSpec,
    state: RefCell<Option<State>>,
}

impl Host {
    pub(super) fn new(procedure: DLGPROC, parameter: isize, spec: LookSpec) -> Self {
        Self {
            procedure,
            parameter,
            spec,
            state: RefCell::new(None),
        }
    }
}

/// The look of one open dialog (pixels, dialog client coordinates).
struct State {
    /// `None` in high contrast: system colours and native painting.
    colors: Option<Palette>,
    /// The window DPI at the interface zoom (fonts, faces).
    dpi: u32,
    fonts: Vec<HFONT>,
    title_font: Option<HFONT>,
    title: Option<RECT>,
    cards: Vec<RECT>,
    footer: Option<i32>,
    symbol: Option<RECT>,
}

impl Drop for State {
    fn drop(&mut self) {
        for font in self.fonts.drain(..) {
            // SAFETY: created by `apply`; the controls using them are gone
            // or have been given the replacement fonts.
            let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
        }
    }
}

// ---------------------------------------------------------------------------
// Pure geometry and colours (unit tested).
// ---------------------------------------------------------------------------

/// The dialog colours of `theme`: `None` in high contrast.
#[must_use]
pub(super) fn dialog_colors(theme: EffectiveTheme) -> Option<Palette> {
    (theme != EffectiveTheme::HighContrast).then(|| palette(theme))
}

/// `value` DIPs in pixels at `dpi`.
fn px(value: u32, dpi: u32) -> i32 {
    render2d::px(value, dpi)
}

/// The rows `top..bottom` resized to `height`, keeping their centre.
#[must_use]
pub(super) fn centered(top: i32, bottom: i32, height: i32) -> (i32, i32) {
    let centre = (top + bottom) / 2;
    let top = centre - height / 2;
    (top, top + height)
}

/// The footer band for push buttons whose centres are `centres`: its top
/// is half the 64-DIP band above the lowest button row's centre, and the
/// client area should end the other half below it. `None` without
/// buttons.
#[must_use]
pub(super) fn footer_band(centres: &[i32], dpi: u32) -> Option<(i32, i32)> {
    let lowest = centres.iter().copied().max()?;
    let half = px(FOOTER_HEIGHT / 2, dpi);
    Some((lowest - half, lowest + half))
}

/// The footer band height (spec 5.11 item 4).
pub(super) const FOOTER_HEIGHT: u32 = 64;

/// How far the lowest button row (centre `lowest`) moves down so that the
/// footer band starts 12 DIPs below `above`, the lowest bottom edge of the
/// other controls. Zero when they already clear it.
#[must_use]
pub(super) fn footer_shift(lowest: i32, above: Option<i32>, dpi: u32) -> i32 {
    let Some(above) = above else {
        return 0;
    };
    let top = lowest - px(FOOTER_HEIGHT / 2, dpi);
    (above + px(spacing::M, dpi) - top).max(0)
}

/// Whether `centre` belongs to the lowest button row `lowest`.
fn in_lowest_row(centre: i32, lowest: i32, dpi: u32) -> bool {
    (lowest - centre).abs() <= px(spacing::XS, dpi)
}

/// The 32-DIP face of a push button inside its 36-DIP hit `rect`: 2 DIPs
/// in on every side, room for the focus ring outside it.
#[must_use]
pub(super) fn button_face(rect: &RECT, dpi: u32) -> RECT {
    let ring = px(metrics::FOCUS_RING, dpi);
    let height = px(metrics::DIALOG_BUTTON_FACE, dpi).min(rect.bottom - rect.top);
    let (top, bottom) = centered(rect.top, rect.bottom, height);
    RECT {
        left: rect.left + ring,
        top,
        right: rect.right - ring,
        bottom,
    }
}

/// The 40 × 20-DIP toggle track at the left of a check box's `rect`,
/// vertically centred.
#[must_use]
pub(super) fn toggle_track(rect: &RECT, dpi: u32) -> RECT {
    let ring = px(metrics::FOCUS_RING, dpi) + 1;
    let height = px(TOGGLE_HEIGHT, dpi);
    let (top, bottom) = centered(rect.top, rect.bottom, height);
    RECT {
        left: rect.left + ring,
        top,
        right: rect.left + ring + px(TOGGLE_WIDTH, dpi),
        bottom,
    }
}

const TOGGLE_WIDTH: u32 = 40;
const TOGGLE_HEIGHT: u32 = 20;
const TOGGLE_KNOB: u32 = 12;

/// The knob of a toggle `track`: 12 DIPs, 4 DIPs in from the left (off) or
/// the right (on).
#[must_use]
pub(super) fn toggle_knob(track: &RECT, on: bool, dpi: u32) -> RECT {
    let size = px(TOGGLE_KNOB, dpi);
    let inset = px(spacing::XS, dpi);
    let (top, bottom) = centered(track.top, track.bottom, size);
    let left = if on {
        track.right - inset - size
    } else {
        track.left + inset
    };
    RECT {
        left,
        top,
        right: left + size,
        bottom,
    }
}

/// The state of a painted push button.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ButtonState {
    /// The default (primary) button (`BS_DEFPUSHBUTTON`).
    pub(super) primary: bool,
    pub(super) hot: bool,
    pub(super) pressed: bool,
    pub(super) disabled: bool,
}

/// The fill, edge and text colours of a push button face.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Face {
    pub(super) fill: ColorSpec,
    pub(super) stroke: Option<ColorSpec>,
    pub(super) text: ColorSpec,
}

/// The brand action colour and the text on it. The dialogs' primary button
/// and an "on" toggle use them in every theme (UI-50): Sepia and Dusk keep
/// their own `primary_fill` for the chrome.
pub(super) const BRAND_BLUE: ColorSpec = ColorSpec::Rgb(0x2563EB);
pub(super) const ON_BRAND: ColorSpec = ColorSpec::Rgb(0xFFFFFF);

/// The face of a push button in `state` (spec 5.11 item 5): the primary
/// button is brand blue ([`BRAND_BLUE`], #2563EB) with white text in every
/// theme, darker when hot or pressed; the others are `sheet` with a
/// `hairline` edge, `deck_hover` and `deck_pressed` under the pointer. A
/// disabled button is `sheet_subtle` with `text_tertiary` text.
#[must_use]
pub(super) fn face(colors: &Palette, state: ButtonState) -> Face {
    const BLACK: ColorSpec = ColorSpec::Rgb(0x000000);
    if state.disabled {
        return Face {
            fill: colors.sheet_subtle,
            stroke: Some(colors.hairline),
            text: colors.text_tertiary,
        };
    }
    if state.primary {
        let fill = if state.pressed {
            BRAND_BLUE.mix(BLACK, 24)
        } else if state.hot {
            BRAND_BLUE.mix(BLACK, 12)
        } else {
            BRAND_BLUE
        };
        return Face {
            fill,
            stroke: None,
            text: ON_BRAND,
        };
    }
    let fill = if state.pressed {
        colors.deck_pressed
    } else if state.hot {
        colors.deck_hover
    } else {
        colors.sheet
    };
    Face {
        fill,
        stroke: Some(colors.hairline),
        text: colors.text,
    }
}

/// The background under `rect` (dialog client pixels): the footer band, a
/// card, or the sheet.
fn background_at(colors: &Palette, state: &State, rect: &RECT) -> ColorSpec {
    let centre = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    if state.footer.is_some_and(|top| centre.y >= top) {
        return colors.sheet_subtle;
    }
    let inside = |card: &RECT| {
        centre.x >= card.left
            && centre.x < card.right
            && centre.y >= card.top
            && centre.y < card.bottom
    };
    if state.cards.iter().any(inside) {
        colors.sheet_subtle
    } else {
        colors.sheet
    }
}

// ---------------------------------------------------------------------------
// The host procedure.
// ---------------------------------------------------------------------------

/// The dialog procedure of every template dialog: the look first, then the
/// dialog's own procedure (`Host::procedure`), which gets its own
/// `WM_INITDIALOG` parameter.
pub(super) unsafe extern "system" fn host_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    if message == WM_INITDIALOG {
        // SAFETY: lParam is the `Host` of `Template::run_with`, alive for
        // the modal call.
        let Some(host) = (unsafe { (lparam.0 as *const Host).as_ref() }) else {
            return 1;
        };
        // SAFETY: stores the pointer on this dialog until WM_NCDESTROY.
        let _ = unsafe { SetPropW(dialog, HOST_PROPERTY, Some(HANDLE(lparam.0 as *mut c_void))) };
        apply(dialog, host);
        return forward(host, dialog, message, wparam, LPARAM(host.parameter));
    }
    // SAFETY: the pointer stored at WM_INITDIALOG (null before it).
    let pointer = unsafe { GetPropW(dialog, HOST_PROPERTY) };
    // SAFETY: as above; the host outlives the dialog.
    let Some(host) = (unsafe { (pointer.0 as *const Host).as_ref() }) else {
        return 0;
    };
    if let Some(result) = handle(dialog, host, message, wparam, lparam) {
        return result;
    }
    let result = forward(host, dialog, message, wparam, lparam);
    if message == WM_NCDESTROY {
        // SAFETY: removes the property set at WM_INITDIALOG.
        let _ = unsafe { RemovePropW(dialog, HOST_PROPERTY) };
        drop(host.state.borrow_mut().take());
    }
    result
}

fn forward(host: &Host, dialog: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match host.procedure {
        // SAFETY: the dialog's own procedure, called as the dialog manager
        // would call it.
        Some(procedure) => unsafe { procedure(dialog, message, wparam, lparam) },
        None => 0,
    }
}

/// Sets `result` as the message result of a handled message.
fn handled(dialog: HWND, result: isize) -> Option<isize> {
    // SAFETY: DWLP_MSGRESULT of this dialog.
    unsafe { SetWindowLongPtrW(dialog, MSG_RESULT, result) };
    Some(1)
}

fn handle(
    dialog: HWND,
    host: &Host,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<isize> {
    match message {
        WM_DPICHANGED | WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            // A colour broadcast matters only when high contrast turned on
            // or off (the look itself never sends one, so this cannot
            // loop). The dialog manager rescales the template first; the
            // look is applied again afterwards.
            if message != WM_DPICHANGED {
                let state = host.state.try_borrow().ok()?;
                let classic = state.as_ref().is_some_and(|state| state.colors.is_none());
                if classic == (effective_theme() == EffectiveTheme::HighContrast) {
                    return None;
                }
            }
            // SAFETY: posts to this dialog.
            let _ = unsafe { PostMessageW(Some(dialog), WM_LOOK_REFRESH, WPARAM(0), LPARAM(0)) };
            None
        }
        WM_LOOK_REFRESH => {
            apply(dialog, host);
            // SAFETY: repaints this dialog and its controls.
            let _ = unsafe {
                RedrawWindow(
                    Some(dialog),
                    None,
                    None,
                    RDW_ERASE | RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME,
                )
            };
            Some(1)
        }
        WM_ERASEBKGND => {
            let state = host.state.try_borrow().ok()?;
            let state = state.as_ref()?;
            paint_background(dialog, HDC(wparam.0 as *mut c_void), state);
            handled(dialog, 1)
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX
        | WM_CTLCOLORBTN => {
            let state = host.state.try_borrow().ok()?;
            let state = state.as_ref()?;
            let colors = state.colors.as_ref()?;
            control_color(
                dialog,
                &host.spec,
                state,
                colors,
                message,
                HDC(wparam.0 as *mut c_void),
                HWND(lparam.0 as *mut c_void),
            )
        }
        WM_NOTIFY => {
            // SAFETY: WM_NOTIFY's lParam is an NMHDR for the call.
            let header = unsafe { (lparam.0 as *const NMHDR).as_ref() }?;
            if header.code != NM_CUSTOMDRAW || class_of(header.hwndFrom) != "button" {
                return None;
            }
            let state = host.state.try_borrow().ok()?;
            let state = state.as_ref()?;
            let colors = state.colors.as_ref()?;
            // SAFETY: NM_CUSTOMDRAW from a button carries an NMCUSTOMDRAW.
            let draw = unsafe { (lparam.0 as *const NMCUSTOMDRAW).as_ref() }?;
            if draw.dwDrawStage != CDDS_PREPAINT {
                return None;
            }
            paint_button(dialog, state, colors, draw)
                .then(|| handled(dialog, CDRF_SKIPDEFAULT as isize))
                .flatten()
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Applying the look.
// ---------------------------------------------------------------------------

fn class_of(window: HWND) -> String {
    let mut buffer = [0_u16; 64];
    // SAFETY: a live local buffer.
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0)]).to_ascii_lowercase()
}

fn children(dialog: HWND) -> Vec<HWND> {
    let mut found = Vec::new();
    // SAFETY: plain walk of this dialog's child windows.
    let mut next = unsafe { GetWindow(dialog, GW_CHILD) }.ok();
    while let Some(child) = next {
        found.push(child);
        // SAFETY: as above.
        next = unsafe { GetWindow(child, GW_HWNDNEXT) }.ok();
    }
    found
}

/// `child`'s rectangle in `dialog` client coordinates.
fn rect_in(dialog: HWND, child: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: plain queries; the rectangle is a live local seen as two
    // points.
    unsafe {
        let _ = GetWindowRect(child, &mut rect);
        let points = std::slice::from_raw_parts_mut((&raw mut rect).cast::<POINT>(), 2);
        MapWindowPoints(None, Some(dialog), points);
    }
    rect
}

fn button_type(window: HWND) -> i32 {
    // SAFETY: plain style query.
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) };
    style & BS_TYPEMASK
}

fn is_push(window: HWND) -> bool {
    matches!(button_type(window), BS_PUSHBUTTON | BS_DEFPUSHBUTTON)
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: plain messages to this dialog's own windows.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn dialog_rect(dialog: HWND, rect: [i16; 4]) -> RECT {
    let [x, y, width, height] = rect.map(i32::from);
    let mut rect = RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    };
    // SAFETY: converts dialog units of this dialog in a live local.
    let _ = unsafe { MapDialogRect(dialog, &mut rect) };
    rect
}

pub(super) fn effective_theme() -> EffectiveTheme {
    if super::high_contrast() {
        EffectiveTheme::HighContrast
    } else {
        THEME.with(Cell::get)
    }
}

/// Applies (or re-applies) the look to `dialog`.
fn apply(dialog: HWND, host: &Host) {
    let theme = effective_theme();
    let colors = dialog_colors(theme);
    // SAFETY: plain DPI query of this dialog.
    let window_dpi = unsafe { GetDpiForWindow(dialog) }.max(96);
    let dpi = crate::zoom::chrome_dpi(window_dpi);
    // Hit heights never go below the window DPI, so a zoom under 100 %
    // keeps the 36-DIP minimum.
    let target_dpi = dpi.max(window_dpi);
    frame(dialog, theme, colors.as_ref());

    // Fonts for the static texts with a role.
    let mut fonts = Vec::new();
    let title_font = style::font(
        style::text_face(),
        type_scale::DIALOG_TITLE.size,
        FW_SEMIBOLD,
        dpi,
    );
    fonts.push(title_font);
    let section_font = style::font(
        style::text_face(),
        type_scale::SECTION.size,
        FW_SEMIBOLD,
        dpi,
    );
    fonts.push(section_font);
    for (id, role) in &host.spec.roles {
        let font = match role {
            TextRole::Title => title_font,
            TextRole::Section => section_font,
            TextRole::Secondary => continue,
        };
        // SAFETY: plain lookup of a child of this dialog.
        if let Ok(control) = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(dialog), i32::from(*id))
        } {
            send(control, WM_SETFONT, font.0 as usize, 1);
        }
    }

    // 36-DIP push buttons (D-3), centred on their template slot.
    let hit = px(metrics::DIALOG_BUTTON_HIT, target_dpi);
    let mut centres = Vec::new();
    let mut others = Vec::new();
    for child in children(dialog) {
        let class = class_of(child);
        let rect = rect_in(dialog, child);
        if class == "button" && is_push(child) {
            let (top, _) = centered(rect.top, rect.bottom, hit);
            // SAFETY: moves this dialog's own control.
            let _ = unsafe {
                SetWindowPos(
                    child,
                    None,
                    rect.left,
                    top,
                    rect.right - rect.left,
                    hit,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            centres.push((child, top + hit / 2));
        } else {
            others.push((child, rect));
        }
        if host.spec.tall_fields && class == "combobox" {
            // The selection field without the combo box's own border.
            let field = px(metrics::DIALOG_BUTTON_FACE, dpi) - 6;
            send(child, CB_SETITEMHEIGHT, usize::MAX, field as isize);
        }
        if let Some(colors) = colors.as_ref() {
            theme_control(child, &class, theme, colors);
        } else {
            // SAFETY: theme names are static strings; null restores the
            // default visual style.
            let _ = unsafe { SetWindowTheme(child, PCWSTR::null(), PCWSTR::null()) };
        }
    }

    // The footer band. The lowest button row moves down when other
    // controls reach into the band, and the client area ends half a band
    // below the row's centre.
    let mut footer = None;
    if let Some(lowest) = centres.iter().map(|(_, centre)| *centre).max() {
        let row: Vec<HWND> = centres
            .iter()
            .filter(|(_, centre)| in_lowest_row(*centre, lowest, target_dpi))
            .map(|(button, _)| *button)
            .collect();
        let above = others
            .iter()
            .map(|(_, rect)| rect.bottom)
            .chain(
                centres
                    .iter()
                    .filter(|(button, _)| !row.contains(button))
                    .map(|(_, centre)| centre + hit / 2),
            )
            .max();
        let shift = footer_shift(lowest, above, target_dpi);
        if shift > 0 {
            for button in &row {
                let rect = rect_in(dialog, *button);
                // SAFETY: moves this dialog's own control.
                let _ = unsafe {
                    SetWindowPos(
                        *button,
                        None,
                        rect.left,
                        rect.top + shift,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
        }
        if let Some((top, bottom)) = footer_band(&[lowest + shift], target_dpi) {
            footer = Some(top);
            resize_client(dialog, bottom);
        }
    }

    let symbol = host.spec.symbol.map(|(x, y, size)| {
        let origin = dialog_rect(dialog, [x, y, 0, 0]);
        let size = px(size, dpi);
        RECT {
            left: origin.left,
            top: origin.top,
            right: origin.left + size,
            bottom: origin.top + size,
        }
    });
    let state = State {
        colors,
        dpi,
        fonts,
        title_font: Some(title_font),
        title: host.spec.title.map(|rect| dialog_rect(dialog, rect)),
        cards: host
            .spec
            .cards
            .iter()
            .map(|card| dialog_rect(dialog, *card))
            .collect(),
        footer,
        symbol,
    };
    // The previous state (and its fonts) goes after the controls have the
    // new fonts.
    let previous = host.state.replace(Some(state));
    drop(previous);
}

/// Makes the client area end at `bottom` (pixels).
fn resize_client(dialog: HWND, bottom: i32) {
    let mut client = RECT::default();
    let mut window = RECT::default();
    // SAFETY: plain queries and a resize of this dialog.
    unsafe {
        if GetClientRect(dialog, &mut client).is_err()
            || GetWindowRect(dialog, &mut window).is_err()
        {
            return;
        }
        let change = bottom - client.bottom;
        if change == 0 {
            return;
        }
        let _ = SetWindowPos(
            dialog,
            None,
            0,
            0,
            window.right - window.left,
            window.bottom - window.top + change,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The DWM frame (spec 5.11 item 1): rounded corners, a dark caption in the
/// dark themes and the caption in the `deck` colour; high contrast keeps
/// the system frame.
fn frame(dialog: HWND, theme: EffectiveTheme, colors: Option<&Palette>) {
    const COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
    let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
        // SAFETY: a live local value of the documented size.
        let _ = unsafe {
            DwmSetWindowAttribute(
                dialog,
                attribute,
                (&raw const value).cast::<c_void>(),
                std::mem::size_of_val(&value) as u32,
            )
        };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(theme.is_dark()));
    match colors {
        Some(colors) => {
            set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
            set(DWMWA_CAPTION_COLOR, native_color(colors.deck).0);
            set(DWMWA_TEXT_COLOR, native_color(colors.text).0);
            set(DWMWA_BORDER_COLOR, native_color(colors.hairline).0);
        }
        None => {
            set(DWMWA_CAPTION_COLOR, COLOR_DEFAULT);
            set(DWMWA_TEXT_COLOR, COLOR_DEFAULT);
            set(DWMWA_BORDER_COLOR, COLOR_DEFAULT);
        }
    }
}

/// Dark visual styles for the system controls in the dark themes (the
/// shell's own choice for its lists and fields), the default elsewhere, and
/// the list view colours.
fn theme_control(control: HWND, class: &str, theme: EffectiveTheme, colors: &Palette) {
    let dark = theme.is_dark();
    let name = match class {
        "combobox" if dark => w!("DarkMode_CFD"),
        "edit" | "listbox" | "syslistview32" if dark => w!("DarkMode_Explorer"),
        _ => PCWSTR::null(),
    };
    if class != "button" {
        // SAFETY: theme names are static strings.
        let _ = unsafe { SetWindowTheme(control, name, PCWSTR::null()) };
    }
    if class == "syslistview32" {
        let sheet = native_color(colors.sheet).0 as isize;
        send(control, LVM_SETBKCOLOR, 0, sheet);
        send(control, LVM_SETTEXTBKCOLOR, 0, sheet);
        send(
            control,
            LVM_SETTEXTCOLOR,
            0,
            native_color(colors.text).0 as isize,
        );
    }
}

fn role_of(spec: &LookSpec, control: HWND) -> Option<TextRole> {
    // SAFETY: plain query of a child of this dialog.
    let id = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(control) };
    spec.roles
        .iter()
        .find(|(role_id, _)| i32::from(*role_id) == id)
        .map(|(_, role)| *role)
}

#[allow(clippy::too_many_arguments)]
fn control_color(
    dialog: HWND,
    spec: &LookSpec,
    state: &State,
    colors: &Palette,
    message: u32,
    dc: HDC,
    control: HWND,
) -> Option<isize> {
    let (background, text) = match message {
        WM_CTLCOLORDLG => (colors.sheet, colors.text),
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => (colors.sheet, colors.text),
        _ if class_of(control) == "edit" => (colors.sheet, colors.text),
        _ => {
            let background = background_at(colors, state, &rect_in(dialog, control));
            let text = match role_of(spec, control) {
                Some(TextRole::Section | TextRole::Secondary) => colors.text_secondary,
                _ => colors.text,
            };
            (background, text)
        }
    };
    let (background, text) = (native_color(background), native_color(text));
    // SAFETY: the DC belongs to this WM_CTLCOLOR* message.
    unsafe {
        SetTextColor(dc, text);
        SetBkColor(dc, background);
    }
    Some(style::brush(background).0 as isize)
}

// ---------------------------------------------------------------------------
// Painting.
// ---------------------------------------------------------------------------

fn window_text(window: HWND) -> Vec<u16> {
    // SAFETY: plain text query into a buffer of the reported length.
    let length = unsafe { GetWindowTextLengthW(window) };
    let mut buffer = vec![0_u16; usize::try_from(length).unwrap_or(0) + 1];
    // SAFETY: as above.
    let copied = unsafe { GetWindowTextW(window, &mut buffer) };
    buffer.truncate(usize::try_from(copied).unwrap_or(0));
    buffer
}

/// The dialog background: the sheet, the cards, the footer band, the title
/// and the brand symbol. High contrast: the system button face, the title
/// in button text and the symbol.
fn paint_background(dialog: HWND, dc: HDC, state: &State) {
    let mut client = RECT::default();
    // SAFETY: plain query of this dialog.
    let _ = unsafe { GetClientRect(dialog, &mut client) };
    let title = state
        .title
        .map(|rect| (rect, String::from_utf16_lossy(&window_text(dialog))));
    let Some(colors) = state.colors.as_ref() else {
        let face = native_color(ColorSpec::System(SystemColorRole::ButtonFace));
        style::fill_round(dc, &client, face, 0);
        if let Some((rect, text)) = &title {
            gdi_text(
                dc,
                text,
                *rect,
                native_color(ColorSpec::System(SystemColorRole::ButtonText)),
                state.title_font,
            );
        }
        if let Some(rect) = state.symbol {
            gdi_symbol(dc, &rect);
        }
        return;
    };
    let sheet = native_color(colors.sheet);
    let subtle = native_color(colors.sheet_subtle);
    let hairline = native_color(colors.hairline);
    let text = native_color(colors.text);
    let card_radius = px(radius::SURFACE, state.dpi);
    let footer = state.footer.map(|top| RECT { top, ..client });
    let line = state.footer.map(|top| RECT {
        top,
        bottom: top + (state.dpi / 96).max(1) as i32,
        ..client
    });
    let painted = render2d::paint(dc, &client, state.dpi, |canvas| {
        canvas.fill(&client, sheet);
        for card in &state.cards {
            canvas.fill_round(card, subtle, card_radius);
            canvas.stroke_round(card, hairline, card_radius, 1);
        }
        if let (Some(footer), Some(line)) = (footer, line) {
            canvas.fill(&footer, subtle);
            canvas.fill(&line, hairline);
        }
        if let Some((rect, title)) = &title {
            canvas.text(
                title,
                rect,
                text,
                Font::new(type_scale::DIALOG_TITLE, Align::Leading),
            );
        }
        if let Some(rect) = &state.symbol {
            canvas.symbol(rect);
        }
    });
    if painted {
        return;
    }
    style::fill_round(dc, &client, sheet, 0);
    for card in &state.cards {
        style::fill_round(dc, card, subtle, card_radius);
        style::frame_round(dc, card, hairline, card_radius);
    }
    if let (Some(footer), Some(line)) = (footer, line) {
        style::fill_round(dc, &footer, subtle, 0);
        style::fill_round(dc, &line, hairline, 0);
    }
    if let Some((rect, title)) = &title {
        gdi_text(dc, title, *rect, text, state.title_font);
    }
    if let Some(rect) = state.symbol {
        gdi_symbol(dc, &rect);
    }
}

fn gdi_text(dc: HDC, text: &str, mut rect: RECT, color: COLORREF, font: Option<HFONT>) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: the DC belongs to the current paint; the previous font is
    // selected back.
    unsafe {
        let previous = font.map(|font| SelectObject(dc, HGDIOBJ(font.0)));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        style::draw_text(
            dc,
            &mut wide,
            &mut rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        if let Some(previous) = previous {
            SelectObject(dc, previous);
        }
    }
}

/// The brand symbol from the embedded PNG (high contrast and the GDI
/// fallback).
fn gdi_symbol(dc: HDC, rect: &RECT) {
    let size = rect.right - rect.left;
    let Some(icon) = super::toolbar::brand_icon(u32::try_from(size).unwrap_or(64)) else {
        return;
    };
    // SAFETY: the icon was made above and is destroyed after drawing.
    unsafe {
        let _ = DrawIconEx(
            dc, rect.left, rect.top, icon, size, size, 0, None, DI_NORMAL,
        );
        let _ = DestroyIcon(icon);
    }
}

/// Paints a push button or a check box (a toggle switch). `false` leaves
/// the control to its own painting.
fn paint_button(dialog: HWND, state: &State, colors: &Palette, draw: &NMCUSTOMDRAW) -> bool {
    let button = draw.hdr.hwndFrom;
    let kind = button_type(button);
    let toggle = matches!(kind, BS_CHECKBOX | BS_AUTOCHECKBOX);
    if !toggle && !is_push(button) {
        return false;
    }
    let flags = draw.uItemState;
    let ui = send(button, WM_QUERYUISTATE, 0, 0);
    let show_focus = flags.contains(CDIS_FOCUS) && ui & UISF_HIDEFOCUS == 0;
    let hide_prefix = ui & UISF_HIDEACCEL != 0;
    let disabled = flags.contains(CDIS_DISABLED);
    let hot = flags.contains(CDIS_HOT);
    let rect = draw.rc;
    let background = native_color(background_at(colors, state, &rect_in(dialog, button)));
    let dpi = state.dpi;
    let mut text = window_text(button);
    // SAFETY: the button's font, owned by the dialog.
    let font = HFONT(send(button, WM_GETFONT, 0, 0) as *mut c_void);
    let primary = native_color(colors.primary);
    let ring = px(metrics::FOCUS_RING, dpi);
    let dc = draw.hdc;
    let prefix = if hide_prefix {
        DT_HIDEPREFIX
    } else {
        Default::default()
    };

    if toggle {
        let on = send(button, BM_GETCHECK, 0, 0) == 1;
        let track = toggle_track(&rect, dpi);
        let knob = toggle_knob(&track, on, dpi);
        let pill = (track.bottom - track.top) / 2;
        let (fill, edge, dot) = match (disabled, on) {
            (true, _) => (
                colors.sheet_subtle,
                colors.text_tertiary,
                colors.text_tertiary,
            ),
            (false, true) => (
                if hot {
                    BRAND_BLUE.mix(ColorSpec::Rgb(0), 12)
                } else {
                    BRAND_BLUE
                },
                BRAND_BLUE,
                ON_BRAND,
            ),
            (false, false) => (
                if hot {
                    colors.deck_hover
                } else {
                    background_at(colors, state, &rect_in(dialog, button))
                },
                colors.stroke_strong,
                colors.text_secondary,
            ),
        };
        let (fill, edge, dot) = (native_color(fill), native_color(edge), native_color(dot));
        let focus_rect = style::inset(&track, -(ring + 1), -(ring + 1));
        let painted = render2d::paint(dc, &rect, dpi, |canvas| {
            canvas.fill(&rect, background);
            canvas.fill_round(&track, fill, pill);
            canvas.stroke_round(&track, edge, pill, 1);
            canvas.fill_round(&knob, dot, (knob.bottom - knob.top) / 2);
            if show_focus {
                canvas.focus_ring(&focus_rect, primary, pill + ring + 1);
            }
        });
        if !painted {
            style::fill_round(dc, &rect, background, 0);
            style::fill_round(dc, &track, fill, pill);
            style::frame_round(dc, &track, edge, pill);
            style::fill_round(dc, &knob, dot, (knob.bottom - knob.top) / 2);
            if show_focus {
                style::frame_round(dc, &focus_rect, primary, pill + ring);
            }
        }
        let label_color = native_color(if disabled {
            colors.text_tertiary
        } else {
            colors.text
        });
        let mut label = RECT {
            left: track.right + px(spacing::S, dpi) + ring,
            ..rect
        };
        // SAFETY: the DC belongs to this custom draw; the previous font is
        // selected back.
        unsafe {
            let previous = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, label_color);
            let mut measure = label;
            style::draw_text(
                dc,
                &mut text,
                &mut measure,
                DT_WORDBREAK | DT_CALCRECT | prefix,
            );
            let height = measure.bottom - measure.top;
            let (top, bottom) = centered(label.top, label.bottom, height);
            label.top = top.max(rect.top);
            label.bottom = bottom.min(rect.bottom);
            style::draw_text(dc, &mut text, &mut label, DT_WORDBREAK | prefix);
            SelectObject(dc, previous);
        }
        return true;
    }

    let look = face(
        colors,
        ButtonState {
            primary: kind == BS_DEFPUSHBUTTON,
            hot,
            pressed: flags.contains(CDIS_SELECTED),
            disabled,
        },
    );
    let face_rect = button_face(&rect, dpi);
    let corner = px(radius::BUTTON, dpi);
    let (fill, text_color) = (native_color(look.fill), native_color(look.text));
    let stroke = look.stroke.map(native_color);
    let ring_rect = style::inset(&face_rect, -ring, -ring);
    let painted = render2d::paint(dc, &rect, dpi, |canvas| {
        canvas.fill(&rect, background);
        canvas.fill_round(&face_rect, fill, corner);
        if let Some(stroke) = stroke {
            canvas.stroke_round(&face_rect, stroke, corner, 1);
        }
        if show_focus {
            canvas.focus_ring(&ring_rect, primary, corner + ring);
        }
    });
    if !painted {
        style::fill_round(dc, &rect, background, 0);
        style::fill_round(dc, &face_rect, fill, corner);
        if let Some(stroke) = stroke {
            style::frame_round(dc, &face_rect, stroke, corner);
        }
        if show_focus {
            style::frame_round(dc, &ring_rect, primary, corner + ring);
            style::frame_round(
                dc,
                &style::inset(&ring_rect, 1, 1),
                primary,
                corner + ring - 1,
            );
        }
    }
    let mut label = face_rect;
    // SAFETY: as for the toggle label.
    unsafe {
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, text_color);
        style::draw_text(
            dc,
            &mut text,
            &mut label,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | prefix,
        );
        SelectObject(dc, previous);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEMES: [EffectiveTheme; 4] = [
        EffectiveTheme::Light,
        EffectiveTheme::Dark,
        EffectiveTheme::Sepia,
        EffectiveTheme::Dusk,
    ];

    fn luminance(rgb: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((rgb >> shift) & 0xff) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(a: ColorSpec, b: ColorSpec) -> f64 {
        let (ColorSpec::Rgb(a), ColorSpec::Rgb(b)) = (a, b) else {
            panic!("RGB colours expected");
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn high_contrast_has_no_dialog_colours() {
        assert!(dialog_colors(EffectiveTheme::HighContrast).is_none());
        for theme in THEMES {
            assert!(dialog_colors(theme).is_some(), "{theme:?}");
        }
    }

    #[test]
    fn the_primary_button_is_brand_blue_with_white_text_in_every_theme() {
        for theme in THEMES {
            let colors = dialog_colors(theme).unwrap();
            let rest = face(
                &colors,
                ButtonState {
                    primary: true,
                    ..ButtonState::default()
                },
            );
            assert_eq!(rest.fill, ColorSpec::Rgb(0x2563EB), "{theme:?}");
            assert_eq!(rest.text, ColorSpec::Rgb(0xFFFFFF), "{theme:?}");
            assert_eq!(rest.stroke, None);
            for state in [
                ButtonState {
                    primary: true,
                    hot: true,
                    ..ButtonState::default()
                },
                ButtonState {
                    primary: true,
                    pressed: true,
                    ..ButtonState::default()
                },
            ] {
                let look = face(&colors, state);
                assert_ne!(look.fill, rest.fill, "{theme:?} {state:?}");
                assert!(contrast(look.fill, look.text) >= 4.5, "{theme:?} {state:?}");
            }
            assert!(contrast(rest.fill, rest.text) >= 4.5, "{theme:?}");
        }
    }

    #[test]
    fn secondary_and_disabled_buttons_use_the_sheet_tokens() {
        for theme in THEMES {
            let colors = dialog_colors(theme).unwrap();
            let rest = face(&colors, ButtonState::default());
            assert_eq!(rest.fill, colors.sheet);
            assert_eq!(rest.stroke, Some(colors.hairline));
            assert!(contrast(rest.fill, rest.text) >= 4.5, "{theme:?}");
            let hot = face(
                &colors,
                ButtonState {
                    hot: true,
                    ..ButtonState::default()
                },
            );
            assert_eq!(hot.fill, colors.deck_hover);
            let pressed = face(
                &colors,
                ButtonState {
                    pressed: true,
                    hot: true,
                    ..ButtonState::default()
                },
            );
            assert_eq!(pressed.fill, colors.deck_pressed);
            for primary in [false, true] {
                let disabled = face(
                    &colors,
                    ButtonState {
                        primary,
                        disabled: true,
                        ..ButtonState::default()
                    },
                );
                assert_eq!(disabled.fill, colors.sheet_subtle);
                assert_eq!(disabled.text, colors.text_tertiary);
            }
        }
    }

    #[test]
    fn centred_rows_keep_their_centre() {
        assert_eq!(centered(100, 150, 36), (107, 143));
        assert_eq!(centered(0, 36, 36), (0, 36));
        let (top, bottom) = centered(10, 60, 54);
        assert_eq!(bottom - top, 54);
    }

    #[test]
    fn the_button_face_is_32_dips_inside_the_36_dip_hit_area() {
        for dpi in [96, 120, 144, 168, 192] {
            let hit = px(metrics::DIALOG_BUTTON_HIT, dpi);
            let rect = RECT {
                left: 10,
                top: 20,
                right: 10 + px(96, dpi),
                bottom: 20 + hit,
            };
            let face = button_face(&rect, dpi);
            assert_eq!(
                face.bottom - face.top,
                px(metrics::DIALOG_BUTTON_FACE, dpi),
                "{dpi}"
            );
            assert!(face.top >= rect.top && face.bottom <= rect.bottom, "{dpi}");
            let ring = px(metrics::FOCUS_RING, dpi);
            assert_eq!(face.left - rect.left, ring);
            assert_eq!(rect.right - face.right, ring);
        }
        assert_eq!(px(metrics::DIALOG_BUTTON_HIT, 96), 36);
        assert_eq!(px(metrics::DIALOG_BUTTON_HIT, 144), 54);
        assert_eq!(px(metrics::DIALOG_BUTTON_HIT, 192), 72);
    }

    #[test]
    fn the_footer_band_is_64_dips_around_the_lowest_button_row() {
        assert_eq!(footer_band(&[], 96), None);
        assert_eq!(footer_band(&[100, 300, 298], 96), Some((268, 332)));
        assert_eq!(footer_band(&[300], 192), Some((236, 364)));
        assert!(in_lowest_row(298, 300, 96));
        assert!(!in_lowest_row(200, 300, 96));
        // Controls ending at 280 push a row centred at 300 down to start
        // the band at 292 (12 DIPs below them).
        assert_eq!(footer_shift(300, Some(280), 96), 24);
        assert_eq!(footer_shift(300, Some(250), 96), 0);
        assert_eq!(footer_shift(300, None, 96), 0);
        assert_eq!(footer_shift(600, Some(560), 192), 48);
    }

    #[test]
    fn the_toggle_is_40_by_20_dips_with_the_knob_at_either_end() {
        for dpi in [96, 144, 192] {
            let rect = RECT {
                left: 0,
                top: 0,
                right: px(200, dpi),
                bottom: px(28, dpi),
            };
            let track = toggle_track(&rect, dpi);
            assert_eq!(track.right - track.left, px(40, dpi));
            assert_eq!(track.bottom - track.top, px(20, dpi));
            assert!(track.top >= rect.top && track.bottom <= rect.bottom);
            let off = toggle_knob(&track, false, dpi);
            let on = toggle_knob(&track, true, dpi);
            assert_eq!(off.right - off.left, px(12, dpi));
            assert_eq!(off.left - track.left, px(4, dpi));
            assert_eq!(track.right - on.right, px(4, dpi));
            assert_eq!(off.top, on.top);
        }
    }
}
