//! Pure rules of the window frame (spec 4.1, 4.2 and 5.1; UI revamp phase
//! 6b, UI-39 to UI-42): which frame the shell uses, where the caption
//! buttons are and what each point of the title band does for the
//! non-client hit test. The Win32 side is `window/caption.rs`.

use crate::layout::{Dip, PixelRect};

/// The first Windows 11 build: the integrated frame needs its rounded
/// corners, its snap-layouts flyout and `DWMWA_WINDOW_CORNER_PREFERENCE`.
pub const WINDOWS_11_BUILD: u32 = 22000;
/// The first build with `DWMWA_SYSTEMBACKDROP_TYPE` (Windows 11 22H2).
pub const BACKDROP_BUILD: u32 = 22621;

/// The two frames of spec section 4.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameMode {
    /// The title band: brand, tabs and caption buttons in one 44-DIP band,
    /// the menu strip in the command bar, no system caption (spec 4.1).
    Integrated,
    /// The system caption and the native menu bar (spec 4.2).
    Classic,
}

/// The frame for the Windows `build`, the high-contrast state and the
/// saved `UseIntegratedFrame` setting. High contrast and Windows 10 always
/// keep the classic frame (spec 4.2), whatever the setting says.
pub fn frame_mode(build: u32, high_contrast: bool, setting: bool) -> FrameMode {
    if setting && !high_contrast && build >= WINDOWS_11_BUILD {
        FrameMode::Integrated
    } else {
        FrameMode::Classic
    }
}

/// Whether the integrated frame can ever be used on `build` with the
/// setting: the menu strip then replaces the native menu bar whenever high
/// contrast is off (the integrated frame implies the strip).
pub fn integrated_possible(build: u32, setting: bool) -> bool {
    frame_mode(build, false, setting) == FrameMode::Integrated
}

/// Whether the shell ever uses the Mica band (UI-44 to UI-48, revised
/// 2026-12-19, proposed: requires Task 8 approval).
///
/// Off. On Windows 11 build 26200 the Mica band did not read as one
/// surface: DWM drew its flat frame colour (slate) instead of Mica Alt in
/// the extended-frame areas painted black (behind the brand and in the drag
/// gap), the transparent DirectComposition tab strip showed white in the
/// dark theme, and the caption-button group kept its own opaque face.
/// The band therefore always uses the uniform opaque deck band (the phase
/// 6b look): no extended frame, no system backdrop request and no
/// DirectComposition strip. The Mica code stays behind this switch so that
/// it can come back once it is verified uniform in every state (light and
/// dark, active and inactive, transparency on and off).
pub const MICA_BAND_ENABLED: bool = false;

/// Whether the integrated frame asks DWM for the Mica Alt backdrop
/// (`DWMSBT_TABBEDWINDOW`, spec 5.1 technique 1): only with
/// [`MICA_BAND_ENABLED`], not below build 22621, not with transparency
/// effects off, never in high contrast.
pub fn backdrop_allowed(build: u32, high_contrast: bool, transparency: bool) -> bool {
    MICA_BAND_ENABLED && backdrop_conditions(build, high_contrast, transparency)
}

/// The system conditions of [`backdrop_allowed`], without the switch.
fn backdrop_conditions(build: u32, high_contrast: bool, transparency: bool) -> bool {
    build >= BACKDROP_BUILD && !high_contrast && transparency
}

/// How the title band is painted (UI revamp phase 6c, UI-44 to UI-48).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BandMode {
    /// The frame is extended into the band and the band is transparent:
    /// the Mica Alt backdrop shows behind the brand and the tabs. The
    /// brand, the wordmark and the caption buttons paint with alpha
    /// (Direct2D on a buffered paint); the tab strip presents through
    /// its DirectComposition swap chain.
    Mica,
    /// The phase 6b look: an opaque deck band, no extended frame.
    Opaque,
}

/// The band mode for the frame now in use, Windows "Transparency
/// effects", high contrast, the Windows `build`, a remote (RDP) session
/// and whether the tab strip has a working DirectComposition surface.
/// Mica needs all of: the integrated frame, the system backdrop
/// ([`backdrop_allowed`]: build 22621 or later, transparency on, no high
/// contrast), a local session and the composition surface. Everything
/// else keeps the opaque band. With [`MICA_BAND_ENABLED`] off the band is
/// always opaque.
pub fn band_mode(
    frame: FrameMode,
    transparency: bool,
    high_contrast: bool,
    build: u32,
    remote: bool,
    composition: bool,
) -> BandMode {
    mica_band_mode(
        MICA_BAND_ENABLED,
        frame,
        transparency,
        high_contrast,
        build,
        remote,
        composition,
    )
}

