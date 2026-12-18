//! Geometry and colour helpers of the document tab pills (UI revamp
//! "Thread", phase P2, spec section 5.2; `compat/decisions/ui-revamp.md`
//! UI-10). Pure functions in pixels, unit tested; `window::paint_tabs`
//! draws with them, and the native gates sample the strip at the points
//! these functions keep clear.
//!
//! A tab slot (`accessibility::tab_slot`, the full strip height) holds a
//! pill 32 DIPs high, 2 DIPs inside each slot edge (so pills are 4 DIPs
//! apart) and 4 DIPs above the strip bottom. The selected pill carries the
//! thread: a 2-DIP line from 12 DIPs inside the pill to 12 DIPs before its
//! end, centred 3 DIPs above the pill bottom, with a 5-DIP node at each
//! end.

use windows::Win32::Foundation::{COLORREF, RECT};

use crate::layout::Dip;

fn px(value: u32, dpi: u32) -> i32 {
    i32::try_from(Dip(value).to_pixels(dpi)).unwrap_or(i32::MAX)
}

/// Pill height in DIPs.
pub(super) const PILL_HEIGHT: u32 = 32;
/// Space between the pill bottom and the strip bottom, in DIPs.
pub(super) const PILL_BOTTOM_GAP: u32 = 4;
/// Space between a pill and its slot edge, in DIPs.
pub(super) const PILL_SIDE_GAP: u32 = 2;
/// Thread inset from each pill end, in DIPs.
pub(super) const THREAD_INSET: u32 = 12;
/// Thread centre above the pill bottom, in DIPs.
pub(super) const THREAD_RISE: u32 = 3;
/// Thread line thickness and node diameter, in DIPs.
pub(super) const THREAD_WIDTH: u32 = 2;
pub(super) const THREAD_NODE: u32 = 5;

/// The pill of a tab `slot` at `dpi`.
#[must_use]
pub(super) fn pill(slot: &RECT, dpi: u32) -> RECT {
    let bottom = (slot.bottom - px(PILL_BOTTOM_GAP, dpi)).max(slot.top);
    RECT {
        left: slot.left + px(PILL_SIDE_GAP, dpi),
        top: (bottom - px(PILL_HEIGHT, dpi)).max(slot.top),
        right: slot.right - px(PILL_SIDE_GAP, dpi),
        bottom,
    }
}

/// The 32-DIP square face of the "Open file in new tab" button (D-4,
/// UI-56) in its `slot` (the 44-DIP target after the last tab): centred
/// across the slot, on the pills' rows.
#[must_use]
pub(super) fn new_tab_face(slot: &RECT, dpi: u32) -> RECT {
    let row = pill(slot, dpi);
    let size = px(PILL_HEIGHT, dpi).min(slot.right - slot.left).max(0);
    let left = slot.left + (slot.right - slot.left - size) / 2;
    RECT {
        left,
        top: row.top,
        right: left + size,
        bottom: row.top + size.min(row.bottom - row.top),
    }
}

/// The horizontal span (left, right) of the thread in `pill`.
#[must_use]
pub(super) fn thread_span(pill: &RECT, dpi: u32) -> (i32, i32) {
    let inset = px(THREAD_INSET, dpi);
    let left = pill.left + inset;
    (left, (pill.right - inset).max(left))
}

/// The thread line of span `(left, right)` in `pill`: a rectangle
/// `THREAD_WIDTH` DIPs high around the thread centre row.
#[must_use]
pub(super) fn thread_line(pill: &RECT, span: (i32, i32), dpi: u32) -> RECT {
    let centre = pill.bottom - px(THREAD_RISE, dpi);
    let width = px(THREAD_WIDTH, dpi).max(1);
    let top = centre - width / 2;
    RECT {
        left: span.0,
        top,
        right: span.1,
        bottom: top + width,
    }
}

/// The square of the node centred at `x` on the thread `line`.
#[must_use]
pub(super) fn thread_node(line: &RECT, x: i32, dpi: u32) -> RECT {
    let size = px(THREAD_NODE, dpi).max(2);
    let centre = (line.top + line.bottom) / 2;
    let top = centre - size / 2;
    let left = x - size / 2;
    RECT {
        left,
        top,
        right: left + size,
        bottom: top + size,
    }
}

/// `from` blended toward `to` by `amount` (0 to 1), per channel.
#[must_use]
pub(super) fn mix(from: COLORREF, to: COLORREF, amount: f32) -> COLORREF {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let a = ((from.0 >> shift) & 0xff) as f32;
        let b = ((to.0 >> shift) & 0xff) as f32;
        ((a + (b - a) * amount).round() as u32).min(255) << shift
    };
    COLORREF(channel(0) | channel(8) | channel(16))
}

