//! The breadcrumb path row above the document: native controls.
//!
//! `Repository › folder › subfolder › document.md`. Each folder segment is an
//! owner-drawn `BUTTON` and a Tab stop, so UI Automation reports Buttons
//! with names, Space and Enter work, and the focus ring shows. The document
//! name is a static text, not a tab stop. The row has a fixed pool of
//! [`MAX_CRUMBS`] buttons; unused ones stay hidden, and hidden windows are
//! not Tab stops. The model and the width rules are in `crate::breadcrumb`.
//!
//! No function here borrows the shell state.

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
            DT_VCENTER, GetDC, HFONT, HGDIOBJ, InvalidateRect, ReleaseDC, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT,
        },
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                SetWindowTextW, WINDOW_STYLE, WM_GETOBJECT, WM_NCDESTROY, WS_CHILD, WS_VISIBLE,
            },
        },
    },
    core::PCWSTR,
};

use super::{
    WindowError, child_style, chrome, create_child, fill, native_color,
    style::{self},
};
use crate::{
    accessibility::native::{ToggleButtonAccessibility, is_uia_root_request},
    breadcrumb::{Breadcrumb, MAX_CRUMBS, header_toggle_slots, plan_slots},
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, Palette, SystemColorRole},
};

/// The control id of the first folder button; the others follow.
pub(super) const ID_CRUMB_FIRST: usize = 2060;
/// The document name.
pub(super) const ID_CRUMB_DOCUMENT: usize = ID_CRUMB_FIRST + MAX_CRUMBS;
/// The "Favorite document" toggle at the row's right end (D-5, UI-57).
pub(super) const ID_FAVORITE_TOGGLE: usize = ID_CRUMB_DOCUMENT + 1;
/// The "Side by side" toggle after it (D-5, UI-57).
pub(super) const ID_SIDE_BY_SIDE_TOGGLE: usize = ID_CRUMB_DOCUMENT + 2;
/// Their accessible names (the menu items' words) and tooltips.
pub(super) const FAVORITE_NAME: &str = "Favorite document";
pub(super) const SIDE_BY_SIDE_NAME: &str = "Side by side";
pub(super) const FAVORITE_TIP: &str = "Favorite document (Ctrl+D)";
pub(super) const SIDE_BY_SIDE_TIP: &str = "Side by side (Ctrl+\\)";
/// The toggles' target (hit area) and face, in DIPs (spec 5.6).
const TOGGLE_HIT: u32 = 36;
const TOGGLE_FACE: u32 = 28;
/// Space after the last toggle, in DIPs.
const TOGGLE_END_GAP: u32 = 4;

const BS_OWNERDRAW: u32 = 0x0B;
const SS_NOPREFIX: u32 = 0x80;
const SS_CENTERIMAGE: u32 = 0x200;
const SS_ENDELLIPSIS: u32 = 0x4000;
/// The separator between segments.
const CHEVRON: &str = "\u{203A}";

#[derive(Clone, Copy)]
pub(super) struct BreadcrumbControls {
    pub crumbs: [HWND; MAX_CRUMBS],
    pub document: HWND,
    /// The header toggles (D-5): Favorite document, Side by side.
    pub favorite: HWND,
    pub side_by_side: HWND,
}

impl BreadcrumbControls {
    /// Every window of the row.
    pub(super) fn windows(&self) -> impl Iterator<Item = HWND> + '_ {
        self.crumbs
            .iter()
            .copied()
            .chain([self.document, self.favorite, self.side_by_side])
    }
}

/// Whether `id` is one of the header toggles.
pub(super) fn is_toggle(id: usize) -> bool {
    id == ID_FAVORITE_TOGGLE || id == ID_SIDE_BY_SIDE_TOGGLE
}