/// [`band_mode`] with the switch as a parameter.
fn mica_band_mode(
    enabled: bool,
    frame: FrameMode,
    transparency: bool,
    high_contrast: bool,
    build: u32,
    remote: bool,
    composition: bool,
) -> BandMode {
    if enabled
        && frame == FrameMode::Integrated
        && backdrop_conditions(build, high_contrast, transparency)
        && !remote
        && composition
    {
        BandMode::Mica
    } else {
        BandMode::Opaque
    }
}

/// Whether the shell makes a DirectComposition tab strip at all: only
/// with the `UseIntegratedFrame` setting on a build that can show the
/// backdrop. With the setting off (the default) or below build 22621 no
/// Direct3D, DirectComposition or extended frame call is ever made. With
/// [`MICA_BAND_ENABLED`] off the strip is never composited: it paints
/// opaque with the deck colour like the rest of the band.
pub fn wants_composition(build: u32, setting: bool) -> bool {
    MICA_BAND_ENABLED && composition_conditions(build, setting)
}

/// The conditions of [`wants_composition`], without the switch.
fn composition_conditions(build: u32, setting: bool) -> bool {
    integrated_possible(build, setting) && build >= BACKDROP_BUILD
}

/// The top margin (pixels) of `DwmExtendFrameIntoClientArea` for `mode`
/// and the band: the band's bottom edge with Mica, else none.
pub fn band_margin(mode: BandMode, band: PixelRect) -> i32 {
    match mode {
        BandMode::Mica if band.height > 0 => i32::try_from(band.bottom()).unwrap_or(0),
        _ => 0,
    }
}

/// One caption button of the title band.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

impl CaptionButton {
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    /// The Segoe Fluent Icons glyph (spec 3.10); Maximize shows Restore
    /// while the window is maximized.
    pub fn glyph(self, maximized: bool) -> char {
        match self {
            Self::Minimize => '\u{E921}',
            Self::Maximize if maximized => '\u{E923}',
            Self::Maximize => '\u{E922}',
            Self::Close => '\u{E8BB}',
        }
    }
}

/// The caption button width (spec 5.1: 46 × 44 each).
pub const CAPTION_BUTTON_WIDTH: Dip = Dip(46);
/// The resize border at the top of a restored window, inside the band
/// (spec 5.1 technique 6: the top edge still resizes).
pub const TOP_RESIZE: Dip = Dip(4);
/// The width of each top corner that resizes diagonally.
pub const TOP_CORNER: Dip = Dip(16);

/// The three caption buttons at the right end of `band`, Minimize first,
/// each 46 DIPs wide and the band's height. A band narrower than the
/// buttons gives them what is left from the right end.
pub fn caption_buttons(band: PixelRect, dpi: u32) -> [(CaptionButton, PixelRect); 3] {
    let width = CAPTION_BUTTON_WIDTH.to_pixels(dpi);
    let mut right = band.right();
    let mut out = [(CaptionButton::Close, PixelRect::default()); 3];
    for (slot, button) in out
        .iter_mut()
        .rev()
        .zip(CaptionButton::ALL.into_iter().rev())
    {
        let left = right.saturating_sub(width).max(band.x);
        *slot = (
            button,
            PixelRect {
                x: left,
                y: band.y,
                width: right - left,
                height: band.height,
            },
        );
        right = left;
    }
    out
}

/// What a client point of the shell window is for the non-client hit test
/// in the integrated frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    /// A control or the document: `HTCLIENT`.
    Client,
    /// The drag area of the band: `HTCAPTION` (drag, double-click
    /// maximize, right-click system menu, Aero Snap).
    Caption,
    Top,
    TopLeft,
    TopRight,
    /// `HTMINBUTTON`, `HTMAXBUTTON` (the snap-layouts flyout) or `HTCLOSE`.
    Button(CaptionButton),
}

