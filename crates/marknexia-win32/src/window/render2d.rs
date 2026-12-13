//! The Direct2D / DirectWrite paint engine of the owner-drawn chrome (UI
//! revamp "Thread", phase P1; `compat/decisions/ui-revamp.md` UI-7).
//!
//! One engine per UI thread: an `ID2D1Factory`, an `IDWriteFactory`, one
//! `ID2D1DCRenderTarget` and a small cache of text formats. A paint binds
//! the target to the paint or owner-draw DC (`BindDC`) for the item's
//! rectangle, so the shell keeps its `WM_PAINT` / `WM_DRAWITEM` structure
//! and every GDI-hosted control around it. The target draws in physical
//! pixels (target DPI 96): callers pass the same pixel rectangles as for
//! GDI, and sizes in DIPs become pixels with the window DPI
//! ([`Canvas::px`], [`font_px`]), so a per-monitor DPI change only selects
//! other text formats.
//!
//! [`paint`] returns `false` when the engine is not available (factory or
//! target creation failed), when the device was lost
//! (`D2DERR_RECREATE_TARGET`: the target is dropped and made again on the
//! next paint) or when a text format could not be made. The caller then
//! paints the item with its GDI path, which is unchanged. High contrast
//! never comes here ([`enabled`]): it keeps the GDI path and the system
//! colours only.
//!
//! [`release`] drops every Direct2D and DirectWrite object (`WM_DESTROY`).

use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{COLORREF, D2DERR_RECREATE_TARGET, RECT},
        Graphics::{
            Direct2D::{
                Common::{D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1CreateFactory, ID2D1DCRenderTarget,
                ID2D1Factory, ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_GDI_NATURAL,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
                DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
                DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    layout::Dip,
    theme::{EffectiveTheme, TypeFace, TypeToken},
};

/// Text formats kept per thread; the oldest goes first beyond this. A
/// window uses about six (three tokens, two alignments) per DPI.
const FORMAT_CACHE: usize = 24;

// ---------------------------------------------------------------------------
// Pure helpers (unit tested)
// ---------------------------------------------------------------------------

/// One 8-bit colour channel as a Direct2D channel (0.0 to 1.0).
#[must_use]
pub(super) fn channel(value: u32) -> f32 {
    (value & 0xff) as f32 / 255.0
}

/// A GDI `COLORREF` (0x00BBGGRR) as an opaque Direct2D colour.
#[must_use]
pub(super) fn color_f(color: COLORREF) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: channel(color.0),
        g: channel(color.0 >> 8),
        b: channel(color.0 >> 16),
        a: 1.0,
    }
}

/// `value` DIPs in physical pixels at `dpi`, rounded up as the layout
/// rounds (`Dip::to_pixels`), so Direct2D and GDI faces have one size.
#[must_use]
pub(super) fn px(value: u32, dpi: u32) -> i32 {
    i32::try_from(Dip(value).to_pixels(dpi)).unwrap_or(i32::MAX)
}

/// The font size (em height) in pixels of a `size`-DIP type token at
/// `dpi`: the height the GDI fonts of the chrome use (`style::font`).
#[must_use]
pub(super) fn font_px(size: u32, dpi: u32) -> u32 {
    Dip(size).to_pixels(dpi)
}

/// `rect` (DC pixels) in the coordinates of a target bound at `origin`.
#[must_use]
pub(super) fn local_rect(rect: &RECT, origin: (i32, i32)) -> D2D_RECT_F {
    D2D_RECT_F {
        left: (rect.left - origin.0) as f32,
        top: (rect.top - origin.1) as f32,
        right: (rect.right - origin.0) as f32,
        bottom: (rect.bottom - origin.1) as f32,
    }
}

/// The path of a `width`-pixel stroke drawn inside `rect`: inset by half
/// the width, so the stroke covers whole pixels and stays inside the face
/// (as the GDI pen of `style::frame_round`). Never inverted.
#[must_use]
pub(super) fn stroke_rect(rect: D2D_RECT_F, width: f32) -> D2D_RECT_F {
    let half = width / 2.0;
    let left = rect.left + half;
    let top = rect.top + half;
    D2D_RECT_F {
        left,
        top,
        right: (rect.right - half).max(left),
        bottom: (rect.bottom - half).max(top),
    }
}

