//! The menu strip (spec 5.4, UI revamp phase 6a, UI-36): four text items
//! "File", "View", "Settings" and "Help" in the command bar, after the
//! sidebar toggle, that open the shell's existing popup menus. It replaces
//! the native menu bar while the temporary setting `use_menu_strip` is on;
//! high contrast keeps the native menu bar (and `menu_theme.rs`) either way.
//!
//! The strip is one child window (a tab stop after Toggle sidebar). Its
//! popups are the submenus of the menu bar that `toolbar::create_menu`
//! builds (`GetSubMenu`), shown with `TrackPopupMenuEx` under the item and
//! owned by the shell window, so `WM_INITMENUPOPUP`, `WM_COMMAND`, check
//! marks, accelerator texts and the `sync_menu` updates stay as they are.
//!
//! Keyboard: Alt alone or F10 puts the strip in menu mode ("File" focused);
//! Left and Right move; Down, Up, Enter and Space open; Esc leaves menu mode
//! (focus returns where it was). Alt+F, Alt+V, Alt+S and Alt+H open their
//! menu at once. While a popup is open, Left and Right move to the
//! neighbouring popup and the pointer switches popups by hovering another
//! item (menu-bar emulation through a `WH_MSGFILTER` hook and
//! `WM_MENUSELECT`).
//!
//! UI Automation: `accessibility::native::MenuStripAccessibility` (a
//! `MenuBar` with four `MenuItem`s).
//!
//! Painting and input never borrow the shell state: what they need lives in
//! a thread-local copy.

use std::cell::{Cell, RefCell};

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, ClientToScreen, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
            DeleteObject, EndPaint, GetDC, GetTextExtentPoint32W, HGDIOBJ, InvalidateRect,
            PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, SetBkMode, SetTextColor,
            TRANSPARENT,
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_MENU,
                VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_UP,
            },
            WindowsAndMessaging::{
                CallNextHookEx, DefWindowProcW, DestroyMenu, EndMenu, GetClientRect, GetCursorPos,
                GetMenu, GetSubMenu, HHOOK, HMENU, IDC_ARROW, IsChild, IsWindow, IsWindowVisible,
                LoadCursorW, MSG, MSGF_MENU, PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassW,
                SW_HIDE, SW_SHOWNA, SetMenu, SetWindowsHookExW, ShowWindow, TPM_LEFTALIGN,
                TPM_LEFTBUTTON, TPM_TOPALIGN, TPM_VERTICAL, TPMPARAMS, TrackPopupMenuEx,
                UnhookWindowsHookEx, WH_MSGFILTER, WINDOW_STYLE, WM_APP, WM_DESTROY, WM_ERASEBKGND,
                WM_GETDLGCODE, WM_GETOBJECT, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN,
                WM_MOUSEMOVE, WM_PAINT, WM_QUERYUISTATE, WM_SETFOCUS, WM_SYSKEYDOWN, WM_SYSKEYUP,
                WNDCLASSW, WS_CHILD, WS_TABSTOP,
            },
        },
    },
    core::{PCWSTR, w},
};

use super::render2d::{self, Align, Font};
use super::{WindowError, native_color};
use crate::{
    accessibility::native::{MenuStripAccessibility, StripMessages},
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, SystemColorRole, palette, type_scale},
};

/// The strip's control id (the breadcrumb row uses 2060 to 2067).
pub(super) const ID_MENU_STRIP: usize = 2070;
const CLASS: PCWSTR = w!("MarknexiaMenuStrip");

/// The items, in `toolbar::create_menu` order (the submenu positions).
pub(super) const LABELS: [&str; 4] = ["File", "View", "Settings", "Help"];
/// The access keys (the native menu bar's mnemonics).
pub(super) const MNEMONICS: [u8; 4] = *b"FVSH";
pub(super) const ACCESS_KEYS: [&str; 4] = ["Alt+F", "Alt+V", "Alt+S", "Alt+H"];
/// Item face height and the padding on each side of the label (spec 5.4).
pub(super) const FACE_HEIGHT: u32 = 32;
pub(super) const ITEM_PADDING: u32 = 10;

/// Open item `wparam`; `lparam` 1 when the keyboard opened it (the first
/// popup item is then selected).
const WM_STRIP_OPEN: u32 = WM_APP + 0x60;
/// Close the open popup (UIA Collapse).
const WM_STRIP_CLOSE: u32 = WM_APP + 0x61;
/// Focus item `wparam`; `lparam` 1 enters menu mode (focus returns to the
/// previous window on Esc).
const WM_STRIP_FOCUS: u32 = WM_APP + 0x62;

// ---------------------------------------------------------------------------
// Pure rules (unit tested)
// ---------------------------------------------------------------------------

/// Whether the strip replaces the native menu bar: only with the setting
/// on and never in high contrast (spec 5.4: the system menu bar keeps the
/// system colours and behaviour there).
pub(super) fn active(setting: bool, theme: EffectiveTheme) -> bool {
    setting && theme != EffectiveTheme::HighContrast
}

/// Each item's (left, width) in pixels from the strip's left edge: the
/// label width plus `ITEM_PADDING` on each side, side by side.
pub(super) fn item_slots(text_widths: [u32; 4], dpi: u32) -> [(u32, u32); 4] {
    let padding = super::chrome::dip(ITEM_PADDING, dpi);
    let mut x = 0_u32;
    text_widths.map(|text| {
        let width = text.saturating_add(padding.saturating_mul(2));
        let slot = (x, width);
        x = x.saturating_add(width);
        slot
    })
}

/// The strip's width: the end of the last item.
pub(super) fn strip_width(slots: &[(u32, u32); 4]) -> u32 {
    slots
        .last()
        .map_or(0, |(left, width)| left.saturating_add(*width))
}

/// The item under client x coordinate `x`, if any.
pub(super) fn index_at(slots: &[(u32, u32); 4], x: i32) -> Option<usize> {
    let x = u32::try_from(x).ok()?;
    slots
        .iter()
        .position(|(left, width)| x >= *left && x < left.saturating_add(*width))
}