/// The hit test of the client point (`x`, `y`) of a window `width` pixels
/// wide whose title band is `band` (zero height: classic frame, always
/// `Client`). `band_dpi` is the DPI the band was laid out and painted at
/// (the window DPI scaled by the interface zoom): the caption buttons are
/// sized with it, so the hit test matches what is drawn. `window_dpi` sizes
/// the top resize border, as the system's borders follow the monitor and
/// not the zoom. `maximized` windows have no top resize border. Child windows
/// (the tab strip, the wordmark) answer first; this decides only for the
/// points that reach the shell window itself.
pub fn hit_test(
    x: i32,
    y: i32,
    width: u32,
    band: PixelRect,
    band_dpi: u32,
    window_dpi: u32,
    maximized: bool,
) -> Hit {
    if band.height == 0 || x < 0 || y < 0 {
        return Hit::Client;
    }
    let (x, y) = (x as u32, y as u32);
    if !maximized && y < TOP_RESIZE.to_pixels(window_dpi) {
        let corner = TOP_CORNER.to_pixels(window_dpi);
        return if x < corner {
            Hit::TopLeft
        } else if x >= width.saturating_sub(corner) {
            Hit::TopRight
        } else {
            Hit::Top
        };
    }
    if y < band.y || y >= band.bottom() || x < band.x || x >= band.right() {
        return Hit::Client;
    }
    caption_buttons(band, band_dpi)
        .into_iter()
        .find(|(_, rect)| x >= rect.x && x < rect.right())
        .map_or(Hit::Caption, |(button, _)| Hit::Button(button))
}

