//! The diagnostics bar (.NET `DiagnosticInfoBar` and `ShowDiagnostic`): one
//! message with its severity, above the document, open until the Close
//! button dismisses it or a newer message replaces it. It is an inset card
//! inside the sheet (spec 5.8, UI-17): the shell window paints the card
//! (`paint_card`); the glyph, the message and Close sit inside it.

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, RECT},
        Graphics::Gdi::{
            DT_CENTER, DT_SINGLELINE, DT_VCENTER, HDC, HFONT, HGDIOBJ, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT,
        },
        UI::{
            Controls::DRAWITEMSTRUCT,
            WindowsAndMessaging::{WINDOW_STYLE, WS_CHILD},
        },
    },
    core::w,
};

use marknexia_core::contracts::DiagnosticSeverity;

use super::{
    WindowError,
    chrome::{ID_DIAGNOSTIC_CLOSE, ID_DIAGNOSTIC_ICON, ID_DIAGNOSTIC_TEXT, dip, set_bounds},
    create_child, fill, native_color, render2d,
};
use crate::{
    chrome_model::DiagnosticMessage,
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, Palette, SystemColorRole},
};

const BS_OWNERDRAW: u32 = 0x0B;
const SS_OWNERDRAW: u32 = 0x0D;
const SS_NOPREFIX: u32 = 0x80;
const SS_CENTERIMAGE: u32 = 0x200;
const SS_ENDELLIPSIS: u32 = 0x4000;
const WS_TABSTOP: u32 = 0x0001_0000;

#[derive(Clone, Copy)]
pub(super) struct DiagnosticsControls {
    /// Owner-drawn severity stripe and glyph (an image named by severity).
    pub icon: HWND,
    /// The message as plain static text: UIA exposes it as Text named by
    /// its window text, "Warning: …" (an owner-drawn static is an image).
    pub text: HWND,
    pub close: HWND,
}

/// Created hidden; `layout` shows them when the bar is open.
pub(super) fn create(
    parent: HWND,
    instance: HINSTANCE,
) -> Result<DiagnosticsControls, WindowError> {
    let icon = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!(""),
        WINDOW_STYLE(WS_CHILD.0 | SS_OWNERDRAW),
        ID_DIAGNOSTIC_ICON as isize,
    )?;
    let text = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!(""),
        WINDOW_STYLE(WS_CHILD.0 | SS_NOPREFIX | SS_CENTERIMAGE | SS_ENDELLIPSIS),
        ID_DIAGNOSTIC_TEXT as isize,
    )?;
    let close = create_child(
        parent,
        instance,
        w!("BUTTON"),
        w!("Close"),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP | BS_OWNERDRAW),
        ID_DIAGNOSTIC_CLOSE as isize,
    )?;
    Ok(DiagnosticsControls { icon, text, close })
}

/// The controls inside the card (spec 5.8): the severity glyph in a 32-DIP
/// slot 4 DIPs in, the message, and the 44-DIP Close target 4 DIPs before
/// the card's right end; all 44 DIPs high and centred in the 48-DIP card,
/// so the card's border and rounded corners (painted by the shell window)
/// stay visible around them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct CardLayout {
    pub card: PixelRect,
    pub icon: PixelRect,
    pub text: PixelRect,
    pub close: PixelRect,
}

pub(super) fn card_layout(row: PixelRect, dpi: u32) -> CardLayout {
    let card = crate::layout::diagnostics_card(row, dpi);
    let inset = dip(4, dpi).min(card.width / 8);
    let target = dip(44, dpi).min(card.height);
    let y = card.y + card.height.saturating_sub(target) / 2;
    let inner = card.width.saturating_sub(inset.saturating_mul(2));
    let button = target.min(inner / 2);
    let icon = dip(32, dpi).min(inner.saturating_sub(button) / 2);
    let left = card.x + inset;
    let close_x = (card.right().saturating_sub(inset)).saturating_sub(button);
    let text_x = left + icon;
    CardLayout {
        card,
        icon: PixelRect {
            x: left,
            y,
            width: icon,
            height: target,
        },
        text: PixelRect {
            x: text_x,
            y,
            width: close_x.saturating_sub(text_x),
            height: target,
        },
        close: PixelRect {
            x: close_x,
            y,
            width: button,
            height: target,
        },
    }
}