/// The item whose access key is the virtual key or character `unit`
/// (either case).
pub(super) fn mnemonic_index(unit: u16) -> Option<usize> {
    let upper = if (u16::from(b'a')..=u16::from(b'z')).contains(&unit) {
        unit - 32
    } else {
        unit
    };
    MNEMONICS
        .iter()
        .position(|mnemonic| u16::from(*mnemonic) == upper)
}

/// The neighbouring item, wrapping at both ends (as the native menu bar).
pub(super) fn step(index: usize, forward: bool) -> usize {
    let count = LABELS.len();
    if forward {
        (index + 1) % count
    } else {
        (index + count - 1) % count
    }
}

/// What a key does on the focused strip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StripKey {
    /// Open this item's popup.
    Open(usize),
    /// Move the focus to this item.
    Move(usize),
    /// Leave menu mode.
    Leave,
    /// Not the strip's key.
    Ignore,
}

/// A plain key (no Ctrl or Alt) on the strip with item `index` focused.
pub(super) fn strip_key(index: usize, key: u16) -> StripKey {
    match key {
        k if k == VK_LEFT.0 => StripKey::Move(step(index, false)),
        k if k == VK_RIGHT.0 => StripKey::Move(step(index, true)),
        k if k == VK_HOME.0 => StripKey::Move(0),
        k if k == VK_END.0 => StripKey::Move(LABELS.len() - 1),
        k if [VK_DOWN.0, VK_UP.0, VK_RETURN.0, VK_SPACE.0].contains(&k) => StripKey::Open(index),
        k if k == VK_ESCAPE.0 => StripKey::Leave,
        _ => StripKey::Ignore,
    }
}

/// A key while the popup of item `open` runs: `Some(item)` closes it and
/// opens that item's popup. Left inside a submenu closes the submenu and
/// Right on an item with a submenu opens it (the menu does both), as on the
/// native menu bar.
pub(super) fn popup_key(
    open: usize,
    key: u16,
    in_submenu: bool,
    on_submenu_item: bool,
) -> Option<usize> {
    if key == VK_LEFT.0 && !in_submenu {
        Some(step(open, false))
    } else if key == VK_RIGHT.0 && !on_submenu_item {
        Some(step(open, true))
    } else {
        None
    }
}

/// What a chord does with the strip shown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Chord {
    /// Alt+mnemonic: open that menu.
    Open(usize),
    /// F10: menu mode.
    MenuMode,
}

/// Alt+F/V/S/H and F10; Shift+F10 stays the context-menu key and Ctrl
/// chords stay accelerators.
pub(super) fn chord(key: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Chord> {
    if ctrl || shift {
        return None;
    }
    if key == VK_F10.0 {
        return Some(Chord::MenuMode);
    }
    if alt {
        return mnemonic_index(key).map(Chord::Open);
    }
    None
}

/// Alt pressed and released with no other key in between (the native menu
/// bar's menu-mode key).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct AltTap {
    pending: bool,
}

impl AltTap {
    /// A key went down; `repeat` is the auto-repeat flag.
    pub(super) fn key_down(&mut self, key: u16, repeat: bool) {
        if key == VK_MENU.0 {
            if !repeat {
                self.pending = true;
            }
        } else {
            self.pending = false;
        }
    }

    /// A key went up: true when it ends an Alt tap.
    pub(super) fn key_up(&mut self, key: u16) -> bool {
        let tap = key == VK_MENU.0 && self.pending;
        self.pending = false;
        tap
    }

    /// A click or anything else that is not part of a tap.
    pub(super) fn cancel(&mut self) {
        self.pending = false;
    }
}

/// The one key-up the strip swallows: the release that belongs to a
/// key-down it handled. F10 (menu mode) swallows its own release; Alt+F,
/// Alt+V, Alt+S and Alt+H swallow the Alt release, whose default handling
/// would otherwise see an Alt tap (it never saw the letter) and open the
/// window menu. Every other release (Shift+F10, Alt+numpad character entry,
/// Alt+Tab) passes on to TranslateMessage and the window procedure.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct KeyUps {
    pending: Option<u16>,
}

impl KeyUps {
    /// A key went down: a new press of the pending key starts afresh (its
    /// release is no longer ours unless the strip handles it again).
    pub(super) fn key_down(&mut self, key: u16) {
        if self.pending == Some(key) {
            self.pending = None;
        }
    }

    /// The strip handled a key-down: swallow the release of `release`.
    pub(super) fn handled(&mut self, release: u16) {
        self.pending = Some(release);
    }

    /// A key went up: true when the strip swallows it.
    pub(super) fn key_up(&mut self, key: u16) -> bool {
        if self.pending == Some(key) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Window state
// ---------------------------------------------------------------------------

struct Strip {
    hwnd: HWND,
    owner: HWND,
    bar: Option<HMENU>,
    setting: bool,
    shown: bool,
    theme: EffectiveTheme,
    dpi: u32,
    slots: [(u32, u32); 4],
    hot: Option<usize>,
    open: Option<usize>,
    focus: usize,
    /// Where focus returns when menu mode ends (Esc, Alt).
    restore: Option<HWND>,
    a11y: MenuStripAccessibility,
}

thread_local! {
    static STRIP: RefCell<Option<Strip>> = const { RefCell::new(None) };
    static ALT: Cell<AltTap> = const { Cell::new(AltTap { pending: false }) };
    static KEY_UPS: Cell<KeyUps> = const { Cell::new(KeyUps { pending: None }) };
    /// Whether the last key in the running popup was Esc (the popup then
    /// closed back to the strip, not with a command).
    static ESCAPED: Cell<bool> = const { Cell::new(false) };
    /// While a popup runs: the item to open next (and whether by keyboard).
    static NEXT: Cell<Option<(usize, bool)>> = const { Cell::new(None) };
    /// The open popup and the last `WM_MENUSELECT` (menu, item has a
    /// submenu).
    static TOP_POPUP: Cell<isize> = const { Cell::new(0) };
    static SELECT: Cell<(isize, bool)> = const { Cell::new((0, false)) };
    static OPENING: Cell<bool> = const { Cell::new(false) };
    /// The pointer when the popup opened: a synthesized move at the same
    /// place (a popup appearing under a resting pointer) switches nothing.
    static POINTER: Cell<(i32, i32)> = const { Cell::new((i32::MIN, i32::MIN)) };
}

fn read<T>(f: impl FnOnce(&Strip) -> T) -> Option<T> {
    STRIP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|strip| strip.as_ref().map(f))
    })
}