thread_local! {
    /// The UI Automation providers of the header toggles, by window.
    static TOGGLES: std::cell::RefCell<Vec<(isize, ToggleButtonAccessibility)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

const TOGGLE_SUBCLASS: usize = 0x4D58_0D05;

fn toggle_accessibility(window: HWND) -> Option<ToggleButtonAccessibility> {
    TOGGLES.with(|toggles| {
        toggles.try_borrow().ok().and_then(|toggles| {
            toggles
                .iter()
                .find(|(candidate, _)| *candidate == window.0 as isize)
                .map(|(_, accessibility)| accessibility.clone())
        })
    })
}

/// A header toggle's window procedure addition: it serves the toggle's
/// UI Automation provider (a Button with the Toggle pattern).
unsafe extern "system" fn toggle_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_GETOBJECT if is_uia_root_request(lparam) => match toggle_accessibility(window) {
            // SAFETY: the provider answers this WM_GETOBJECT.
            Some(accessibility) => unsafe { accessibility.return_provider(wparam, lparam) },
            // SAFETY: default processing of this message.
            None => unsafe { DefSubclassProc(window, message, wparam, lparam) },
        },
        WM_NCDESTROY => {
            if let Some(accessibility) = toggle_accessibility(window) {
                accessibility.disconnect();
            }
            TOGGLES.with(|toggles| {
                if let Ok(mut toggles) = toggles.try_borrow_mut() {
                    toggles.retain(|(candidate, _)| *candidate != window.0 as isize);
                }
            });
            // SAFETY: removes the subclass installed in `create`.
            let _ = unsafe { RemoveWindowSubclass(window, Some(toggle_proc), TOGGLE_SUBCLASS) };
            // SAFETY: default processing of this message.
            unsafe { DefSubclassProc(window, message, wparam, lparam) }
        }
        // SAFETY: default processing of every other message.
        _ => unsafe { DefSubclassProc(window, message, wparam, lparam) },
    }
}

