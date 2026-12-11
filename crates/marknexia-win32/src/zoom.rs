//! Interface zoom (Rust edition only): the scale of the app chrome (toolbar,
//! sidebar, tabs, status bar, breadcrumbs, find bar and dialog fonts). It is
//! separate from the document text size of the Reading preferences.
//!
//! The chrome lays itself out in DIPs at a DPI. The interface zoom changes
//! that DPI: the chrome DPI is the window's DPI scaled by the zoom, so the
//! two compose. A 150 percent monitor with a 125 percent zoom lays the chrome
//! out at 187.5 percent (180 DPI); a move to another monitor changes the
//! window DPI (`WM_DPICHANGED`) and the zoom stays. Decision record:
//! `compat/decisions/library-and-interface-zoom.md`.
//!
//! The zoom is one process-wide value, read with an atomic load, so the tab
//! strip, the UI Automation providers and the dialog templates can scale
//! without borrowing the shell state.

use std::sync::atomic::{AtomicU32, Ordering};

pub use marknexia_files::shell_store::{DEFAULT_ZOOM, ZOOM_STEPS, snap_zoom, zoom_in, zoom_out};

static PERCENT: AtomicU32 = AtomicU32::new(DEFAULT_ZOOM);

/// The interface zoom in percent: one of [`ZOOM_STEPS`].
#[must_use]
pub fn percent() -> u32 {
    PERCENT.load(Ordering::Relaxed)
}

/// Sets the zoom; the value snaps to the nearest step. Returns the value in
/// use.
pub fn set_percent(percent: u32) -> u32 {
    let step = snap_zoom(i64::from(percent));
    PERCENT.store(step, Ordering::Relaxed);
    step
}

/// `window_dpi` scaled by `percent`, rounded to the nearest DPI.
#[must_use]
pub fn scaled_dpi(window_dpi: u32, percent: u32) -> u32 {
    let scaled = (u64::from(window_dpi) * u64::from(percent) + 50) / 100;
    u32::try_from(scaled).unwrap_or(u32::MAX).max(1)
}

/// The DPI the chrome lays out at: the window's DPI at the current zoom.
#[must_use]
pub fn chrome_dpi(window_dpi: u32) -> u32 {
    scaled_dpi(window_dpi, percent())
}

/// The dialog font size in points for `percent`: 9 points at 100 percent
/// (Segoe UI, the system dialog size). Dialog units follow the font, so the
/// whole dialog scales with it.
#[must_use]
pub fn dialog_point_size_for(percent: u32) -> u16 {
    let points = (9 * percent + 50) / 100;
    u16::try_from(points.clamp(8, 16)).unwrap_or(9)
}

/// [`dialog_point_size_for`] at the current zoom.
#[must_use]
pub fn dialog_point_size() -> u16 {
    dialog_point_size_for(percent())
}

/// The menu text of a zoom step: "125%".
#[must_use]
pub fn label(percent: u32) -> String {
    format!("{percent}%")
}