/// Whether a point of the tab strip window lets the hit test through to
/// the band (`HTTRANSPARENT`): right of the last tab (the drag area) and,
/// in a restored window, in the top resize border. `tabs_extent` is the
/// tabs' total width, `y` the point's row in the strip, which starts at
/// the band's top.
pub fn tab_strip_passes_through(
    x: i32,
    y: i32,
    tabs_extent: i32,
    dpi: u32,
    maximized: bool,
) -> bool {
    x >= tabs_extent
        || x < 0
        || (!maximized && y < i32::try_from(TOP_RESIZE.to_pixels(dpi)).unwrap_or(i32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_mode_needs_the_setting_windows_11_and_no_high_contrast() {
        assert_eq!(frame_mode(22631, false, true), FrameMode::Integrated);
        assert_eq!(frame_mode(22000, false, true), FrameMode::Integrated);
        assert_eq!(frame_mode(26100, false, true), FrameMode::Integrated);
        // The setting is off by default: the classic frame, as before.
        assert_eq!(frame_mode(26100, false, false), FrameMode::Classic);
        // High contrast always gives the classic frame (spec 4.2).
        assert_eq!(frame_mode(26100, true, true), FrameMode::Classic);
        assert_eq!(frame_mode(26100, true, false), FrameMode::Classic);
        // Windows 10 and an unknown build (0) keep the classic frame.
        assert_eq!(frame_mode(19045, false, true), FrameMode::Classic);
        assert_eq!(frame_mode(21999, false, true), FrameMode::Classic);
        assert_eq!(frame_mode(0, false, true), FrameMode::Classic);
    }

    #[test]
    fn integrated_possible_ignores_high_contrast() {
        assert!(integrated_possible(22621, true));
        assert!(!integrated_possible(22621, false));
        assert!(!integrated_possible(19045, true));
    }

    #[test]
    fn backdrop_needs_22621_transparency_and_no_high_contrast() {
        assert!(backdrop_conditions(22621, false, true));
        assert!(!backdrop_conditions(22000, false, true));
        assert!(!backdrop_conditions(22621, true, true));
        assert!(!backdrop_conditions(22621, false, false));
    }

    #[test]
    fn band_mode_is_mica_only_with_every_condition() {
        let mica = |frame, transparency, hc, build, remote, composition| {
            mica_band_mode(true, frame, transparency, hc, build, remote, composition)
                == BandMode::Mica
        };
        assert!(mica(FrameMode::Integrated, true, false, 22621, false, true));
        assert!(mica(FrameMode::Integrated, true, false, 26100, false, true));
        // The classic frame never extends the frame.
        assert!(!mica(FrameMode::Classic, true, false, 26100, false, true));
        // Transparency effects off.
        assert!(!mica(
            FrameMode::Integrated,
            false,
            false,
            26100,
            false,
            true
        ));
        // High contrast.
        assert!(!mica(FrameMode::Integrated, true, true, 26100, false, true));
        // Windows 11 before 22H2 (no system backdrop) and Windows 10.
        assert!(!mica(
            FrameMode::Integrated,
            true,
            false,
            22000,
            false,
            true
        ));
        assert!(!mica(
            FrameMode::Integrated,
            true,
            false,
            19045,
            false,
            true
        ));
        // A remote session.
        assert!(!mica(FrameMode::Integrated, true, false, 26100, true, true));
        // No DirectComposition surface (creation failed or device lost).
        assert!(!mica(
            FrameMode::Integrated,
            true,
            false,
            26100,
            false,
            false
        ));
    }

    #[test]
    fn composition_is_never_made_with_the_setting_off() {
        assert!(!composition_conditions(26100, false));
        assert!(!composition_conditions(22621, false));
        assert!(!composition_conditions(19045, true));
        assert!(!composition_conditions(22000, true));
        assert!(!composition_conditions(0, true));
        assert!(composition_conditions(22621, true));
        assert!(composition_conditions(26100, true));
    }

    #[test]
    fn the_band_is_one_opaque_surface_while_mica_is_switched_off() {
        // UI-44 (proposed): the Mica band is off, so every state gets the
        // uniform opaque deck band and no composited strip or backdrop.
        for build in [19045, 22000, 22621, 26100, 26200] {
            for transparency in [false, true] {
                for remote in [false, true] {
                    assert_eq!(
                        band_mode(
                            FrameMode::Integrated,
                            transparency,
                            false,
                            build,
                            remote,
                            true
                        ),
                        BandMode::Opaque
                    );
                }
                assert!(!backdrop_allowed(build, false, transparency));
            }
            assert!(!wants_composition(build, true));
        }
    }

    #[test]
    fn the_margin_covers_the_band_only_with_mica() {
        let band = PixelRect {
            x: 0,
            y: 0,
            width: 1200,
            height: 66,
        };
        assert_eq!(band_margin(BandMode::Mica, band), 66);
        assert_eq!(band_margin(BandMode::Opaque, band), 0);
        assert_eq!(band_margin(BandMode::Mica, PixelRect::default()), 0);
    }

    #[test]
    fn maximize_shows_restore_while_maximized() {
        assert_eq!(CaptionButton::Maximize.glyph(false), '\u{E922}');
        assert_eq!(CaptionButton::Maximize.glyph(true), '\u{E923}');
        assert_eq!(CaptionButton::Minimize.glyph(true), '\u{E921}');
        assert_eq!(CaptionButton::Close.glyph(false), '\u{E8BB}');
    }

    fn band(width: u32, dpi: u32) -> PixelRect {
        PixelRect {
            x: 0,
            y: 0,
            width,
            height: Dip(44).to_pixels(dpi),
        }
    }

    #[test]
    fn caption_buttons_are_46_dips_at_the_right_end() {
        for dpi in [96, 120, 144, 168, 192] {
            let band = band(1600, dpi);
            let buttons = caption_buttons(band, dpi);
            let width = Dip(46).to_pixels(dpi);
            assert_eq!(
                buttons.map(|(button, _)| button),
                CaptionButton::ALL,
                "{dpi}"
            );
            assert_eq!(buttons[2].1.right(), 1600, "{dpi}");
            for (index, (_, rect)) in buttons.iter().enumerate() {
                assert_eq!(rect.width, width, "{dpi}");
                assert_eq!(rect.height, band.height, "{dpi}");
                assert_eq!(rect.x, 1600 - (3 - index as u32) * width, "{dpi}");
            }
        }
        // A tiny band: the buttons shrink from the left, never overflow.
        let buttons = caption_buttons(band(100, 96), 96);
        assert_eq!(buttons[0].1.x, 0);
        assert_eq!(buttons[0].1.width, 8);
        assert_eq!(buttons[2].1.right(), 100);
    }

    #[test]
    fn hit_test_maps_the_band() {
        for dpi in [96, 144, 192] {
            let band = band(1200, dpi);
            let px = |dips: u32| Dip(dips).to_pixels(dpi) as i32;
            let mid = px(22);
            // Caption buttons, right to left.
            assert_eq!(
                hit_test(1200 - px(23), mid, 1200, band, dpi, dpi, false),
                Hit::Button(CaptionButton::Close)
            );
            assert_eq!(
                hit_test(1200 - px(69), mid, 1200, band, dpi, dpi, false),
                Hit::Button(CaptionButton::Maximize)
            );
            assert_eq!(
                hit_test(1200 - px(115), mid, 1200, band, dpi, dpi, false),
                Hit::Button(CaptionButton::Minimize)
            );
            // The rest of the band drags.
            assert_eq!(
                hit_test(600, mid, 1200, band, dpi, dpi, false),
                Hit::Caption
            );
            assert_eq!(hit_test(0, mid, 1200, band, dpi, dpi, false), Hit::Caption);
            // Below the band: the client (command bar, document).
            assert_eq!(
                hit_test(600, px(44), 1200, band, dpi, dpi, false),
                Hit::Client
            );
            // The top edge resizes a restored window, corners diagonally,
            // also above the caption buttons.
            assert_eq!(hit_test(600, 0, 1200, band, dpi, dpi, false), Hit::Top);
            assert_eq!(
                hit_test(600, px(4) - 1, 1200, band, dpi, dpi, false),
                Hit::Top
            );
            assert_eq!(hit_test(2, 1, 1200, band, dpi, dpi, false), Hit::TopLeft);
            assert_eq!(
                hit_test(1199, 1, 1200, band, dpi, dpi, false),
                Hit::TopRight
            );
            assert_eq!(
                hit_test(600, px(4), 1200, band, dpi, dpi, false),
                Hit::Caption
            );
            // Maximized: no resize border; the very top pixel is a button
            // (Fitts: the screen edge closes, maximizes, minimizes).
            assert_eq!(hit_test(600, 0, 1200, band, dpi, dpi, true), Hit::Caption);
            assert_eq!(
                hit_test(1199, 0, 1200, band, dpi, dpi, true),
                Hit::Button(CaptionButton::Close)
            );
        }
    }

    #[test]
    fn the_buttons_follow_the_band_dpi_and_the_border_the_window_dpi() {
        // 96-DPI monitor, 125 % interface zoom: the band is laid out and
        // painted at 120 DPI, so each button is 58 px wide.
        let zoomed = band(1200, 120);
        let button = Dip(46).to_pixels(120) as i32;
        assert_eq!(button, 58);
        let mid = 27;
        assert_eq!(
            hit_test(1200 - button + 1, mid, 1200, zoomed, 120, 96, false),
            Hit::Button(CaptionButton::Close)
        );
        assert_eq!(
            hit_test(1200 - button - 1, mid, 1200, zoomed, 120, 96, false),
            Hit::Button(CaptionButton::Maximize)
        );
        assert_eq!(
            hit_test(1200 - 3 * button, mid, 1200, zoomed, 120, 96, false),
            Hit::Button(CaptionButton::Minimize)
        );
        assert_eq!(
            hit_test(1200 - 3 * button - 1, mid, 1200, zoomed, 120, 96, false),
            Hit::Caption
        );
        // The top border is 4 px at the 96-DPI window, not 5 at 120.
        assert_eq!(hit_test(600, 3, 1200, zoomed, 120, 96, false), Hit::Top);
        assert_eq!(hit_test(600, 4, 1200, zoomed, 120, 96, false), Hit::Caption);
        // Below 100 % zoom (80 %: 77 DPI on a 96-DPI window).
        let small = band(1200, 77);
        let button = Dip(46).to_pixels(77) as i32;
        assert_eq!(
            hit_test(1200 - button - 1, 20, 1200, small, 77, 96, false),
            Hit::Button(CaptionButton::Maximize)
        );
    }

    #[test]
    fn classic_frame_is_always_client() {
        let none = PixelRect {
            width: 1200,
            ..PixelRect::default()
        };
        assert_eq!(hit_test(5, 0, 1200, none, 96, 96, false), Hit::Client);
        assert_eq!(
            hit_test(-1, 5, 1200, band(1200, 96), 96, 96, false),
            Hit::Client
        );
    }

    #[test]
    fn the_tab_strip_passes_drag_and_resize_points_to_the_band() {
        // Two tabs 480 px wide in total.
        assert!(!tab_strip_passes_through(10, 20, 480, 96, false));
        assert!(!tab_strip_passes_through(479, 20, 480, 96, false));
        assert!(tab_strip_passes_through(480, 20, 480, 96, false));
        assert!(tab_strip_passes_through(900, 20, 480, 96, false));
        // The top resize border of a restored window.
        assert!(tab_strip_passes_through(10, 3, 480, 96, false));
        assert!(!tab_strip_passes_through(10, 4, 480, 96, false));
        assert!(tab_strip_passes_through(10, 5, 480, 144, false));
        assert!(!tab_strip_passes_through(10, 3, 480, 96, true));
        // No tabs: everything drags.
        assert!(tab_strip_passes_through(0, 20, 0, 96, false));
    }
}
