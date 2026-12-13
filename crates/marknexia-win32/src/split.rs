//! Side-by-side reading (Rust edition only, SBS-1 to SBS-9 in
//! `compat/decisions/side-by-side-reading.md`): the pure parts. Pane
//! geometry, divider clamping and keys, the F6 order across the panes, and
//! the echo guard of synchronized scrolling. HWND and WebView2 work stays
//! in `window::split`.

use std::time::{Duration, Instant};

use marknexia_core::reading_state::{SPLIT_RATIO_DEFAULT, clamp_split_ratio};

use crate::layout::{Dip, PixelRect};

/// The tab id of the right pane's document in the WebView session. Tab
/// strip ids count up from 1 and never reach it; it stays below 2^53, so
/// the page bridge (JavaScript numbers) carries it exactly.
pub const PANE_TAB_ID: u64 = 1 << 52;

/// The narrowest a pane gets while the document area is wide enough for
/// two of them; a narrower area is shared equally.
pub const MIN_PANE_WIDTH: Dip = Dip(240);
/// The divider between the panes: the 8-DIP deck gutter between the two
/// sheets is its hit area (spec 5.10), and a keyboard stop.
pub const DIVIDER_WIDTH: Dip = Dip(8);
/// The pane band: the thread (2 DIPs) along the top of the pane the reader
/// works in; the other pane shows its sheet there (spec 5.10, UI-18).
pub const PANE_BAND: Dip = Dip(2);
/// Left and Right on the divider: 2 percent of the width; with Ctrl, 10.
pub const KEY_STEP: u16 = 20;
pub const LARGE_KEY_STEP: u16 = 100;
/// How long the pane that synchronized scrolling just moved ignores its
/// own scroll reports, so the panes never drive each other in a loop.
pub const SYNC_ECHO_WINDOW: Duration = Duration::from_millis(400);

const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_RIGHT: u16 = 0x27;

/// One of the two document panes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pane {
    Left,
    Right,
}

impl Pane {
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// The accessible name of the pane window.
    #[must_use]
    pub fn accessible_name(self) -> &'static str {
        match self {
            Self::Left => "Left document",
            Self::Right => "Right document",
        }
    }
}

/// The two panes and the divider inside the document area, in the same
/// coordinates as the area.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SplitRects {
    pub left: PixelRect,
    pub divider: PixelRect,
    pub right: PixelRect,
}

/// The narrowest pane at `dpi` for an area `usable` pixels wide (without
/// the divider): [`MIN_PANE_WIDTH`], or half of `usable` when two minimum
/// panes do not fit.
fn min_pane(usable: u32, dpi: u32) -> u32 {
    MIN_PANE_WIDTH.to_pixels(dpi).min(usable / 2)
}

/// Lays out `area` for a left pane of `ratio` thousandths. The ratio is
/// clamped first ([`clamp_split_ratio`]), then each pane is kept at least
/// [`MIN_PANE_WIDTH`] wide when the area allows it.
#[must_use]
pub fn split_rects(area: PixelRect, ratio: u16, dpi: u32) -> SplitRects {
    let divider = DIVIDER_WIDTH.to_pixels(dpi).min(area.width);
    let usable = area.width - divider;
    let minimum = min_pane(usable, dpi);
    let wanted = u64::from(usable) * u64::from(clamp_split_ratio(ratio)) / 1000;
    let left = u32::try_from(wanted)
        .unwrap_or(u32::MAX)
        .clamp(minimum, usable - minimum);
    let right = usable - left;
    SplitRects {
        left: PixelRect {
            width: left,
            ..area
        },
        divider: PixelRect {
            x: area.x + left,
            width: divider,
            ..area
        },
        right: PixelRect {
            x: area.x + left + divider,
            width: right,
            ..area
        },
    }
}

/// The ratio for the divider's centre at `x`, a position inside an area
/// `width` pixels wide (pointer drags). Clamped like a stored ratio.
#[must_use]
pub fn ratio_from_pointer(x: i32, width: u32, dpi: u32) -> u16 {
    let divider = DIVIDER_WIDTH.to_pixels(dpi).min(width);
    let usable = width - divider;
    if usable == 0 {
        return SPLIT_RATIO_DEFAULT;
    }
    let left = i64::from(x) - i64::from(divider / 2);
    let left = u64::try_from(left.max(0))
        .unwrap_or(0)
        .min(u64::from(usable));
    let ratio = (left * 1000 + u64::from(usable) / 2) / u64::from(usable);
    clamp_split_ratio(u16::try_from(ratio).unwrap_or(u16::MAX))
}

/// A divider key: Left and Right move it (Ctrl for larger steps), Home
/// and End to the narrowest and widest left pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DividerKey {
    Narrower(u16),
    Wider(u16),
    Narrowest,
    Widest,
}

#[must_use]
pub fn divider_key(virtual_key: u16, ctrl: bool, shift: bool, alt: bool) -> Option<DividerKey> {
    if shift || alt {
        return None;
    }
    let step = if ctrl { LARGE_KEY_STEP } else { KEY_STEP };
    match virtual_key {
        VK_LEFT => Some(DividerKey::Narrower(step)),
        VK_RIGHT => Some(DividerKey::Wider(step)),
        VK_HOME if !ctrl => Some(DividerKey::Narrowest),
        VK_END if !ctrl => Some(DividerKey::Widest),
        _ => None,
    }
}

/// The ratio after `key`, clamped.
#[must_use]
pub fn apply_divider_key(ratio: u16, key: DividerKey) -> u16 {
    clamp_split_ratio(match key {
        DividerKey::Narrower(step) => ratio.saturating_sub(step),
        DividerKey::Wider(step) => ratio.saturating_add(step),
        DividerKey::Narrowest => 0,
        DividerKey::Widest => u16::MAX,
    })
}

/// The divider's accessible value: the left pane's share of the width.
#[must_use]
pub fn divider_value(ratio: u16) -> String {
    let percent = (u32::from(clamp_split_ratio(ratio)) + 5) / 10;
    format!("Left document {percent} percent of the width")
}

/// F6 inside the document surface: with the window split and the focus in
/// the left pane, F6 moves to the right pane instead of leaving the
/// documents. Otherwise the shell's surface order continues.
#[must_use]
pub fn f6_moves_to_right_pane(split: bool, in_document: bool, focused: Pane) -> bool {
    split && in_document && focused == Pane::Left
}

/// Synchronized scrolling without feedback: when one pane scrolls, the
/// other is moved, and that other pane's own scroll reports are ignored
/// for [`SYNC_ECHO_WINDOW`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SyncGuard {
    quiet: Option<(Pane, Instant)>,
}

impl SyncGuard {
    /// `from` reported a scroll at `now`. Returns true when it should be
    /// mirrored into the other pane (and then quiets that pane).
    pub fn mirror(&mut self, from: Pane, now: Instant) -> bool {
        if let Some((quiet, until)) = self.quiet {
            if now < until && quiet == from {
                return false;
            }
            if now >= until {
                self.quiet = None;
            }
        }
        self.quiet = Some((from.other(), now + SYNC_ECHO_WINDOW));
        true
    }

    /// Forgets the quiet pane (synchronization turned off or on).
    pub fn reset(&mut self) {
        self.quiet = None;
    }
}