fn write<T>(f: impl FnOnce(&mut Strip) -> T) -> Option<T> {
    STRIP.with(|slot| {
        slot.try_borrow_mut()
            .ok()
            .and_then(|mut strip| strip.as_mut().map(f))
    })
}

fn repaint(window: HWND) {
    // SAFETY: repaint request for this thread's window.
    let _ = unsafe { InvalidateRect(Some(window), None, false) };
}

/// Registers the strip's window class.
pub(super) fn register(instance: HINSTANCE) -> Result<(), WindowError> {
    // SAFETY: a shared system cursor; the class name is static.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(WindowError::Cursor)?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(strip_proc),
        hInstance: instance,
        lpszClassName: CLASS,
        hCursor: cursor,
        ..Default::default()
    };
    // SAFETY: registers a class whose procedure is defined below.
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(WindowError::Register(windows::core::Error::from_thread()));
    }
    Ok(())
}

/// Creates the (hidden) strip in `owner` for the menu bar `bar`; `setting`
/// is the saved `use_menu_strip`. `apply_mode` shows it.
pub(super) fn create(
    owner: HWND,
    instance: HINSTANCE,
    bar: Option<HMENU>,
    setting: bool,
    theme: EffectiveTheme,
    dpi: u32,
) -> Result<HWND, WindowError> {
    // Hidden until `apply_mode`: a tab stop only while it is shown.
    let hwnd = super::create_child(
        owner,
        instance,
        CLASS,
        w!("Application"),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0),
        ID_MENU_STRIP as isize,
    )?;
    let a11y = MenuStripAccessibility::new(
        hwnd,
        LABELS,
        ACCESS_KEYS,
        StripMessages {
            expand: WM_STRIP_OPEN,
            collapse: WM_STRIP_CLOSE,
            focus: WM_STRIP_FOCUS,
        },
    );
    STRIP.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = Some(Strip {
                hwnd,
                owner,
                bar,
                setting,
                shown: false,
                theme,
                dpi,
                slots: [(0, 0); 4],
                hot: None,
                open: None,
                focus: 0,
                restore: None,
                a11y,
            });
        }
    });
    Ok(hwnd)
}

/// The strip window, when it exists.
pub(super) fn window() -> Option<HWND> {
    read(|strip| strip.hwnd)
}

/// Whether the strip replaces the native menu bar now.
pub(super) fn shown() -> bool {
    read(|strip| strip.shown).unwrap_or(false)
}

/// The shell's menu bar: attached to `owner` or, while the strip replaces
/// it, kept here. The check marks and enabled states are set on it either
/// way.
pub(super) fn bar_menu(owner: HWND) -> Option<HMENU> {
    // SAFETY: plain query of this thread's window.
    let attached = unsafe { GetMenu(owner) };
    if !attached.is_invalid() {
        return Some(attached);
    }
    read(|strip| strip.bar).flatten()
}

/// Shows the strip (and removes the native menu bar) or the reverse, for
/// `theme`. Returns true when the mode changed: the command bar then needs
/// a new layout. Never called with the shell state borrowed mutably:
/// `SetMenu` resizes the client area synchronously.
pub(super) fn apply_mode(theme: EffectiveTheme) -> bool {
    let Some((hwnd, owner, bar, show, changed)) = write(|strip| {
        strip.theme = theme;
        let show = active(strip.setting, theme);
        let changed = show != strip.shown;
        strip.shown = show;
        if !show {
            strip.hot = None;
        }
        (strip.hwnd, strip.owner, strip.bar, show, changed)
    }) else {
        return false;
    };
    if changed {
        // SAFETY: menu and visibility changes of this thread's windows; no
        // strip borrow is held (both send messages).
        unsafe {
            if show {
                let _ = SetMenu(owner, None);
                let _ = ShowWindow(hwnd, SW_SHOWNA);
            } else {
                if GetFocus() == hwnd {
                    let _ = SetFocus(Some(owner));
                }
                let _ = ShowWindow(hwnd, SW_HIDE);
                if let Some(bar) = bar {
                    let _ = SetMenu(owner, Some(bar));
                }
            }
        }
    }
    repaint(hwnd);
    changed
}

/// Lays the strip out at `at` (x, y and the bar height) and returns its
/// width in pixels; 0 when it is hidden.
pub(super) fn layout(at: PixelRect, dpi: u32) -> u32 {
    let Some((hwnd, shown)) = read(|strip| (strip.hwnd, strip.shown)) else {
        return 0;
    };
    if !shown {
        return 0;
    }
    let slots = item_slots(measure(hwnd, dpi), dpi);
    let width = strip_width(&slots);
    let _ = write(|strip| {
        strip.dpi = dpi;
        strip.slots = slots;
        strip.a11y.set_slots(slots.map(|(left, width)| {
            (
                i32::try_from(left).unwrap_or(0),
                i32::try_from(width).unwrap_or(0),
            )
        }));
    });
    super::chrome::set_bounds(hwnd, PixelRect { width, ..at });
    repaint(hwnd);
    width
}

/// The labels' widths in the body font at `dpi` (GDI metrics).
fn measure(hwnd: HWND, dpi: u32) -> [u32; 4] {
    let font = super::toolbar::text_font(dpi);
    // SAFETY: a DC of this thread's window, released below; the font is
    // selected out before it is deleted.
    unsafe {
        let dc = GetDC(Some(hwnd));
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        let widths = LABELS.map(|label| {
            let text: Vec<u16> = label.encode_utf16().collect();
            let mut size = windows::Win32::Foundation::SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &text, &mut size);
            u32::try_from(size.cx).unwrap_or(0)
        });
        SelectObject(dc, previous);
        ReleaseDC(Some(hwnd), dc);
        let _ = DeleteObject(HGDIOBJ(font.0));
        widths
    }
}