/// Places the severity glyph, the message and the Close button inside the
/// card of the diagnostics row `bar`.
pub(super) fn layout(controls: &DiagnosticsControls, bar: PixelRect, dpi: u32) {
    let parts = card_layout(bar, dpi);
    set_bounds(controls.icon, parts.icon);
    set_bounds(controls.text, parts.text);
    set_bounds(controls.close, parts.close);
}

/// Announces a new message to assistive technology: a UIA notification
/// from the message element's host provider (Narrator reads it), plus the
/// MSAA live-region event for older clients.
pub(super) fn announce(text_window: HWND, message: &str) {
    use windows::{
        Win32::UI::{
            Accessibility::{
                NotificationKind_Other, NotificationProcessing_ImportantMostRecent, NotifyWinEvent,
                UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
            },
            WindowsAndMessaging::{CHILDID_SELF, EVENT_OBJECT_LIVEREGIONCHANGED, OBJID_CLIENT},
        },
        core::BSTR,
    };
    // SAFETY: the window is this thread's own control; the provider is
    // released on drop; the BSTRs outlive the call.
    unsafe {
        if let Ok(provider) = UiaHostProviderFromHwnd(text_window) {
            let _ = UiaRaiseNotificationEvent(
                &provider,
                NotificationKind_Other,
                NotificationProcessing_ImportantMostRecent,
                &BSTR::from(message),
                &BSTR::from("MarknexiaDiagnostic"),
            );
        }
        NotifyWinEvent(
            EVENT_OBJECT_LIVEREGIONCHANGED,
            text_window,
            OBJID_CLIENT.0,
            CHILDID_SELF as i32,
        );
    }
}

/// The .NET InfoBar icons (Segoe MDL2 Assets): Info, Warning, ErrorBadge.
fn severity_glyph(severity: DiagnosticSeverity) -> char {
    match severity {
        DiagnosticSeverity::Info => '\u{E946}',
        DiagnosticSeverity::Warning => '\u{E7BA}',
        DiagnosticSeverity::Error => '\u{EA39}',
    }
}

/// The colours of the diagnostics card (spec 5.8, UI-17).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CardColors {
    /// The card fill: the tone at 10 % over the sheet. The message, the
    /// glyph slot and the Close button paint it as their background.
    pub fill: ColorSpec,
    /// The one-pixel card border: the tone at 35 % over the sheet.
    pub border: ColorSpec,
    /// The severity glyph.
    pub tone: ColorSpec,
    /// The message text.
    pub text: ColorSpec,
    /// The sheet around the card.
    pub sheet: ColorSpec,
}

/// The card colours for `severity` (info when no message is shown). High
/// contrast: Window with a WindowText border, glyph and text; the glyph
/// carries the meaning (spec 3.5).
pub(super) fn card_colors(
    theme: EffectiveTheme,
    colors: Palette,
    severity: Option<DiagnosticSeverity>,
) -> CardColors {
    if theme == EffectiveTheme::HighContrast {
        let window = ColorSpec::System(SystemColorRole::Window);
        let text = ColorSpec::System(SystemColorRole::WindowText);
        return CardColors {
            fill: window,
            border: text,
            tone: text,
            text,
            sheet: window,
        };
    }
    let tone = match severity.unwrap_or(DiagnosticSeverity::Info) {
        DiagnosticSeverity::Info => colors.info,
        DiagnosticSeverity::Warning => colors.warning,
        DiagnosticSeverity::Error => colors.danger,
    };
    CardColors {
        fill: colors.sheet.mix(tone, 10),
        border: colors.sheet.mix(tone, 35),
        tone,
        text: colors.text,
        sheet: colors.sheet,
    }
}

/// The shell window's part of the row (`WM_ERASEBKGND`): the sheet around
/// the card, and the card itself (fill, one-pixel border, `radius::SURFACE`
/// corners). Direct2D outside high contrast; GDI otherwise or as fallback.
pub(super) fn paint_card(
    dc: HDC,
    row: PixelRect,
    theme: EffectiveTheme,
    colors: CardColors,
    dpi: u32,
) {
    if row.width == 0 || row.height == 0 {
        return;
    }
    let card = to_rect(card_layout(row, dpi).card);
    let bounds = to_rect(row);
    let radius = i32::try_from(dip(crate::theme::radius::SURFACE, dpi)).unwrap_or(8);
    let painted = render2d::enabled(theme)
        && render2d::paint(dc, &bounds, dpi, |canvas| {
            canvas.fill(&bounds, native_color(colors.sheet));
            canvas.fill_round(&card, native_color(colors.border), radius);
            let inner = super::style::inset(&card, 1, 1);
            canvas.fill_round(&inner, native_color(colors.fill), (radius - 1).max(0));
        });
    if !painted {
        fill(dc, &bounds, native_color(colors.sheet));
        super::style::fill_round(dc, &card, native_color(colors.fill), radius);
        super::style::frame_round(dc, &card, native_color(colors.border), radius);
    }
}