/// The toggles' states: the active document is a favorite (`favorite`)
/// and side-by-side reading is on (`side_by_side`). Called with the menu
/// checks, so Ctrl+D, Ctrl+\\, the menus and the toggles agree. Repaints
/// and tells UI Automation clients what changed.
pub(super) fn sync_toggles(
    controls: &BreadcrumbControls,
    favorite: Option<bool>,
    side_by_side: Option<bool>,
) {
    for (window, on) in [
        (controls.favorite, favorite),
        (controls.side_by_side, side_by_side),
    ] {
        let Some(on) = on else {
            continue;
        };
        if toggle_accessibility(window).is_some_and(|accessibility| accessibility.set_on(on)) {
            // SAFETY: repaint request for this thread's own button.
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
    }
}

/// The state of a header toggle (for painting).
fn toggle_on(window: HWND) -> bool {
    toggle_accessibility(window).is_some_and(|accessibility| accessibility.is_on())
}

/// The folder button number for a control id.
pub(super) fn crumb_slot(id: usize) -> Option<usize> {
    id.checked_sub(ID_CRUMB_FIRST)
        .filter(|slot| *slot < MAX_CRUMBS)
}

pub(super) fn create(parent: HWND, instance: HINSTANCE) -> Result<BreadcrumbControls, WindowError> {
    let mut crumbs = [HWND::default(); MAX_CRUMBS];
    for (slot, crumb) in crumbs.iter_mut().enumerate() {
        *crumb = create_child(
            parent,
            instance,
            windows::core::w!("BUTTON"),
            windows::core::w!(""),
            // Hidden until the row has a segment for it; owner-drawn like
            // the toolbar buttons (themed push buttons ignore dark styles).
            WINDOW_STYLE(child_style(BS_OWNERDRAW).0 & !WS_VISIBLE.0),
            (ID_CRUMB_FIRST + slot) as isize,
        )?;
    }
    let document = create_child(
        parent,
        instance,
        windows::core::w!("STATIC"),
        windows::core::w!(""),
        // Not a tab stop: the document name is not interactive.
        WINDOW_STYLE(WS_CHILD.0 | SS_NOPREFIX | SS_CENTERIMAGE | SS_ENDELLIPSIS),
        ID_CRUMB_DOCUMENT as isize,
    )?;
    // D-5: the toggles come after the path in the Tab order.
    let mut toggles = [HWND::default(); 2];
    for (window, (id, name)) in toggles.iter_mut().zip([
        (ID_FAVORITE_TOGGLE, FAVORITE_NAME),
        (ID_SIDE_BY_SIDE_TOGGLE, SIDE_BY_SIDE_NAME),
    ]) {
        let text = chrome::wide(name);
        *window = create_child(
            parent,
            instance,
            windows::core::w!("BUTTON"),
            PCWSTR::from_raw(text.as_ptr()),
            WINDOW_STYLE(child_style(BS_OWNERDRAW).0 & !WS_VISIBLE.0),
            id as isize,
        )?;
        let accessibility = ToggleButtonAccessibility::new(*window, name);
        TOGGLES.with(|toggles| {
            if let Ok(mut toggles) = toggles.try_borrow_mut() {
                toggles.push((window.0 as isize, accessibility));
            }
        });
        // SAFETY: subclasses this thread's own button; removed in
        // WM_NCDESTROY.
        let _ = unsafe { SetWindowSubclass(*window, Some(toggle_proc), TOGGLE_SUBCLASS, 0) };
    }
    Ok(BreadcrumbControls {
        crumbs,
        document,
        favorite: toggles[0],
        side_by_side: toggles[1],
    })
}

/// The width of `text` in `font`, in pixels.
fn text_width(host: HWND, font: HFONT, text: &str) -> u32 {
    let mut buffer: Vec<u16> = text.encode_utf16().collect();
    let mut area = RECT::default();
    // SAFETY: a window DC of this thread, released below; the font is
    // selected out again before the release.
    unsafe {
        let dc = GetDC(Some(host));
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        style::draw_text(
            dc,
            &mut buffer,
            &mut area,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
        ReleaseDC(Some(host), dc);
    }
    u32::try_from(area.right - area.left).unwrap_or(0)
}

fn set_text(window: HWND, text: &str) {
    let text = chrome::wide(text);
    // SAFETY: NUL-terminated buffer that outlives the call.
    let _ = unsafe { SetWindowTextW(window, PCWSTR::from_raw(text.as_ptr())) };
}

/// The text of the folder buttons and the document name. Returns the
/// accessible names to annotate: (button, name).
pub(super) fn apply_text(controls: &BreadcrumbControls, model: &Breadcrumb) -> Vec<(HWND, String)> {
    let mut names = Vec::new();
    for (slot, window) in controls.crumbs.iter().enumerate() {
        match model.crumbs.get(slot) {
            Some(crumb) => {
                // The window text is the accessible name (a button's UI
                // Automation name); `draw_crumb` paints the label.
                set_text(*window, &crumb.name);
                names.push((*window, crumb.name.clone()));
            }
            None => set_text(*window, ""),
        }
    }
    set_text(controls.document, &model.document);
    names
}

/// Places the row's segments inside `row` (the breadcrumb band) and shows
/// the ones the model has. With `row` empty the whole row hides.
pub(super) fn layout(
    host: HWND,
    controls: &BreadcrumbControls,
    model: &Breadcrumb,
    row: PixelRect,
    (font, document_font): (HFONT, HFONT),
    dpi: u32,
) {
    let visible = row.height > 0 && row.width > 0;
    if !visible {
        for window in controls.windows() {
            chrome::show(window, false);
        }
        return;
    }
    // D-5: the toggles take the row's right end; the path plans in the
    // room left of them.
    let (path_room, toggle_slots) = header_toggle_slots(
        row.width,
        chrome::dip(TOGGLE_HIT, dpi).min(row.height.max(1)),
        chrome::dip(TOGGLE_END_GAP, dpi),
    );
    for (window, slot) in [controls.favorite, controls.side_by_side]
        .into_iter()
        .zip(toggle_slots)
    {
        chrome::set_bounds(
            window,
            PixelRect {
                x: row.x + slot.x,
                y: row.y,
                width: slot.width,
                height: row.height,
            },
        );
        chrome::show(window, slot.width > 0);
    }
    let row = PixelRect {
        width: path_room,
        ..row
    };
    let pad = chrome::dip(PAD, dpi);
    // The separator glyph box (spec 5.6: `E76C`, 12 DIPs).
    let chevron = chrome::dip(CHEVRON_BOX, dpi);
    let natural: Vec<u32> = model
        .crumbs
        .iter()
        .map(|crumb| {
            pad + text_width(host, font, &crumb.label)
                + chrome::dip(GAP, dpi)
                + chevron
                + chrome::dip(GAP, dpi)
        })
        .collect();
    let document = text_width(host, document_font, &model.document) + pad * 2;
    let (slots, document_slot) = plan_slots(
        &natural,
        document,
        row.width,
        chrome::dip(INSET, dpi),
        chrome::dip(MIN_CRUMB, dpi),
        chrome::dip(MIN_DOCUMENT, dpi),
    );
    // Crumbs are 28 DIPs high, centred in the 36-DIP row (spec 5.6), so
    // the sheet's rounded corner and the row's hairline stay clear.
    let height = chrome::dip(CRUMB_HEIGHT, dpi).min(row.height);
    let top = row.y + row.height.saturating_sub(height) / 2;
    for (index, window) in controls.crumbs.iter().enumerate() {
        match slots.get(index).filter(|slot| slot.width > 0) {
            Some(slot) => {
                chrome::set_bounds(
                    *window,
                    PixelRect {
                        x: row.x + slot.x,
                        y: top,
                        width: slot.width,
                        height,
                    },
                );
                chrome::show(*window, true);
            }
            None => chrome::show(*window, false),
        }
    }
    chrome::set_bounds(
        controls.document,
        PixelRect {
            x: row.x + document_slot.x,
            y: top,
            width: document_slot.width,
            height,
        },
    );
    chrome::show(
        controls.document,
        document_slot.width > 0 && !model.document.is_empty(),
    );
}

/// Space left of the first segment, in DIPs.
const INSET: u32 = 4;
/// A crumb's height inside the row (spec 5.6).
const CRUMB_HEIGHT: u32 = 28;
/// The separator glyph box: `E76C` at `type_scale::ICON_SMALL`.
const CHEVRON_BOX: u32 = 12;
/// The separator glyph (Segoe Fluent Icons `ChevronRight`).
const CHEVRON_GLYPH: char = '\u{E76C}';
/// Space left of a segment's text, in DIPs.
const PAD: u32 = 8;
/// Space around the separator, in DIPs.
const GAP: u32 = 2;
/// The narrowest a folder button gets before the row cuts segments off.
const MIN_CRUMB: u32 = 56;
/// The narrowest the document name gets before folder buttons shrink.
const MIN_DOCUMENT: u32 = 96;

/// Paints a header toggle (D-5, UI-57): a 28-DIP face centred in the
/// 36-DIP target, `sheet_subtle` on hover (`deck_hover` pressed); the
/// glyph in `text_secondary` when off and `primary` when on (Favorite:
/// `E734` off, `E735` on; Side by side: `E89A` with a `selection` face
/// when on), and the 2-DIP `primary` focus ring. High contrast: system
/// colours, the on state as a Highlight face with HighlightText.
pub(super) fn draw_toggle(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    glyph_font: HFONT,
    dpi: u32,
) {
    let px = |value: u32| i32::try_from(chrome::dip(value, dpi)).unwrap_or(0);
    let on = toggle_on(item.hwndItem);
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let hot = style::hot(item.hwndItem).is_some();
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let rect = item.rcItem;
    let size = px(TOGGLE_FACE)
        .min(rect.right - rect.left)
        .min(rect.bottom - rect.top)
        .max(0);
    let left = rect.left + (rect.right - rect.left - size) / 2;
    let top = rect.top + (rect.bottom - rect.top - size) / 2;
    let face_rect = RECT {
        left,
        top,
        right: left + size,
        bottom: top + size,
    };
    let favorite = item.CtlID as usize == ID_FAVORITE_TOGGLE;
    let glyph = match (favorite, on) {
        (true, true) => '\u{E735}',
        (true, false) => '\u{E734}',
        (false, _) => '\u{E89A}',
    };
    use ColorSpec::System;
    use SystemColorRole as S;
    let (background, face, glyph_color, ring) = if high_contrast {
        (
            System(S::Window),
            if on || pressed {
                Some(System(S::Highlight))
            } else {
                None
            },
            if on || pressed {
                System(S::HighlightText)
            } else {
                System(S::WindowText)
            },
            System(S::WindowText),
        )
    } else {
        (
            colors.sheet,
            if pressed {
                Some(colors.deck_hover)
            } else if hot {
                Some(colors.sheet_subtle)
            } else if on && !favorite {
                Some(colors.selection)
            } else {
                None
            },
            if on {
                colors.primary
            } else if hot || pressed {
                colors.text
            } else {
                colors.text_secondary
            },
            colors.primary,
        )
    };
    // The hover fade (UI-58), outside high contrast and not while pressed.
    let face = match style::hover_fade(item.hwndItem) {
        Some(amount) if !high_contrast && !pressed => {
            let rest = if on && !favorite {
                colors.selection
            } else {
                colors.sheet
            };
            Some(super::tab_look::mix(
                native_color(rest),
                native_color(colors.sheet_subtle),
                amount,
            ))
        }
        _ => face.map(native_color),
    };
    let radius = px(crate::theme::radius::CONTROL);
    let painted = !high_contrast
        && super::render2d::enabled(theme)
        && super::render2d::paint(item.hDC, &rect, dpi, |canvas| {
            canvas.fill(&rect, native_color(background));
            if let Some(face) = face {
                canvas.fill_round(&face_rect, face, radius);
            }
            canvas.glyph(
                glyph,
                &face_rect,
                native_color(glyph_color),
                crate::theme::type_scale::ICON.size,
            );
            if focus {
                canvas.focus_ring(&face_rect, native_color(ring), radius);
            }
        });
    if painted {
        return;
    }
    let dc = item.hDC;
    fill(dc, &rect, native_color(background));
    if let Some(face) = face {
        style::fill_round(dc, &face_rect, face, radius);
    }
    if high_contrast && hot && !on && !pressed {
        style::frame_round(dc, &face_rect, native_color(System(S::Highlight)), radius);
    }
    let mut text: Vec<u16> = String::from(glyph).encode_utf16().collect();
    // SAFETY: the DC comes from WM_DRAWITEM and is valid for this message;
    // the previous font is selected back.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, native_color(glyph_color));
        let previous = SelectObject(dc, HGDIOBJ(glyph_font.0));
        let mut area = face_rect;
        style::draw_text(
            dc,
            &mut text,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
    }
    if focus {
        let ring = native_color(ring);
        style::frame_round(dc, &face_rect, ring, radius);
        style::frame_round(dc, &style::inset(&face_rect, 1, 1), ring, radius);
    }
}

/// Paints one folder button (spec 5.6, UI-15): the label in `body`
/// `text_secondary` (`text` while hovered or pressed), a `radius::CONTROL`
/// face in `sheet_subtle` on hover (`deck_hover` pressed), the chevron
/// `E76C` (12 DIPs, `text_tertiary`) at its right, and a 2-DIP `primary`
/// focus ring while the button has keyboard focus. Direct2D outside high
/// contrast; GDI there (Window, WindowText and Highlight) and as fallback.
pub(super) fn draw_crumb(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    font: HFONT,
    dpi: u32,
    label_text: &str,
) {
    let px = |value: u32| i32::try_from(chrome::dip(value, dpi)).unwrap_or(0);
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let hot = style::hot(item.hwndItem).is_some();
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let rect = item.rcItem;
    // The face leaves room for the 2-DIP ring inside the button.
    let separator = RECT {
        left: (rect.right - px(GAP) - px(CHEVRON_BOX)).max(rect.left),
        right: (rect.right - px(GAP)).max(rect.left),
        ..rect
    };
    let body = RECT {
        right: (separator.left - px(GAP)).max(rect.left),
        ..style::inset(&rect, 1, 1)
    };
    let label = RECT {
        left: rect.left + px(PAD),
        right: (body.right - px(GAP)).max(rect.left + px(PAD)),
        ..rect
    };
    if !high_contrast {
        let face = if pressed {
            Some(native_color(colors.deck_hover))
        } else if let Some(amount) = style::hover_fade(item.hwndItem) {
            // The hover fade (UI-58).
            Some(super::tab_look::mix(
                native_color(colors.sheet),
                native_color(colors.sheet_subtle),
                amount,
            ))
        } else if hot {
            Some(native_color(colors.sheet_subtle))
        } else {
            None
        };
        let label_color = if hot || pressed {
            colors.text
        } else {
            colors.text_secondary
        };
        let radius = px(crate::theme::radius::CONTROL);
        let painted = super::render2d::enabled(theme)
            && super::render2d::paint(item.hDC, &rect, dpi, |canvas| {
                canvas.fill(&rect, native_color(colors.sheet));
                if let Some(face) = face {
                    canvas.fill_round(&body, face, radius);
                }
                canvas.text(
                    label_text,
                    &label,
                    native_color(label_color),
                    super::render2d::Font::new(
                        crate::theme::type_scale::BODY,
                        super::render2d::Align::Leading,
                    ),
                );
                canvas.glyph(
                    CHEVRON_GLYPH,
                    &separator,
                    native_color(colors.text_tertiary),
                    crate::theme::type_scale::ICON_SMALL.size,
                );
                if focus {
                    canvas.focus_ring(&body, native_color(colors.primary), radius);
                }
            });
        if painted {
            return;
        }
    }
    draw_crumb_gdi(
        item,
        theme,
        colors,
        font,
        dpi,
        label_text,
        (body, label, separator),
    );
}

/// The GDI path of [`draw_crumb`]: high contrast, or no Direct2D.
fn draw_crumb_gdi(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    font: HFONT,
    dpi: u32,
    label_text: &str,
    (body, label_box, separator): (RECT, RECT, RECT),
) {
    let px = |value: u32| i32::try_from(chrome::dip(value, dpi)).unwrap_or(0);
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let hot = style::hot(item.hwndItem).is_some();
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let dc = item.hDC;
    let rect = item.rcItem;
    let (background, face, label_color, chevron_color, ring) = if high_contrast {
        use ColorSpec::System;
        use SystemColorRole as S;
        (
            System(S::Window),
            if pressed {
                Some(System(S::Highlight))
            } else {
                None
            },
            if pressed {
                System(S::HighlightText)
            } else {
                System(S::WindowText)
            },
            System(S::WindowText),
            System(S::WindowText),
        )
    } else {
        (
            colors.sheet,
            if pressed {
                Some(colors.deck_hover)
            } else if hot {
                Some(colors.sheet_subtle)
            } else {
                None
            },
            if hot || pressed {
                colors.text
            } else {
                colors.text_secondary
            },
            colors.text_tertiary,
            colors.primary,
        )
    };
    let radius = px(crate::theme::radius::CONTROL);
    fill(dc, &rect, native_color(background));
    if let Some(face) = face {
        style::fill_round(dc, &body, native_color(face), radius);
    }
    if high_contrast && hot && !pressed {
        style::frame_round(
            dc,
            &body,
            native_color(ColorSpec::System(SystemColorRole::Highlight)),
            radius,
        );
    }
    let mut label: Vec<u16> = label_text.encode_utf16().collect();
    let mut chevron: Vec<u16> = CHEVRON.encode_utf16().collect();
    // SAFETY: the DC and rectangle come from WM_DRAWITEM and are valid for
    // this message; the previous font is selected back.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        SetTextColor(dc, native_color(chevron_color));
        let mut area = separator;
        style::draw_text(
            dc,
            &mut chevron,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SetTextColor(dc, native_color(label_color));
        let mut area = label_box;
        style::draw_text(
            dc,
            &mut label,
            &mut area,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(dc, previous);
    }
    if focus {
        // A 2-pixel focus ring, as the toolbar buttons.
        let ring = native_color(ring);
        style::frame_round(dc, &body, ring, radius);
        style::frame_round(dc, &style::inset(&body, 1, 1), ring, radius);
    }
}
