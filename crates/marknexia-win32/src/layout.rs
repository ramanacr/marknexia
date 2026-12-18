//! Pure physical-pixel layout calculations for the native shell.

const BASE_DPI: u32 = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dip(pub u32);

impl Dip {
    pub const INTERACTION_TARGET: Self = Self(44);
    /// The .NET `OpenPaneLength` default.
    pub const SIDEBAR_WIDTH: Self = Self(280);
    /// The sidebar splitter's hit width, inside the sidebar's right edge:
    /// 8 DIPs, as the side-by-side divider (UI-24; was the .NET
    /// `SidebarResizeHandle` width, 6).
    pub const SPLITTER_WIDTH: Self = Self(crate::theme::metrics::SPLITTER_HIT);
    /// The .NET `WideWindow` trigger (`AdaptiveTrigger MinWindowWidth`):
    /// narrower windows use the compact layout.
    pub const COMPACT_BREAKPOINT: Self = Self(720);
    /// The .NET `CompactWindow` `OpenPaneLength`.
    pub const COMPACT_SIDEBAR_WIDTH: Self = Self(240);
    /// The status bar on the deck: one caption line (12 DIPs) and the
    /// reading-progress meter, not an interaction target (.NET has no
    /// status bar; CHROME-16; spec 5.9, UI-14).
    pub const STATUS_HEIGHT: Self = Self(28);
    /// The document header (breadcrumb path row) at the top of the sheet:
    /// 28-DIP crumbs centred in a 36-DIP row (spec 5.6, UI-15).
    pub const BREADCRUMB_HEIGHT: Self = Self(36);
    /// The deck margin left of the sheet when the sidebar is hidden, so
    /// the sheet's rounded corner still shows (spec 4.1, UI-14).
    pub const SHEET_MARGIN: Self = Self(8);
    /// The sheet's top-left corner radius (`radius::SURFACE`).
    pub const SHEET_RADIUS: Self = Self(8);
    /// The diagnostics row: an inset card ([`DIAGNOSTICS_CARD`]) with an
    /// 8-DIP sheet margin on every side (spec 5.8, UI-17).
    ///
    /// [`DIAGNOSTICS_CARD`]: Self::DIAGNOSTICS_CARD
    pub const DIAGNOSTICS_HEIGHT: Self = Self(64);
    /// The diagnostics card height: the 44-DIP Close target and a 2-DIP
    /// band above and below it inside the card's border.
    pub const DIAGNOSTICS_CARD: Self = Self(48);
    /// The margin around the diagnostics card.
    pub const DIAGNOSTICS_MARGIN: Self = Self(8);
    /// The reading-progress meter in the status bar (spec 5.9).
    pub const METER_WIDTH: Self = Self(96);
    pub const METER_HEIGHT: Self = Self(4);
    /// The node at the meter's fill end.
    pub const METER_NODE: Self = Self(6);
    /// The percent-read label right of the meter ("18%", UI-32).
    pub const STATUS_PERCENT_WIDTH: Self = Self(36);
    /// Space between the meter and its percent label.
    pub const STATUS_LABEL_GAP: Self = Self(8);
    /// The interface zoom text right of the percent label ("150%").
    pub const STATUS_ZOOM_WIDTH: Self = Self(44);
    /// Space between the status text, the meter and the zoom text, and
    /// in from each end of the bar.
    pub const STATUS_GAP: Self = Self(12);
    /// Document tab width bounds (.NET `TabWidthMode="SizeToContent"`
    /// gives tabs of about this size): a tab is at most `TAB_MAX_WIDTH`
    /// wide; with many tabs they shrink equally, below `TAB_MIN_WIDTH` too,
    /// so every tab stays reachable without scrolling.
    pub const TAB_MIN_WIDTH: Self = Self(120);
    pub const TAB_MAX_WIDTH: Self = Self(240);
    /// The title band of the integrated frame (spec 4.1, 5.1, UI-39).
    pub const TITLE_BAND_HEIGHT: Self = Self(44);
    /// The brand in the title band: 12 padding, the 20-DIP symbol, 8 gap,
    /// the 80-DIP wordmark and 16 before the tabs (spec 5.1).
    pub const TITLE_BRAND_WIDTH: Self = Self(136);
    /// The compact layout hides the wordmark: 12, the symbol, 16.
    pub const TITLE_BRAND_COMPACT_WIDTH: Self = Self(48);
    /// The drag area kept between the tabs and the caption buttons.
    pub const TITLE_DRAG_MIN: Self = Self(48);