/// A corner radius that fits `rect`: at most half its width and height
/// (a larger radius makes a pill, never a wider curve), never negative.
#[must_use]
pub(super) fn clamp_radius(rect: D2D_RECT_F, radius: f32) -> f32 {
    let width = (rect.right - rect.left).max(0.0);
    let height = (rect.bottom - rect.top).max(0.0);
    radius.min(width / 2.0).min(height / 2.0).max(0.0)
}

/// Whether `rect` has an area.
fn has_area(rect: D2D_RECT_F) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

/// Horizontal text alignment in the layout box (always vertically centred,
/// one line, ellipsis at the end).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Align {
    Leading,
    Center,
}

/// A DirectWrite font: a type token and an alignment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Font {
    pub token: TypeToken,
    pub align: Align,
}

impl Font {
    #[must_use]
    pub(super) const fn new(token: TypeToken, align: Align) -> Self {
        Self { token, align }
    }
}

/// The installed face of `face`: the Windows 11 name when GDI found the
/// Windows 11 faces, else the Windows 10 fallback (`style` detects them).
fn face_name(face: TypeFace) -> &'static str {
    let (preferred, fallback) = face.names();
    let installed = match face {
        TypeFace::Icons => super::style::icon_face() == preferred,
        TypeFace::Small | TypeFace::Text | TypeFace::Display => {
            super::style::text_face() == TypeFace::Text.names().0
        }
    };
    if installed { preferred } else { fallback }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FormatKey {
    face: &'static str,
    size: u32,
    weight: u32,
    align: Align,
}

// ---------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------

struct Engine {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    /// Made on first use; dropped on device loss.
    target: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    formats: Vec<(FormatKey, IDWriteTextFormat)>,
}

enum Slot {
    Untried,
    /// Factory creation failed: GDI paints until the window closes.
    Unavailable,
    Ready(Engine),
}

thread_local! {
    static ENGINE: RefCell<Slot> = const { RefCell::new(Slot::Untried) };
}

impl Engine {
    fn create() -> Option<Self> {
        // SAFETY: plain factory creation; the factories live in the
        // thread-local slot and are released by `release`.
        let d2d =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .ok()?;
        // SAFETY: as above.
        let dwrite =
            unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        Some(Self {
            d2d,
            dwrite,
            target: None,
            formats: Vec::new(),
        })
    }

    fn target(&mut self) -> Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
        if self.target.is_none() {
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                // Opaque: every item paints its own background first, and
                // an opaque target keeps ClearType text, as GDI draws it.
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                // Physical pixels: 1 unit is 1 pixel (module comment).
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            // SAFETY: the properties are a live local.
            let target = unsafe { self.d2d.CreateDCRenderTarget(&properties) }.ok()?;
            let black = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            };
            // SAFETY: the colour is a live local; the brush belongs to
            // the target and is dropped with it.
            let brush = unsafe { target.CreateSolidColorBrush(&black, None) }.ok()?;
            self.target = Some((target, brush));
        }
        self.target.clone()
    }

    fn format(&mut self, key: FormatKey) -> Option<IDWriteTextFormat> {
        if let Some((_, format)) = self.formats.iter().find(|(candidate, _)| *candidate == key) {
            return Some(format.clone());
        }
        let face: Vec<u16> = key.face.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `face` is a live NUL-terminated buffer during the call.
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                PCWSTR::from_raw(face.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT(i32::try_from(key.weight).unwrap_or(400)),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                key.size as f32,
                w!("en-us"),
            )
        }
        .ok()?;
        // SAFETY: setters of the format made above; the trimming options
        // are a live local and the sign is kept by the format.
        unsafe {
            format
                .SetTextAlignment(match key.align {
                    Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                    Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                })
                .ok()?;
            format
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)
                .ok()?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&format).ok()?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign).ok()?;
        }
        if self.formats.len() >= FORMAT_CACHE {
            self.formats.remove(0);
        }
        self.formats.push((key, format.clone()));
        Some(format)
    }
}

/// Whether chrome in `theme` paints through Direct2D. High contrast keeps
/// the GDI path: system colours only, no blended edges.
#[must_use]
pub(super) fn enabled(theme: EffectiveTheme) -> bool {
    theme != EffectiveTheme::HighContrast
}