// ---------------------------------------------------------------------------
// Keyboard (from the message loop, before dispatch)
// ---------------------------------------------------------------------------

fn key_down(key: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    let state = unsafe { GetKeyState(i32::from(key)) };
    state < 0
}

fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    // SAFETY: posts to this thread's own window.
    let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) };
}

/// The strip's keys, tried first in the message loop: Alt alone, F10 and
/// Alt+F/V/S/H anywhere in the shell window, and the arrows, Enter, Space
/// and Esc on the focused strip. Only while the strip is shown.
pub(super) fn translate(owner: HWND, msg: &MSG) -> bool {
    let Some(strip) = read(|strip| strip.shown.then_some(strip.hwnd)).flatten() else {
        return false;
    };
    // SAFETY: plain window relationship query.
    if msg.hwnd != owner && !unsafe { IsChild(owner, msg.hwnd) }.as_bool() {
        return false;
    }
    let key = msg.wParam.0 as u16;
    let mut tap = ALT.with(Cell::get);
    let mut ups = KEY_UPS.with(Cell::get);
    let handled = match msg.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            tap.key_down(key, msg.lParam.0 & (1 << 30) != 0);
            ups.key_down(key);
            let ctrl = key_down(VK_CONTROL.0);
            let shift = key_down(VK_SHIFT.0);
            let alt = msg.message == WM_SYSKEYDOWN || key_down(VK_MENU.0);
            if key == VK_MENU.0 {
                false
            } else if let Some(action) = chord(key, ctrl, shift, alt) {
                match action {
                    Chord::Open(index) => {
                        post(strip, WM_STRIP_OPEN, index, 1);
                        ups.handled(VK_MENU.0);
                    }
                    Chord::MenuMode => {
                        toggle_menu_mode(strip);
                        ups.handled(VK_F10.0);
                    }
                }
                true
            } else if msg.hwnd == strip && msg.message == WM_KEYDOWN && !ctrl && !alt {
                match strip_key(read(|strip| strip.focus).unwrap_or(0), key) {
                    StripKey::Open(index) => {
                        post(strip, WM_STRIP_OPEN, index, 1);
                        true
                    }
                    StripKey::Move(index) => {
                        focus_item(index);
                        true
                    }
                    StripKey::Leave => leave_menu_mode(),
                    StripKey::Ignore => false,
                }
            } else {
                false
            }
        }
        WM_KEYUP | WM_SYSKEYUP => {
            // An Alt tap is the strip's: its default handling would open
            // the window menu instead. Otherwise only the release of a
            // key-down the strip handled is swallowed (`KeyUps`).
            let swallow = ups.key_up(key);
            if tap.key_up(key) {
                toggle_menu_mode(strip);
                true
            } else {
                swallow
            }
        }
        WM_LBUTTONDOWN => {
            tap.cancel();
            false
        }
        _ => false,
    };
    ALT.with(|cell| cell.set(tap));
    KEY_UPS.with(|cell| cell.set(ups));
    handled
}

/// F10 pressed inside the document (a shell accelerator): menu mode, with
/// focus returning to the document on Esc. False while the strip is hidden.
pub(super) fn enter_menu_mode() -> bool {
    let Some(strip) = read(|strip| strip.shown.then_some(strip.hwnd)).flatten() else {
        return false;
    };
    post(strip, WM_STRIP_FOCUS, 0, 1);
    true
}

/// Alt or F10: enter menu mode, or leave it when the strip has focus.
fn toggle_menu_mode(strip: HWND) {
    // SAFETY: reads this thread's focus window.
    if unsafe { GetFocus() } == strip {
        let _ = leave_menu_mode();
    } else {
        post(strip, WM_STRIP_FOCUS, 0, 1);
    }
}

/// Esc on the strip: focus returns where menu mode started. False when the
/// strip was reached with Tab (Esc then goes on to the shell).
fn leave_menu_mode() -> bool {
    let Some(target) = write(|strip| strip.restore.take()).flatten() else {
        return false;
    };
    // SAFETY: focus change to a window of this thread, if it still exists.
    unsafe {
        if IsWindow(Some(target)).as_bool() {
            let _ = SetFocus(Some(target));
        }
    }
    true
}

fn focus_item(index: usize) {
    let Some(hwnd) = write(|strip| {
        strip.focus = index;
        strip.a11y.set_focus(index);
        strip.hwnd
    }) else {
        return;
    };
    repaint(hwnd);
}

// ---------------------------------------------------------------------------
// Popups
// ---------------------------------------------------------------------------

/// `WM_MENUSELECT` of the shell window: the menu that holds the selection
/// and whether the selected item opens a submenu.
pub(super) fn note_menu_select(wparam: WPARAM, lparam: LPARAM) {
    const MF_POPUP: usize = 0x10;
    let flags = (wparam.0 >> 16) & 0xffff;
    let popup = flags != 0xffff && flags & MF_POPUP != 0;
    SELECT.with(|cell| cell.set((lparam.0, popup)));
}

/// Runs the popup of item `index` (and the ones Left, Right or the pointer
/// move to) under the strip. Returns when no popup is open any more.
fn open(index: usize, keyboard: bool) {
    if OPENING.with(|cell| cell.replace(true)) {
        return;
    }
    let mut next = Some((index, keyboard));
    while let Some((index, keyboard)) = next.take() {
        let Some((hwnd, owner, bar, slot)) = write(|strip| {
            strip.open = Some(index);
            strip.focus = index;
            strip.hot = None;
            strip.a11y.set_open(Some(index));
            (strip.hwnd, strip.owner, strip.bar, strip.slots[index])
        }) else {
            break;
        };
        repaint(hwnd);
        ESCAPED.with(|cell| cell.set(false));
        // SAFETY: submenu query of this thread's menu bar.
        let popup = bar
            .map(|bar| unsafe { GetSubMenu(bar, index as i32) })
            .filter(|popup| !popup.is_invalid());
        if let Some(popup) = popup {
            next = track(hwnd, owner, popup, slot, keyboard);
        }
        let _ = write(|strip| {
            strip.open = None;
            strip.a11y.set_open(None);
        });
        repaint(hwnd);
    }
    OPENING.with(|cell| cell.set(false));
    // A command (or a click elsewhere) ends menu mode: focus returns where
    // it was. Esc closed the popup back to the strip, which keeps focus.
    if !ESCAPED.with(Cell::get) {
        let _ = leave_menu_mode();
    }
}