    pub fn to_pixels(self, dpi: u32) -> u32 {
        self.0.saturating_mul(dpi).saturating_add(BASE_DPI - 1) / BASE_DPI
    }
}

/// The initial client area in DIPs (1100 × 760).
pub const INITIAL_CLIENT: (u32, u32) = (1100, 760);

/// `MulDiv(value, dpi, 96)`: DIPs to pixels, rounded to nearest.
pub fn scale_to_dpi(value: u32, dpi: u32) -> u32 {
    let scaled =
        (u64::from(value) * u64::from(dpi) + u64::from(BASE_DPI / 2)) / u64::from(BASE_DPI);
    u32::try_from(scaled).unwrap_or(u32::MAX)
}

/// The initial window size in pixels: the 1100 × 760-DIP client area at
/// `dpi`, plus the `frame` (non-client width and height from
/// `AdjustWindowRectExForDpi`), clamped to the monitor `work` area.
pub fn initial_window_size(dpi: u32, frame: (u32, u32), work: (u32, u32)) -> (u32, u32) {
    let width = scale_to_dpi(INITIAL_CLIENT.0, dpi).saturating_add(frame.0);
    let height = scale_to_dpi(INITIAL_CLIENT.1, dpi).saturating_add(frame.1);
    (width.min(work.0), height.min(work.1))
}