/// Drops the engine (`WM_DESTROY`). A later paint on this thread makes a
/// new one.
pub(super) fn release() {
    let previous = ENGINE.with(|slot| {
        slot.try_borrow_mut()
            .map(|mut slot| std::mem::replace(&mut *slot, Slot::Untried))
            .ok()
    });
    drop(previous);
}

/// Paints `bounds` of `dc` through Direct2D: `draw` gets a [`Canvas`] in
/// the DC's pixel coordinates. Returns `false` when nothing was presented
/// or the paint is incomplete; the caller then paints with GDI.
pub(super) fn paint(dc: HDC, bounds: &RECT, dpi: u32, draw: impl FnOnce(&mut Canvas)) -> bool {
    if bounds.right <= bounds.left || bounds.bottom <= bounds.top || dc.is_invalid() {
        return false;
    }
    ENGINE.with(|slot| {
        // A nested paint (never expected) falls back to GDI.
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return false;
        };
        if matches!(*slot, Slot::Untried) {
            *slot = Engine::create().map_or(Slot::Unavailable, Slot::Ready);
        }
        let Slot::Ready(engine) = &mut *slot else {
            return false;
        };
        let Some((target, brush)) = engine.target() else {
            return false;
        };
        // SAFETY: the DC belongs to the caller's paint and outlives the
        // BeginDraw/EndDraw pair below; the rectangle is a live local.
        if unsafe { target.BindDC(dc, bounds) }.is_err() {
            engine.target = None;
            return false;
        }
        // SAFETY: drawing calls on this thread's target between
        // BeginDraw and EndDraw.
        unsafe {
            target.BeginDraw();
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        }
        let mut canvas = Canvas {
            engine,
            target: &target,
            brush: &brush,
            origin: (bounds.left, bounds.top),
            dpi,
            complete: true,
        };
        draw(&mut canvas);
        let complete = canvas.complete;
        // SAFETY: ends the BeginDraw above.
        match unsafe { target.EndDraw(None, None) } {
            Ok(()) => complete,
            Err(error) => {
                // Device loss (D2DERR_RECREATE_TARGET): make the target
                // and its brush again on the next paint. Any other failure
                // renews the text formats too.
                engine.target = None;
                if error.code() != D2DERR_RECREATE_TARGET {
                    engine.formats.clear();
                }
                false
            }
        }
    })
}

/// Drawing helpers for one [`paint`]. Rectangles are DC pixels, as for
/// GDI; colours are `COLORREF`s (`native_color`).
pub(super) struct Canvas<'a> {
    engine: &'a mut Engine,
    target: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    origin: (i32, i32),
    dpi: u32,
    /// Cleared when a text format could not be made.
    complete: bool,
}