/// The span the thread shows `progress` (0 to 1) of the way from `from`
/// to `to` (the slide between tabs).
#[must_use]
pub(super) fn slide(from: (i32, i32), to: (i32, i32), progress: f32) -> (i32, i32) {
    let at = |a: i32, b: i32| super::anim::lerp(a as f32, b as f32, progress).round() as i32;
    (at(from.0, to.0), at(from.1, to.1))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{COLORREF, RECT};

    use super::{mix, new_tab_face, pill, slide, thread_line, thread_node, thread_span};

    #[test]
    fn the_new_tab_face_is_a_centred_square_on_the_pill_rows() {
        for dpi in [96, 120, 144, 168, 192] {
            let strip = ceil(44, dpi);
            let slot = RECT {
                left: 500,
                top: 0,
                right: 500 + ceil(44, dpi),
                bottom: strip,
            };
            let face = new_tab_face(&slot, dpi);
            let row = pill(&slot, dpi);
            assert_eq!(face.right - face.left, ceil(32, dpi), "{dpi}");
            assert_eq!(face.bottom - face.top, ceil(32, dpi), "{dpi}");
            assert_eq!((face.top, face.bottom), (row.top, row.bottom), "{dpi}");
            let left_gap = face.left - slot.left;
            let right_gap = slot.right - face.right;
            assert!((left_gap - right_gap).abs() <= 1, "{dpi}");
        }
    }

    fn ceil(value: i32, dpi: u32) -> i32 {
        (value * dpi as i32 + 95) / 96
    }

    #[test]
    fn pills_sit_on_the_strip_bottom_at_every_dpi() {
        for dpi in [96, 120, 144, 168, 192] {
            let strip = ceil(44, dpi);
            let slot = RECT {
                left: 0,
                top: 0,
                right: ceil(200, dpi),
                bottom: strip,
            };
            let pill = pill(&slot, dpi);
            assert_eq!(pill.bottom, strip - ceil(4, dpi), "dpi={dpi}");
            assert_eq!(pill.bottom - pill.top, ceil(32, dpi), "dpi={dpi}");
            assert_eq!(pill.left, ceil(2, dpi));
            assert_eq!(pill.right, slot.right - ceil(2, dpi));
            // The native gates sample the fill 8 DIPs inside the slot's
            // right edge, 20 DIPs above the strip bottom: inside the pill.
            let y = strip - ceil(20, dpi);
            let x = slot.right - ceil(8, dpi);
            assert!(
                y > pill.top && y < pill.bottom && x < pill.right,
                "dpi={dpi}"
            );
            // The thread row the high-contrast gate reads lies on the line.
            let span = thread_span(&pill, dpi);
            let line = thread_line(&pill, span, dpi);
            let row = strip - ceil(4, dpi) - ceil(3, dpi);
            assert!(line.top <= row && row < line.bottom, "dpi={dpi}");
            assert_eq!(
                span,
                (pill.left + ceil(12, dpi), pill.right - ceil(12, dpi))
            );
            // The sample point is clear of the thread and its nodes.
            let node = thread_node(&line, span.1, dpi);
            assert!(node.right <= x, "dpi={dpi}");
            assert!(node.top >= pill.top && node.bottom <= pill.bottom);
        }
    }

    #[test]
    fn a_short_slot_never_turns_the_pill_inside_out() {
        let slot = RECT {
            left: 10,
            top: 0,
            right: 20,
            bottom: 10,
        };
        let pill = pill(&slot, 96);
        assert!(pill.top >= slot.top && pill.top <= pill.bottom);
        let span = thread_span(&pill, 96);
        assert!(span.0 <= span.1);
    }

    #[test]
    fn colours_blend_per_channel_and_spans_slide() {
        let black = COLORREF(0);
        let white = COLORREF(0x00FF_FFFF);
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert_eq!(mix(black, white, 0.5), COLORREF(0x0080_8080));
        assert_eq!(
            mix(COLORREF(0x0000_00FF), COLORREF(0x00FF_0000), 2.0).0,
            0x00FF_0000
        );
        assert_eq!(slide((0, 100), (200, 400), 0.0), (0, 100));
        assert_eq!(slide((0, 100), (200, 400), 1.0), (200, 400));
        assert_eq!(slide((0, 100), (200, 400), 0.5), (100, 250));
    }
}