/// Shows `popup` under the item `slot` of the strip `hwnd`, owned by the
/// shell window `owner` (its `WM_COMMAND` arrives as from the menu bar).
fn track(
    hwnd: HWND,
    owner: HWND,
    popup: HMENU,
    slot: (u32, u32),
    keyboard: bool,
) -> Option<(usize, bool)> {
    let mut client = RECT::default();
    // SAFETY: plain queries of this thread's window.
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let mut top_left = POINT {
        x: i32::try_from(slot.0).unwrap_or(0),
        y: client.top,
    };
    let mut bottom_right = POINT {
        x: top_left.x + i32::try_from(slot.1).unwrap_or(0),
        y: client.bottom,
    };
    // SAFETY: converts local points of this thread's window.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut top_left);
        let _ = ClientToScreen(hwnd, &mut bottom_right);
    }
    let params = TPMPARAMS {
        cbSize: std::mem::size_of::<TPMPARAMS>() as u32,
        rcExclude: RECT {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        },
    };
    NEXT.with(|cell| cell.set(None));
    let mut pointer = POINT::default();
    // SAFETY: reads the cursor position into a local.
    if unsafe { GetCursorPos(&mut pointer) }.is_ok() {
        POINTER.with(|cell| cell.set((pointer.x, pointer.y)));
    }
    TOP_POPUP.with(|cell| cell.set(popup.0 as isize));
    SELECT.with(|cell| cell.set((popup.0 as isize, false)));
    // SAFETY: a thread-local message filter hook, removed below.
    let hook =
        unsafe { SetWindowsHookExW(WH_MSGFILTER, Some(filter), None, GetCurrentThreadId()) }.ok();
    if keyboard {
        // The menu loop reads this key first: the first item is selected,
        // as when the native menu bar opens a menu from the keyboard.
        post(owner, WM_KEYDOWN, usize::from(VK_DOWN.0), 0);
    }
    // SAFETY: a popup of this thread's menu, shown for this thread's
    // window; the call runs the modal menu loop.
    let shown = unsafe {
        TrackPopupMenuEx(
            popup,
            (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_VERTICAL | TPM_LEFTBUTTON).0,
            top_left.x,
            bottom_right.y,
            owner,
            Some(&params),
        )
    };
    if keyboard && !shown.as_bool() {
        // The menu never ran: take back the Down key posted for it.
        let mut stray = MSG::default();
        // SAFETY: removes one posted message of this thread's window.
        let _ = unsafe { PeekMessageW(&mut stray, Some(owner), WM_KEYDOWN, WM_KEYDOWN, PM_REMOVE) };
    }
    if let Some(hook) = hook {
        // SAFETY: removes the hook installed above.
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    TOP_POPUP.with(|cell| cell.set(0));
    NEXT.with(Cell::take)
}

/// The strip item under the screen point `point`.
fn item_at_screen(point: POINT) -> Option<usize> {
    let (hwnd, slots) = read(|strip| (strip.hwnd, strip.slots))?;
    let mut local = point;
    let mut client = RECT::default();
    // SAFETY: plain queries of this thread's window.
    unsafe {
        let _ = ScreenToClient(hwnd, &mut local);
        let _ = GetClientRect(hwnd, &mut client);
    }
    if local.y < client.top || local.y >= client.bottom {
        return None;
    }
    index_at(&slots, local.x)
}

/// The menu loop's input: Left and Right across popups, and the pointer
/// over (or a click on) the strip. True consumes the message.
fn intercept(msg: &MSG) -> bool {
    let Some(open) = read(|strip| strip.open).flatten() else {
        return false;
    };
    let switch = |target: Option<(usize, bool)>| {
        NEXT.with(|cell| cell.set(target));
        // SAFETY: ends this thread's menu loop.
        let _ = unsafe { EndMenu() };
        true
    };
    if msg.message == WM_KEYDOWN {
        ESCAPED.with(|cell| cell.set(msg.wParam.0 as u16 == VK_ESCAPE.0));
    } else if msg.message == WM_LBUTTONDOWN {
        ESCAPED.with(|cell| cell.set(false));
    }
    match msg.message {
        WM_KEYDOWN => {
            let top = TOP_POPUP.with(Cell::get);
            let (menu, on_submenu_item) = SELECT.with(Cell::get);
            let in_submenu = menu != 0 && menu != top;
            match popup_key(open, msg.wParam.0 as u16, in_submenu, on_submenu_item) {
                Some(target) => switch(Some((target, true))),
                None => false,
            }
        }
        WM_MOUSEMOVE => {
            let at = (msg.pt.x, msg.pt.y);
            if POINTER.with(|cell| cell.replace(at)) == at {
                return false;
            }
            match item_at_screen(msg.pt) {
                Some(index) if index != open => switch(Some((index, false))),
                _ => false,
            }
        }
        WM_LBUTTONDOWN => match item_at_screen(msg.pt) {
            // A click on the open item closes its popup.
            Some(index) if index == open => switch(None),
            Some(index) => switch(Some((index, false))),
            None => false,
        },
        _ => false,
    }
}

unsafe extern "system" fn filter(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == MSGF_MENU as i32 {
        // SAFETY: for WH_MSGFILTER, lParam points to the MSG being
        // processed, valid for this call.
        if let Some(msg) = unsafe { (lparam.0 as *const MSG).as_ref() }
            && intercept(msg)
        {
            return LRESULT(1);
        }
    }
    // SAFETY: passes the message on along the hook chain.
    unsafe { CallNextHookEx(None::<HHOOK>, code, wparam, lparam) }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// Whether the focus ring shows (keyboard cues: no `UISF_HIDEFOCUS`).
fn keyboard_cues(window: HWND) -> bool {
    const UISF_HIDEFOCUS: isize = 0x1;
    // SAFETY: a plain query of this thread's window.
    let state = unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(window, WM_QUERYUISTATE, None, None)
    };
    state.0 & UISF_HIDEFOCUS == 0
}