impl Canvas<'_> {
    /// `value` DIPs in pixels at the window DPI.
    #[must_use]
    pub(super) fn px(&self, value: u32) -> i32 {
        px(value, self.dpi)
    }

    fn set_color(&self, color: COLORREF) {
        // SAFETY: a live local colour; the brush belongs to the target.
        unsafe { self.brush.SetColor(&color_f(color)) };
    }

    /// Fills `rect` with `color` (square corners, no blending at pixel
    /// edges).
    pub(super) fn fill(&mut self, rect: &RECT, color: COLORREF) {
        let area = local_rect(rect, self.origin);
        if !has_area(area) {
            return;
        }
        self.set_color(color);
        // SAFETY: drawing between BeginDraw and EndDraw (`paint`).
        unsafe { self.target.FillRectangle(&area, self.brush) };
    }

    /// Fills `rect` with `color`, corners rounded by `radius` pixels
    /// (antialiased).
    pub(super) fn fill_round(&mut self, rect: &RECT, color: COLORREF, radius: i32) {
        let area = local_rect(rect, self.origin);
        if !has_area(area) {
            return;
        }
        let radius = clamp_radius(area, radius as f32);
        if radius <= 0.0 {
            self.fill(rect, color);
            return;
        }
        self.set_color(color);
        let rounded = D2D1_ROUNDED_RECT {
            rect: area,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: as `fill`.
        unsafe { self.target.FillRoundedRectangle(&rounded, self.brush) };
    }

    /// A `width`-pixel `color` outline inside `rect`, corners rounded by
    /// `radius` pixels.
    pub(super) fn stroke_round(&mut self, rect: &RECT, color: COLORREF, radius: i32, width: i32) {
        let width = width.max(1) as f32;
        let area = stroke_rect(local_rect(rect, self.origin), width);
        if !has_area(area) {
            return;
        }
        // The path runs half a stroke inside the face edge.
        let radius = clamp_radius(area, (radius as f32 - width / 2.0).max(0.0));
        self.set_color(color);
        let rounded = D2D1_ROUNDED_RECT {
            rect: area,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: as `fill`.
        unsafe {
            self.target
                .DrawRoundedRectangle(&rounded, self.brush, width, None)
        };
    }

    /// The keyboard focus ring: a `metrics::FOCUS_RING`-DIP `color` stroke
    /// just inside `rect`, corners rounded by `radius` pixels.
    pub(super) fn focus_ring(&mut self, rect: &RECT, color: COLORREF, radius: i32) {
        let width = self.px(crate::theme::metrics::FOCUS_RING);
        self.stroke_round(rect, color, radius, width);
    }

    /// One line of `text` in `rect`: vertically centred, aligned as
    /// `font`, clipped, with an ellipsis when it does not fit.
    pub(super) fn text(&mut self, text: &str, rect: &RECT, color: COLORREF, font: Font) {
        let area = local_rect(rect, self.origin);
        if text.is_empty() || !has_area(area) {
            return;
        }
        let key = FormatKey {
            face: face_name(font.token.face),
            size: font_px(font.token.size, self.dpi),
            weight: font.token.weight,
            align: font.align,
        };
        let Some(format) = self.engine.format(key) else {
            self.complete = false;
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.set_color(color);
        // SAFETY: as `fill`; `wide` and `area` are live locals.
        unsafe {
            self.target.DrawText(
                &wide,
                &format,
                &area,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_GDI_NATURAL,
            );
        }
    }

    /// An icon glyph (Segoe Fluent Icons, else Segoe MDL2 Assets) centred
    /// in `rect`, `size` DIPs.
    pub(super) fn glyph(&mut self, glyph: char, rect: &RECT, color: COLORREF, size: u32) {
        let token = TypeToken {
            face: TypeFace::Icons,
            size,
            line: size,
            weight: 400,
        };
        self.text(
            glyph.encode_utf8(&mut [0; 4]),
            rect,
            color,
            Font::new(token, Align::Center),
        );
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Direct2D::Common::D2D_RECT_F,
    };

    use super::{channel, clamp_radius, color_f, font_px, local_rect, px, stroke_rect};
    use crate::theme::{metrics, radius, type_scale};

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
        D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn every_channel_round_trips_through_direct2d() {
        for value in 0..=255_u32 {
            let back = (channel(value) * 255.0).round() as u32;
            assert_eq!(back, value);
        }
        // Only the low byte counts.
        assert_eq!(channel(0x1FF), 1.0);
    }

    #[test]
    fn colorref_channels_map_to_red_green_blue() {
        // COLORREF is 0x00BBGGRR.
        let color = color_f(COLORREF(0x0033_2211));
        assert_eq!(
            (color.r, color.g, color.b, color.a),
            (
                0x11 as f32 / 255.0,
                0x22 as f32 / 255.0,
                0x33 as f32 / 255.0,
                1.0
            )
        );
        let white = color_f(COLORREF(0x00FF_FFFF));
        assert_eq!((white.r, white.g, white.b), (1.0, 1.0, 1.0));
    }

    #[test]
    fn dips_scale_like_the_layout_at_every_dpi() {
        // 44-DIP target, 6-DIP button radius, 2-DIP focus ring and the
        // 14-DIP body font at 100%, 125%, 150% and 200%.
        let cases = [
            (96, 44, 6, 2, 14),
            (120, 55, 8, 3, 18),
            (144, 66, 9, 3, 21),
            (192, 88, 12, 4, 28),
        ];
        for (dpi, target, button, ring, body) in cases {
            assert_eq!(px(metrics::CHROME_TARGET, dpi), target, "dpi={dpi}");
            assert_eq!(px(radius::BUTTON, dpi), button, "dpi={dpi}");
            assert_eq!(px(metrics::FOCUS_RING, dpi), ring, "dpi={dpi}");
            assert_eq!(font_px(type_scale::BODY.size, dpi), body, "dpi={dpi}");
        }
    }

    #[test]
    fn bound_rectangles_start_at_the_target_origin() {
        let bounds = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 64,
        };
        let local = local_rect(&bounds, (10, 20));
        assert_eq!(
            (local.left, local.top, local.right, local.bottom),
            (0.0, 0.0, 100.0, 44.0)
        );
        let inner = local_rect(
            &RECT {
                left: 12,
                top: 24,
                right: 108,
                bottom: 60,
            },
            (10, 20),
        );
        assert_eq!(
            (inner.left, inner.top, inner.right, inner.bottom),
            (2.0, 4.0, 98.0, 40.0)
        );
    }

    #[test]
    fn strokes_sit_on_whole_pixels_inside_the_face() {
        let face = rect(0.0, 0.0, 40.0, 32.0);
        let one = stroke_rect(face, 1.0);
        assert_eq!(
            (one.left, one.top, one.right, one.bottom),
            (0.5, 0.5, 39.5, 31.5)
        );
        let two = stroke_rect(face, 2.0);
        assert_eq!(
            (two.left, two.top, two.right, two.bottom),
            (1.0, 1.0, 39.0, 31.0)
        );
        // A stroke wider than the face never inverts the rectangle.
        let thin = stroke_rect(rect(0.0, 0.0, 1.0, 1.0), 4.0);
        assert!(thin.right >= thin.left && thin.bottom >= thin.top);
    }

    /// Headless: a paint bound to a memory DC presents its fills with the
    /// exact palette colour inside the shapes, draws text, and an empty
    /// rectangle reports "not drawn" so the caller paints with GDI.
    #[test]
    fn a_paint_reaches_the_bound_dc_with_exact_colours() {
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetPixel,
            HGDIOBJ, ReleaseDC, SelectObject,
        };

        use super::{Align, Font, paint, release};

        // SAFETY: a memory DC with a screen-compatible bitmap, released
        // below.
        let (screen, memory, bitmap) = unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, 64, 64);
            (screen, memory, bitmap)
        };
        // SAFETY: as above.
        let previous = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
        let bounds = RECT {
            left: 8,
            top: 8,
            right: 56,
            bottom: 56,
        };
        let face = RECT {
            left: 16,
            top: 16,
            right: 48,
            bottom: 48,
        };
        let drawn = paint(memory, &bounds, 96, |canvas| {
            canvas.fill(&bounds, COLORREF(0x0033_2211));
            canvas.fill_round(&face, COLORREF(0x00EB_6325), canvas.px(radius::BUTTON));
            canvas.text(
                "Ab",
                &bounds,
                COLORREF(0x00FF_FFFF),
                Font::new(type_scale::BODY, Align::Center),
            );
        });
        let empty = paint(
            memory,
            &RECT {
                left: 4,
                top: 4,
                right: 4,
                bottom: 30,
            },
            96,
            |_| {},
        );
        // SAFETY: reads the memory DC drawn above.
        let (edge, middle) = unsafe { (GetPixel(memory, 9, 9).0, GetPixel(memory, 19, 44).0) };
        release();
        // SAFETY: releases what was made above.
        unsafe {
            SelectObject(memory, previous);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
        assert!(drawn, "Direct2D painted the memory DC");
        assert!(!empty, "an empty rectangle falls back to GDI");
        assert_eq!(edge, 0x0033_2211);
        assert_eq!(middle, 0x00EB_6325);
    }

    #[test]
    fn radii_never_exceed_half_the_face() {
        let face = rect(0.0, 0.0, 40.0, 10.0);
        assert_eq!(clamp_radius(face, 6.0), 5.0);
        assert_eq!(clamp_radius(face, 4.0), 4.0);
        assert_eq!(clamp_radius(face, -3.0), 0.0);
        assert_eq!(clamp_radius(rect(5.0, 5.0, 5.0, 9.0), 6.0), 0.0);
        // A pill: the radius is half the height.
        assert_eq!(
            clamp_radius(rect(0.0, 0.0, 100.0, 32.0), radius::pill(32) as f32),
            16.0
        );
    }
}