/// True when a client `width` in pixels at `dpi` is below the .NET
/// 720-DIP breakpoint (the `CompactWindow` visual state).
pub fn is_compact(width: u32, dpi: u32) -> bool {
    u64::from(width) * u64::from(BASE_DPI)
        < u64::from(Dip::COMPACT_BREAKPOINT.0) * u64::from(dpi.max(1))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShellLayoutRequest {
    pub client_width: u32,
    pub client_height: u32,
    pub dpi: u32,
    pub sidebar_visible: bool,
    pub find_bar_visible: bool,
    /// Sidebar width in DIPs (the persisted `SidebarWidth`).
    pub sidebar_width: Dip,
    /// The diagnostics bar is open above the document.
    pub diagnostics_visible: bool,
    /// The breadcrumb path row is shown above the document.
    pub breadcrumb_visible: bool,
    /// The integrated frame: a title band at the top holds the brand, the
    /// tabs and the caption buttons; there is no tab row (spec 4.1).
    pub title_band: bool,
    /// How far the find bar has come in, in percent (100 at rest): the
    /// find bar reveal (spec 3.9 `slow`, UI-58).
    pub find_bar_reveal: u8,
    /// How far the sidebar has come in, in percent (100 at rest): the
    /// sidebar show and hide (spec 3.9 `slow`, UI-58).
    pub sidebar_reveal: u8,
}

impl ShellLayoutRequest {
    pub const fn new(client_width: u32, client_height: u32, dpi: u32) -> Self {
        Self {
            client_width,
            client_height,
            dpi,
            sidebar_visible: false,
            find_bar_visible: false,
            sidebar_width: Dip::SIDEBAR_WIDTH,
            diagnostics_visible: false,
            breadcrumb_visible: false,
            title_band: false,
            find_bar_reveal: 100,
            sidebar_reveal: 100,
        }
    }

    /// The find bar at `percent` of its height while it is revealed.
    pub const fn with_find_bar_reveal(mut self, percent: u8) -> Self {
        self.find_bar_reveal = if percent > 100 { 100 } else { percent };
        self
    }

    /// The sidebar at `percent` of its width while it shows or hides.
    pub const fn with_sidebar_reveal(mut self, percent: u8) -> Self {
        self.sidebar_reveal = if percent > 100 { 100 } else { percent };
        self
    }

    pub const fn with_sidebar_visible(mut self, visible: bool) -> Self {
        self.sidebar_visible = visible;
        self
    }

    pub const fn with_find_bar_visible(mut self, visible: bool) -> Self {
        self.find_bar_visible = visible;
        self
    }

    pub const fn with_sidebar_width(mut self, width: Dip) -> Self {
        self.sidebar_width = width;
        self
    }

    pub const fn with_diagnostics_visible(mut self, visible: bool) -> Self {
        self.diagnostics_visible = visible;
        self
    }

    pub const fn with_breadcrumb_visible(mut self, visible: bool) -> Self {
        self.breadcrumb_visible = visible;
        self
    }

    pub const fn with_title_band(mut self, integrated: bool) -> Self {
        self.title_band = integrated;
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShellLayout {
    pub command_bar: PixelRect,
    pub tab_strip: PixelRect,
    pub sidebar: PixelRect,
    pub webview: PixelRect,
    pub find_bar: PixelRect,
    pub status_bar: PixelRect,
    /// The resize handle at the sidebar's right edge (inside `sidebar`).
    pub splitter: PixelRect,
    /// The diagnostics bar above the document; zero height when closed.
    pub diagnostics: PixelRect,
    /// The breadcrumb path row below the find bar and above the diagnostics
    /// bar; zero height when hidden.
    pub breadcrumb: PixelRect,
    /// The sheet: the document column between the tab strip and the status
    /// bar, right of the sidebar (or of the 8-DIP deck margin when the
    /// sidebar is hidden). The find bar, the breadcrumb row, the
    /// diagnostics row and the WebView tile it from the top down.
    pub sheet: PixelRect,
    /// The title band of the integrated frame (the full width, 44 DIPs);
    /// zero height in the classic frame.
    pub title_band: PixelRect,
    /// The brand (symbol and wordmark) at the band's left end; zero width
    /// in the classic frame.
    pub title_brand: PixelRect,
}

/// `length` at `percent` (at most 100), rounded to the nearest pixel.
const fn reveal(length: u32, percent: u8) -> u32 {
    let percent = if percent > 100 { 100 } else { percent as u32 };
    ((length as u64 * percent as u64 + 50) / 100) as u32
}

impl ShellLayout {
    pub fn compute(request: ShellLayoutRequest) -> Self {
        let target = Dip::INTERACTION_TARGET.to_pixels(request.dpi);
        // The integrated frame: the title band on top, the command bar
        // under it, no tab row (the tabs are in the band).
        let band_height = if request.title_band {
            request
                .client_height
                .min(Dip::TITLE_BAND_HEIGHT.to_pixels(request.dpi))
        } else {
            0
        };
        let command_height = request
            .client_height
            .saturating_sub(band_height)
            .min(target);
        let tab_height = if request.title_band {
            0
        } else {
            request
                .client_height
                .saturating_sub(command_height)
                .min(target)
        };
        let content_top = band_height
            .saturating_add(command_height)
            .saturating_add(tab_height);
        let compact = is_compact(request.client_width, request.dpi);
        let brand_width = if request.title_band {
            request.client_width.min(
                if compact {
                    Dip::TITLE_BRAND_COMPACT_WIDTH
                } else {
                    Dip::TITLE_BRAND_WIDTH
                }
                .to_pixels(request.dpi),
            )
        } else {
            0
        };
        let tab_strip = if request.title_band {
            let reserved = crate::frame::CAPTION_BUTTON_WIDTH
                .to_pixels(request.dpi)
                .saturating_mul(3)
                .saturating_add(Dip::TITLE_DRAG_MIN.to_pixels(request.dpi));
            PixelRect {
                x: brand_width,
                y: 0,
                width: request
                    .client_width
                    .saturating_sub(brand_width)
                    .saturating_sub(reserved),
                height: band_height,
            }
        } else {
            PixelRect {
                y: command_height,
                width: request.client_width,
                height: tab_height,
                ..PixelRect::default()
            }
        };

        let available_below_top = request.client_height.saturating_sub(content_top);
        let status_height = available_below_top.min(Dip::STATUS_HEIGHT.to_pixels(request.dpi));
        let remaining_above_status = available_below_top.saturating_sub(status_height);
        let content_bottom = request.client_height.saturating_sub(status_height);

        let sidebar_width = if request.sidebar_visible {
            reveal(
                request
                    .client_width
                    .min(request.sidebar_width.to_pixels(request.dpi)),
                request.sidebar_reveal,
            )
        } else {
            0
        };
        // The sheet starts at the sidebar's right edge; without the sidebar
        // an 8-DIP deck margin keeps its rounded corner visible.
        let sheet_x = if request.sidebar_visible {
            // While the sidebar slides in or out, the sheet keeps at least
            // the deck margin.
            sidebar_width.max(
                request
                    .client_width
                    .min(Dip::SHEET_MARGIN.to_pixels(request.dpi)),
            )
        } else {
            request
                .client_width
                .min(Dip::SHEET_MARGIN.to_pixels(request.dpi))
        };
        let content_width = request.client_width.saturating_sub(sheet_x);
        let content_height = content_bottom.saturating_sub(content_top);
        let splitter_width = sidebar_width.min(Dip::SPLITTER_WIDTH.to_pixels(request.dpi));
        // The find bar is the first row of the document column (.NET
        // `SearchBarGrid`, row 0 above the document), then the breadcrumb
        // path row, then the diagnostics bar (.NET `DiagnosticInfoBar`),
        // then the document.
        let find_height = if request.find_bar_visible {
            reveal(remaining_above_status.min(target), request.find_bar_reveal)
        } else {
            0
        };
        let breadcrumb_top = content_top.saturating_add(find_height);
        let breadcrumb_height = if request.breadcrumb_visible {
            content_height
                .saturating_sub(find_height)
                .min(Dip::BREADCRUMB_HEIGHT.to_pixels(request.dpi))
        } else {
            0
        };
        let diagnostics_top = breadcrumb_top.saturating_add(breadcrumb_height);
        let diagnostics_height = if request.diagnostics_visible {
            content_height
                .saturating_sub(find_height)
                .saturating_sub(breadcrumb_height)
                .min(Dip::DIAGNOSTICS_HEIGHT.to_pixels(request.dpi))
        } else {
            0
        };
        let document_top = diagnostics_top.saturating_add(diagnostics_height);
        let document_height = content_height
            .saturating_sub(find_height)
            .saturating_sub(breadcrumb_height)
            .saturating_sub(diagnostics_height);

        Self {
            command_bar: PixelRect {
                y: band_height,
                width: request.client_width,
                height: command_height,
                ..PixelRect::default()
            },
            tab_strip,
            sidebar: PixelRect {
                y: content_top,
                width: sidebar_width,
                height: content_height,
                ..PixelRect::default()
            },
            webview: PixelRect {
                x: sheet_x,
                y: document_top,
                width: content_width,
                height: document_height,
            },
            find_bar: PixelRect {
                x: sheet_x,
                y: content_top,
                width: content_width,
                height: find_height,
            },
            status_bar: PixelRect {
                y: request.client_height.saturating_sub(status_height),
                width: request.client_width,
                height: status_height,
                ..PixelRect::default()
            },
            splitter: PixelRect {
                x: sidebar_width.saturating_sub(splitter_width),
                y: content_top,
                width: splitter_width,
                height: content_height,
            },
            diagnostics: PixelRect {
                x: sheet_x,
                y: diagnostics_top,
                width: content_width,
                height: diagnostics_height,
            },
            breadcrumb: PixelRect {
                x: sheet_x,
                y: breadcrumb_top,
                width: content_width,
                height: breadcrumb_height,
            },
            sheet: PixelRect {
                x: sheet_x,
                y: content_top,
                width: content_width,
                height: content_height,
            },
            title_band: PixelRect {
                width: if request.title_band {
                    request.client_width
                } else {
                    0
                },
                height: band_height,
                ..PixelRect::default()
            },
            title_brand: PixelRect {
                width: brand_width,
                height: band_height,
                ..PixelRect::default()
            },
        }
    }

    /// The rows above the WebView inside the sheet (find bar, breadcrumb
    /// and diagnostics rows): from the sheet top to the WebView top. Zero
    /// height when none is shown.
    pub fn sheet_rows(&self) -> PixelRect {
        PixelRect {
            height: self.webview.y.saturating_sub(self.sheet.y),
            ..self.sheet
        }
    }
}

/// The diagnostics card inside the diagnostics row: an 8-DIP margin on
/// every side, at most [`Dip::DIAGNOSTICS_CARD`] high (spec 5.8). Smaller
/// rows (a tiny client) shrink the margin first, then the card.
pub fn diagnostics_card(row: PixelRect, dpi: u32) -> PixelRect {
    let margin = Dip::DIAGNOSTICS_MARGIN
        .to_pixels(dpi)
        .min(row.width / 4)
        .min(
            row.height
                .saturating_sub(Dip::DIAGNOSTICS_CARD.to_pixels(dpi))
                / 2,
        );
    PixelRect {
        x: row.x.saturating_add(margin),
        y: row.y.saturating_add(margin),
        width: row.width.saturating_sub(margin.saturating_mul(2)),
        height: row
            .height
            .saturating_sub(margin.saturating_mul(2))
            .min(Dip::DIAGNOSTICS_CARD.to_pixels(dpi)),
    }
}

/// The parts of the status bar (spec 5.9, UI-32): the status text at the
/// left, then, right-aligned, the reading-progress meter, its percent label
/// and the interface zoom text. Every part is inside `bar` and none
/// overlaps another.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StatusParts {
    /// The status text control (1005).
    pub text: PixelRect,
    /// The meter track, [`Dip::METER_HEIGHT`] high and centred; zero width
    /// when the bar is too narrow for it.
    pub meter: PixelRect,
    /// The percent-read label box, 8 DIPs right of the meter, the bar's
    /// height; zero width with the meter.
    pub percent: PixelRect,
    /// The zoom text box; zero width when the zoom is 100 % or the bar is
    /// too narrow.
    pub zoom: PixelRect,
}

/// Lays out `bar`: 12 DIPs in from each end, 12 between the parts. The
/// meter and the zoom text give way (zoom first) when the text would get
/// less than half of the bar.
pub fn status_parts(bar: PixelRect, dpi: u32, zoom_shown: bool) -> StatusParts {
    let gap = Dip::STATUS_GAP.to_pixels(dpi);
    let inset = gap.min(bar.width / 2);
    let inner_x = bar.x.saturating_add(inset);
    let inner_width = bar.width.saturating_sub(inset.saturating_mul(2));
    let label_gap = Dip::STATUS_LABEL_GAP.to_pixels(dpi);
    let percent_width = Dip::STATUS_PERCENT_WIDTH.to_pixels(dpi);
    let meter_slot = Dip::METER_WIDTH
        .to_pixels(dpi)
        .saturating_add(label_gap)
        .saturating_add(percent_width)
        .saturating_add(gap);
    let zoom_slot = Dip::STATUS_ZOOM_WIDTH.to_pixels(dpi).saturating_add(gap);
    let fits = |reserved: u32| reserved <= inner_width / 2;
    let (show_meter, show_zoom) = if zoom_shown && fits(meter_slot + zoom_slot) {
        (true, true)
    } else {
        (fits(meter_slot), false)
    };
    let reserved = u32::from(show_meter) * meter_slot + u32::from(show_zoom) * zoom_slot;
    let right = inner_x.saturating_add(inner_width);
    let zoom = if show_zoom {
        let width = Dip::STATUS_ZOOM_WIDTH.to_pixels(dpi);
        PixelRect {
            x: right.saturating_sub(width),
            y: bar.y,
            width,
            height: bar.height,
        }
    } else {
        PixelRect {
            x: right,
            y: bar.y,
            ..PixelRect::default()
        }
    };
    let (meter, percent) = if show_meter {
        let width = Dip::METER_WIDTH.to_pixels(dpi);
        let height = Dip::METER_HEIGHT.to_pixels(dpi).min(bar.height);
        let end = if show_zoom {
            zoom.x.saturating_sub(gap)
        } else {
            right
        };
        let percent = PixelRect {
            x: end.saturating_sub(percent_width),
            y: bar.y,
            width: percent_width,
            height: bar.height,
        };
        let meter = PixelRect {
            x: percent.x.saturating_sub(label_gap).saturating_sub(width),
            y: bar.y + bar.height.saturating_sub(height) / 2,
            width,
            height,
        };
        (meter, percent)
    } else {
        let none = PixelRect {
            x: right,
            y: bar.y,
            ..PixelRect::default()
        };
        (none, none)
    };
    StatusParts {
        text: PixelRect {
            x: inner_x,
            y: bar.y,
            width: inner_width.saturating_sub(reserved),
            height: bar.height,
        },
        meter,
        percent,
        zoom,
    }
}

/// The filled length of a `track`-pixel meter at `percent` (0 to 100,
/// larger values count as 100), rounded down.
pub fn meter_fill(track: u32, percent: u8) -> u32 {
    let percent = u32::from(percent.min(100));
    u32::try_from(u64::from(track) * u64::from(percent) / 100).unwrap_or(track)
}