/// The face of item `slot` in a client rectangle `client`: 32 DIPs high,
/// centred, the slot's width.
pub(super) fn face_rect(slot: (u32, u32), client: &RECT, dpi: u32) -> RECT {
    let height = client.bottom - client.top;
    let face = i32::try_from(super::chrome::dip(FACE_HEIGHT, dpi))
        .unwrap_or(32)
        .min(height);
    let top = client.top + (height - face) / 2;
    let left = i32::try_from(slot.0).unwrap_or(0);
    RECT {
        left,
        top,
        right: left + i32::try_from(slot.1).unwrap_or(0),
        bottom: top + face,
    }
}

/// The item's face and label colours: rest (no face), hover (`deck_hover`),
/// pressed or open (`deck_pressed`). High contrast: system colours only.
pub(super) fn item_colors(
    theme: EffectiveTheme,
    hot: bool,
    open: bool,
) -> (Option<ColorSpec>, ColorSpec) {
    use ColorSpec::System;
    use SystemColorRole as S;
    if theme == EffectiveTheme::HighContrast {
        return if open || hot {
            (Some(System(S::Highlight)), System(S::HighlightText))
        } else {
            (None, System(S::ButtonText))
        };
    }
    let colors = palette(theme);
    if open {
        (Some(colors.deck_pressed), colors.text)
    } else if hot {
        (Some(colors.deck_hover), colors.text)
    } else {
        (None, colors.text)
    }
}

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut client = RECT::default();
    // SAFETY: plain query of this thread's window.
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let snapshot = read(|strip| {
        (
            strip.theme,
            strip.dpi,
            strip.slots,
            strip.hot,
            strip.open,
            strip.focus,
        )
    });
    // SAFETY: reads this thread's focus window.
    let focused = unsafe { GetFocus() } == hwnd && keyboard_cues(hwnd);
    if let Some((theme, dpi, slots, hot, open, focus)) = snapshot {
        paint_items(
            dc,
            &client,
            theme,
            dpi,
            &slots,
            hot,
            open,
            focused.then_some(focus),
        );
    }
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

#[allow(clippy::too_many_arguments)]
fn paint_items(
    dc: windows::Win32::Graphics::Gdi::HDC,
    client: &RECT,
    theme: EffectiveTheme,
    dpi: u32,
    slots: &[(u32, u32); 4],
    hot: Option<usize>,
    open: Option<usize>,
    focus: Option<usize>,
) {
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let colors = palette(theme);
    let backdrop = if high_contrast {
        ColorSpec::System(SystemColorRole::ButtonFace)
    } else {
        colors.deck
    };
    let px = |value: u32| i32::try_from(super::chrome::dip(value, dpi)).unwrap_or(0);
    let radius = px(crate::theme::radius::BUTTON);
    let items = || {
        slots.iter().enumerate().map(move |(index, slot)| {
            let face = face_rect(*slot, client, dpi);
            let (fill, text) = item_colors(theme, hot == Some(index), open == Some(index));
            (index, face, fill, text)
        })
    };
    // Direct2D (UI-7): rounded faces, DirectWrite text and the `primary`
    // focus ring, as the toolbar buttons. GDI below otherwise (and in high
    // contrast, where the native menu bar is used anyway).
    if render2d::enabled(theme)
        && render2d::paint(dc, client, dpi, |canvas| {
            canvas.fill(client, native_color(backdrop));
            for (index, face, fill, text) in items() {
                if let Some(fill) = fill {
                    canvas.fill_round(&face, native_color(fill), radius);
                }
                canvas.text(
                    LABELS[index],
                    &face,
                    native_color(text),
                    Font::new(type_scale::BODY, Align::Center),
                );
                if focus == Some(index) {
                    let ring = super::style::inset(&face, -px(1), -px(1));
                    canvas.focus_ring(&ring, native_color(colors.primary), radius + px(1));
                }
            }
        })
    {
        return;
    }
    super::fill(dc, client, native_color(backdrop));
    let font = super::toolbar::text_font(dpi);
    // SAFETY: the paint DC is valid; the font is selected out before it is
    // deleted.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        for (index, face, fill, text) in items() {
            if let Some(fill) = fill {
                super::style::fill_round(dc, &face, native_color(fill), radius);
            }
            SetTextColor(dc, native_color(text));
            let mut label: Vec<u16> = LABELS[index].encode_utf16().collect();
            let mut area = face;
            super::style::draw_text(
                dc,
                &mut label,
                &mut area,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            if focus == Some(index) {
                let ring = native_color(if high_contrast {
                    ColorSpec::System(SystemColorRole::ButtonText)
                } else {
                    colors.text
                });
                super::style::frame_round(dc, &face, ring, radius);
            }
        }
        SelectObject(dc, previous);
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}

// ---------------------------------------------------------------------------
// Window procedure
// ---------------------------------------------------------------------------

