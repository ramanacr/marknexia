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
        Foundation::{HINSTANCE, HWND, RECT},
        Graphics::Gdi::{
            DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
            DT_VCENTER, GetDC, HFONT, HGDIOBJ, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
            TRANSPARENT,
        },
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED},
            WindowsAndMessaging::{SetWindowTextW, WINDOW_STYLE, WS_CHILD, WS_VISIBLE},
        },
    },
    core::PCWSTR,
};

use super::{
    WindowError, child_style, chrome, create_child, fill, native_color,
    style::{self},
};
use crate::{
    breadcrumb::{Breadcrumb, MAX_CRUMBS, plan_slots},
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, Palette, SystemColorRole},
};

/// The control id of the first folder button; the others follow.
pub(super) const ID_CRUMB_FIRST: usize = 2060;
/// The document name.
pub(super) const ID_CRUMB_DOCUMENT: usize = ID_CRUMB_FIRST + MAX_CRUMBS;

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
}

impl BreadcrumbControls {
    /// Every window of the row.
    pub(super) fn windows(&self) -> impl Iterator<Item = HWND> + '_ {
        self.crumbs.iter().copied().chain([self.document])
    }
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
    Ok(BreadcrumbControls { crumbs, document })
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
            Some(colors.deck_hover)
        } else if hot {
            Some(colors.sheet_subtle)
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
                    canvas.fill_round(&body, native_color(face), radius);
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