fn to_rect(rect: PixelRect) -> RECT {
    RECT {
        left: i32::try_from(rect.x).unwrap_or(i32::MAX),
        top: i32::try_from(rect.y).unwrap_or(i32::MAX),
        right: i32::try_from(rect.right()).unwrap_or(i32::MAX),
        bottom: i32::try_from(rect.bottom()).unwrap_or(i32::MAX),
    }
}

/// Paints the severity glyph (`E946` / `E7BA` / `EA39`) in the tone colour
/// on the card fill. Direct2D outside high contrast; GDI otherwise.
pub(super) fn draw_icon(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    message: Option<&DiagnosticMessage>,
    glyph_font: HFONT,
    dpi: u32,
) {
    let card = card_colors(theme, colors, message.map(|message| message.severity));
    let dc = item.hDC;
    let rect = item.rcItem;
    let glyph = message.map(|message| severity_glyph(message.severity));
    let painted = render2d::enabled(theme)
        && render2d::paint(dc, &rect, dpi, |canvas| {
            canvas.fill(&rect, native_color(card.fill));
            if let Some(glyph) = glyph {
                canvas.glyph(
                    glyph,
                    &rect,
                    native_color(card.tone),
                    crate::theme::type_scale::ICON.size,
                );
            }
        });
    if painted {
        return;
    }
    fill(dc, &rect, native_color(card.fill));
    let Some(glyph) = glyph else {
        return;
    };
    // SAFETY: the DC is valid for WM_DRAWITEM; the previous font is
    // restored before returning.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        let previous = SelectObject(dc, HGDIOBJ(glyph_font.0));
        SetTextColor(dc, native_color(card.tone));
        let mut glyph: Vec<u16> = glyph.to_string().encode_utf16().collect();
        let mut area = rect;
        super::style::draw_text(
            dc,
            &mut glyph,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_holds_its_controls_at_every_scale() {
        for dpi in [96, 120, 144, 168, 192] {
            let row = PixelRect {
                x: 300,
                y: 200,
                width: dip(900, dpi),
                height: crate::layout::Dip::DIAGNOSTICS_HEIGHT.to_pixels(dpi),
            };
            let parts = card_layout(row, dpi);
            let target = dip(44, dpi);
            for control in [parts.icon, parts.text, parts.close] {
                assert!(control.x >= parts.card.x, "{dpi}");
                assert!(control.right() <= parts.card.right(), "{dpi}");
                // Inside the border, clear of the rounded corners.
                assert!(control.y > parts.card.y, "{dpi}");
                assert!(control.bottom() < parts.card.bottom(), "{dpi}");
                assert_eq!(control.height, target, "{dpi}");
            }
            assert_eq!(parts.close.width, target, "{dpi}: the Close target");
            assert_eq!(parts.icon.width, dip(32, dpi), "{dpi}");
            assert_eq!(parts.text.x, parts.icon.right(), "{dpi}");
            assert_eq!(parts.close.x, parts.text.right(), "{dpi}");
            assert_eq!(
                parts.close.right() + dip(4, dpi),
                parts.card.right(),
                "{dpi}"
            );
        }
    }

    #[test]
    fn high_contrast_cards_use_system_colours_only() {
        let colors = card_colors(
            EffectiveTheme::HighContrast,
            crate::theme::palette(EffectiveTheme::HighContrast),
            Some(DiagnosticSeverity::Error),
        );
        for color in [
            colors.fill,
            colors.border,
            colors.tone,
            colors.text,
            colors.sheet,
        ] {
            assert!(matches!(color, ColorSpec::System(_)), "{color:?}");
        }
        let light = crate::theme::palette(EffectiveTheme::Light);
        let warning = card_colors(
            EffectiveTheme::Light,
            light,
            Some(DiagnosticSeverity::Warning),
        );
        assert_eq!(warning.tone, light.warning);
        assert_eq!(warning.fill, light.sheet.mix(light.warning, 10));
        assert_eq!(warning.border, light.sheet.mix(light.warning, 35));
    }
}