unsafe extern "system" fn strip_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const DLGC_WANTARROWS: isize = 0x1;
    match message {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_GETDLGCODE => LRESULT(DLGC_WANTARROWS),
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let hot = read(|strip| index_at(&strip.slots, x)).flatten();
            if write(|strip| std::mem::replace(&mut strip.hot, hot)) != Some(hot) {
                repaint(hwnd);
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: tracks the pointer leaving this thread's window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if write(|strip| strip.hot.take()).flatten().is_some() {
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            if let Some(index) = read(|strip| index_at(&strip.slots, x)).flatten() {
                open(index, false);
            }
            LRESULT(0)
        }
        WM_STRIP_OPEN => {
            if wparam.0 < LABELS.len() && read(|strip| strip.shown).unwrap_or(false) {
                open(wparam.0, lparam.0 == 1);
            }
            LRESULT(0)
        }
        WM_STRIP_CLOSE => {
            if read(|strip| strip.open.is_some()).unwrap_or(false) {
                NEXT.with(|cell| cell.set(None));
                // SAFETY: ends this thread's menu loop.
                let _ = unsafe { EndMenu() };
            }
            LRESULT(0)
        }
        WM_STRIP_FOCUS => {
            // SAFETY: focus query and change on this thread's windows.
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() {
                    return LRESULT(0);
                }
                let previous = GetFocus();
                if lparam.0 == 1 && previous != hwnd {
                    let _ = write(|strip| {
                        strip.restore = (!previous.is_invalid()).then_some(previous);
                    });
                }
                focus_item(wparam.0.min(LABELS.len() - 1));
                // Keyboard cues: show the focus ring.
                const WM_UPDATEUISTATE: u32 = 0x0128;
                const UIS_CLEAR: usize = 2;
                const UISF_HIDEFOCUS: usize = 0x1;
                let owner = read(|strip| strip.owner).unwrap_or(hwnd);
                let _ = PostMessageW(
                    Some(owner),
                    WM_UPDATEUISTATE,
                    WPARAM(UIS_CLEAR | (UISF_HIDEFOCUS << 16)),
                    LPARAM(0),
                );
                let _ = SetFocus(Some(hwnd));
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            let _ = read(|strip| strip.a11y.notify_focused());
            repaint(hwnd);
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            // Focus left by other means than Esc: menu mode ends.
            let next = HWND(wparam.0 as *mut _);
            if next != hwnd {
                let _ = write(|strip| strip.restore = None);
            }
            repaint(hwnd);
            LRESULT(0)
        }
        WM_GETOBJECT => {
            if crate::accessibility::native::is_uia_root_request(lparam)
                && let Some(a11y) = read(|strip| strip.a11y.clone())
            {
                // SAFETY: called from this window's WM_GETOBJECT with the
                // message's own parameters.
                return unsafe { a11y.return_provider(wparam, lparam) };
            }
            // SAFETY: default handling for this window's message.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_DESTROY => {
            let strip =
                STRIP.with(|slot| slot.try_borrow_mut().ok().and_then(|mut slot| slot.take()));
            if let Some(strip) = strip {
                strip.a11y.disconnect();
                // A menu bar that is not attached is not destroyed with the
                // window.
                if let Some(bar) = strip.bar {
                    // SAFETY: queries and frees this thread's own menu.
                    unsafe {
                        if GetMenu(strip.owner) != bar {
                            let _ = DestroyMenu(bar);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        // SAFETY: default handling for this window's messages.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_shows_only_with_the_setting_on_and_never_in_high_contrast() {
        for theme in [
            EffectiveTheme::Light,
            EffectiveTheme::Dark,
            EffectiveTheme::Sepia,
            EffectiveTheme::Dusk,
        ] {
            assert!(!active(false, theme), "{theme:?}: off by default");
            assert!(active(true, theme), "{theme:?}");
        }
        // High contrast keeps the native menu bar (spec 5.4).
        assert!(!active(true, EffectiveTheme::HighContrast));
        assert!(!active(false, EffectiveTheme::HighContrast));
    }

    #[test]
    fn the_setting_is_off_by_default() {
        assert!(!marknexia_core::settings::AppSettings::default().use_menu_strip);
    }

    #[test]
    fn items_are_label_plus_ten_dips_each_side_side_by_side() {
        let slots = item_slots([24, 32, 52, 30], 96);
        assert_eq!(slots, [(0, 44), (44, 52), (96, 72), (168, 50)]);
        assert_eq!(strip_width(&slots), 218);
        // 150 %: the padding scales, the measured text is already pixels.
        let slots = item_slots([36, 48, 78, 45], 144);
        assert_eq!(slots[0], (0, 66));
        assert_eq!(slots[1].0, 66);
        assert_eq!(strip_width(&slots), 36 + 48 + 78 + 45 + 8 * 15);
    }

    #[test]
    fn the_item_under_the_pointer() {
        let slots = item_slots([24, 32, 52, 30], 96);
        assert_eq!(index_at(&slots, -1), None);
        assert_eq!(index_at(&slots, 0), Some(0));
        assert_eq!(index_at(&slots, 43), Some(0));
        assert_eq!(index_at(&slots, 44), Some(1));
        assert_eq!(index_at(&slots, 217), Some(3));
        assert_eq!(index_at(&slots, 218), None);
    }

    #[test]
    fn faces_are_32_dips_high_and_centred_in_the_bar() {
        let client = RECT {
            left: 0,
            top: 0,
            right: 218,
            bottom: 44,
        };
        let face = face_rect((44, 52), &client, 96);
        assert_eq!((face.left, face.right), (44, 96));
        assert_eq!((face.top, face.bottom), (6, 38));
        // A bar lower than the face keeps the face inside it.
        let low = RECT {
            bottom: 20,
            ..client
        };
        let face = face_rect((0, 44), &low, 96);
        assert_eq!((face.top, face.bottom), (0, 20));
    }

    #[test]
    fn access_keys_match_the_native_menu_bar() {
        assert_eq!(mnemonic_index(u16::from(b'F')), Some(0));
        assert_eq!(mnemonic_index(u16::from(b'v')), Some(1));
        assert_eq!(mnemonic_index(u16::from(b'S')), Some(2));
        assert_eq!(mnemonic_index(u16::from(b'h')), Some(3));
        assert_eq!(mnemonic_index(u16::from(b'X')), None);
        for (index, label) in LABELS.iter().enumerate() {
            assert_eq!(label.as_bytes()[0], MNEMONICS[index]);
            assert_eq!(
                ACCESS_KEYS[index],
                format!("Alt+{}", MNEMONICS[index] as char)
            );
        }
    }

    #[test]
    fn alt_mnemonics_and_f10_route_to_the_strip_and_other_chords_do_not() {
        let key = |c: u8| u16::from(c);
        assert_eq!(chord(key(b'F'), false, false, true), Some(Chord::Open(0)));
        assert_eq!(chord(key(b'H'), false, false, true), Some(Chord::Open(3)));
        assert_eq!(chord(VK_F10.0, false, false, false), Some(Chord::MenuMode));
        // Shift+F10 is the context-menu key; Ctrl chords are accelerators.
        assert_eq!(chord(VK_F10.0, false, true, false), None);
        assert_eq!(chord(key(b'F'), true, false, false), None);
        assert_eq!(chord(key(b'F'), true, false, true), None);
        assert_eq!(chord(key(b'F'), false, true, true), None);
        // Without Alt a letter is typing; Alt+Left stays history.
        assert_eq!(chord(key(b'F'), false, false, false), None);
        assert_eq!(chord(VK_LEFT.0, false, false, true), None);
    }

    #[test]
    fn keys_on_the_focused_strip() {
        assert_eq!(strip_key(0, VK_RIGHT.0), StripKey::Move(1));
        assert_eq!(strip_key(3, VK_RIGHT.0), StripKey::Move(0));
        assert_eq!(strip_key(0, VK_LEFT.0), StripKey::Move(3));
        assert_eq!(strip_key(2, VK_HOME.0), StripKey::Move(0));
        assert_eq!(strip_key(1, VK_END.0), StripKey::Move(3));
        for key in [VK_DOWN.0, VK_UP.0, VK_RETURN.0, VK_SPACE.0] {
            assert_eq!(strip_key(2, key), StripKey::Open(2));
        }
        assert_eq!(strip_key(1, VK_ESCAPE.0), StripKey::Leave);
        assert_eq!(strip_key(1, u16::from(b'A')), StripKey::Ignore);
    }

    #[test]
    fn left_and_right_move_across_popups_as_on_the_menu_bar() {
        // In the top popup: Left and Right switch, wrapping.
        assert_eq!(popup_key(0, VK_LEFT.0, false, false), Some(3));
        assert_eq!(popup_key(3, VK_RIGHT.0, false, false), Some(0));
        // Right on an item with a submenu opens the submenu.
        assert_eq!(popup_key(0, VK_RIGHT.0, false, true), None);
        // Left in a submenu closes the submenu; Right on a plain submenu
        // item moves to the next popup.
        assert_eq!(popup_key(1, VK_LEFT.0, true, false), None);
        assert_eq!(popup_key(1, VK_RIGHT.0, true, false), Some(2));
        // Other keys stay with the menu.
        assert_eq!(popup_key(1, VK_DOWN.0, false, false), None);
        assert_eq!(popup_key(1, VK_ESCAPE.0, false, false), None);
    }

    #[test]
    fn alt_alone_is_a_tap_and_alt_with_another_key_is_not() {
        let mut tap = AltTap::default();
        tap.key_down(VK_MENU.0, false);
        assert!(tap.key_up(VK_MENU.0));
        // Alt+F: not a tap.
        tap.key_down(VK_MENU.0, false);
        tap.key_down(u16::from(b'F'), false);
        assert!(!tap.key_up(VK_MENU.0));
        // Held Alt repeats; still one tap.
        tap.key_down(VK_MENU.0, false);
        tap.key_down(VK_MENU.0, true);
        assert!(tap.key_up(VK_MENU.0));
        // A click cancels.
        tap.key_down(VK_MENU.0, false);
        tap.cancel();
        assert!(!tap.key_up(VK_MENU.0));
        // Another key's release is no tap.
        assert!(!tap.key_up(u16::from(b'F')));
    }

    #[test]
    fn only_the_release_of_a_handled_key_down_is_swallowed() {
        let f = u16::from(b'F');
        // F10 (menu mode) swallows its own release, once.
        let mut ups = KeyUps::default();
        ups.key_down(VK_F10.0);
        ups.handled(VK_F10.0);
        assert!(ups.key_up(VK_F10.0));
        assert!(!ups.key_up(VK_F10.0));
        // Shift+F10 is not handled: its releases pass.
        let mut ups = KeyUps::default();
        ups.key_down(VK_SHIFT.0);
        ups.key_down(VK_F10.0);
        assert!(!ups.key_up(VK_F10.0));
        assert!(!ups.key_up(VK_SHIFT.0));
        // Alt+F swallows the Alt release, not the F release.
        let mut ups = KeyUps::default();
        ups.key_down(VK_MENU.0);
        ups.key_down(f);
        ups.handled(VK_MENU.0);
        assert!(!ups.key_up(f));
        assert!(ups.key_up(VK_MENU.0));
        // Alt+numpad entry (Alt+0233): nothing handled, so the Alt release
        // reaches TranslateMessage, which makes the character.
        let mut ups = KeyUps::default();
        for key in [VK_MENU.0, 0x60, 0x62, 0x63, 0x63] {
            ups.key_down(key);
        }
        assert!(!ups.key_up(VK_MENU.0));
        // A stale pending Alt (its release went to a menu loop) is dropped
        // by the next Alt press.
        let mut ups = KeyUps::default();
        ups.handled(VK_MENU.0);
        ups.key_down(VK_MENU.0);
        ups.key_down(0x60);
        assert!(!ups.key_up(VK_MENU.0));
    }

    #[test]
    fn item_states_use_the_deck_tokens_and_system_colours_in_high_contrast() {
        let light = palette(EffectiveTheme::Light);
        assert_eq!(
            item_colors(EffectiveTheme::Light, false, false),
            (None, light.text)
        );
        assert_eq!(
            item_colors(EffectiveTheme::Light, true, false),
            (Some(light.deck_hover), light.text)
        );
        assert_eq!(
            item_colors(EffectiveTheme::Light, true, true),
            (Some(light.deck_pressed), light.text)
        );
        let (fill, text) = item_colors(EffectiveTheme::HighContrast, true, false);
        assert!(matches!(fill, Some(ColorSpec::System(_))));
        assert!(matches!(text, ColorSpec::System(_)));
        let (fill, text) = item_colors(EffectiveTheme::HighContrast, false, false);
        assert_eq!(fill, None);
        assert_eq!(text, ColorSpec::System(SystemColorRole::ButtonText));
    }
}
