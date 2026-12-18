use marknexia_win32::layout::{
    Dip, INITIAL_CLIENT, PixelRect, ShellLayout, ShellLayoutRequest, diagnostics_card,
    initial_window_size, is_compact, meter_fill, scale_to_dpi, status_parts,
};

/// The supported scales: 100, 125, 150, 175 and 200 %.
const DPIS: [u32; 5] = [96, 120, 144, 168, 192];

fn assert_rectangles_stay_in_client_and_do_not_overlap(
    layout: ShellLayout,
    client_width: u32,
    client_height: u32,
) {
    let rectangles = [
        layout.command_bar,
        layout.tab_strip,
        layout.sidebar,
        layout.webview,
        layout.find_bar,
        layout.breadcrumb,
        layout.diagnostics,
        layout.status_bar,
    ];

    for rectangle in rectangles {
        assert!(rectangle.right() <= client_width, "{rectangle:?}");
        assert!(rectangle.bottom() <= client_height, "{rectangle:?}");
    }

    for (index, first) in rectangles.iter().enumerate() {
        for second in &rectangles[index + 1..] {
            assert!(
                first.right() <= second.x
                    || second.right() <= first.x
                    || first.bottom() <= second.y
                    || second.bottom() <= first.y,
                "{first:?} overlaps {second:?}"
            );
        }
    }
}

#[test]
fn minimum_interaction_targets_scale_from_44_dip_at_supported_dpis() {
    for (dpi, expected_pixels) in [(96, 44), (144, 66), (192, 88)] {
        let layout = ShellLayout::compute(ShellLayoutRequest::new(1600, 1200, dpi));

        assert_eq!(layout.command_bar.height, expected_pixels, "dpi={dpi}");
        assert_eq!(layout.tab_strip.height, expected_pixels, "dpi={dpi}");
        assert_eq!(Dip::INTERACTION_TARGET.to_pixels(dpi), expected_pixels);
    }
}

/// The status bar is one caption line and the meter, 28 DIPs, at every
/// scale (CHROME-16, spec 5.9, UI-14).
#[test]
fn the_status_bar_is_a_slim_28_dip_caption_line() {
    for (dpi, expected_pixels) in [(96, 28), (120, 35), (144, 42), (168, 49), (192, 56)] {
        let layout = ShellLayout::compute(ShellLayoutRequest::new(1600, 1200, dpi));
        assert_eq!(layout.status_bar.height, expected_pixels, "dpi={dpi}");
        assert_eq!(layout.status_bar.bottom(), 1200, "dpi={dpi}");
    }
}

/// The find bar is the first row of the document column (.NET
/// `SearchBarGrid`), above the diagnostics bar and the document, at
/// 100, 150 and 200 % scale.
#[test]
fn the_find_bar_opens_at_the_top_of_the_document_column_at_every_scale() {
    for dpi in [96, 144, 192] {
        let target = Dip::INTERACTION_TARGET.to_pixels(dpi);
        let layout = ShellLayout::compute(
            ShellLayoutRequest::new(1600, 1200, dpi)
                .with_sidebar_visible(true)
                .with_find_bar_visible(true)
                .with_diagnostics_visible(true),
        );
        assert_eq!(layout.find_bar.y, layout.tab_strip.bottom(), "dpi={dpi}");
        assert_eq!(layout.find_bar.x, layout.sidebar.right(), "dpi={dpi}");
        assert_eq!(layout.find_bar.right(), 1600, "dpi={dpi}");
        assert_eq!(layout.find_bar.height, target, "dpi={dpi}");
        assert_eq!(layout.diagnostics.y, layout.find_bar.bottom(), "dpi={dpi}");
        assert_eq!(layout.webview.y, layout.diagnostics.bottom(), "dpi={dpi}");
        assert_eq!(layout.webview.bottom(), layout.status_bar.y, "dpi={dpi}");
        assert_eq!(layout.sidebar.y, layout.tab_strip.bottom(), "dpi={dpi}");
        assert_eq!(layout.sidebar.bottom(), layout.status_bar.y, "dpi={dpi}");
        assert_rectangles_stay_in_client_and_do_not_overlap(layout, 1600, 1200);
    }
}

/// The breadcrumb row sits under the find bar and above the diagnostics bar
/// and the document, and is 36 DIPs high at every scale (spec 5.6, UI-15).
/// It is absent unless the active tab has a document.
#[test]
fn the_breadcrumb_row_sits_between_the_find_bar_and_the_diagnostics_bar() {
    for (dpi, expected_pixels) in [(96, 36), (120, 45), (144, 54), (168, 63), (192, 72)] {
        let layout = ShellLayout::compute(
            ShellLayoutRequest::new(1600, 1200, dpi)
                .with_sidebar_visible(true)
                .with_find_bar_visible(true)
                .with_breadcrumb_visible(true)
                .with_diagnostics_visible(true),
        );
        assert_eq!(layout.breadcrumb.height, expected_pixels, "dpi={dpi}");
        assert_eq!(layout.breadcrumb.y, layout.find_bar.bottom(), "dpi={dpi}");
        assert_eq!(layout.breadcrumb.x, layout.sidebar.right(), "dpi={dpi}");
        assert_eq!(layout.breadcrumb.right(), 1600, "dpi={dpi}");
        assert_eq!(
            layout.diagnostics.y,
            layout.breadcrumb.bottom(),
            "dpi={dpi}"
        );
        assert_eq!(layout.webview.y, layout.diagnostics.bottom(), "dpi={dpi}");
        assert_rectangles_stay_in_client_and_do_not_overlap(layout, 1600, 1200);
    }

    // Without the row the document column is as before.
    let without =
        ShellLayout::compute(ShellLayoutRequest::new(1600, 1200, 96).with_sidebar_visible(true));
    assert_eq!(without.breadcrumb.height, 0);
    let with = ShellLayout::compute(
        ShellLayoutRequest::new(1600, 1200, 96)
            .with_sidebar_visible(true)
            .with_breadcrumb_visible(true),
    );
    assert_eq!(with.webview.y, without.webview.y + 36);
    assert_eq!(with.webview.bottom(), without.webview.bottom());
}

#[test]
fn the_breadcrumb_row_gives_way_in_a_tiny_client() {
    let tiny = ShellLayout::compute(
        ShellLayoutRequest::new(500, 100, 96)
            .with_sidebar_visible(true)
            .with_breadcrumb_visible(true),
    );
    assert_rectangles_stay_in_client_and_do_not_overlap(tiny, 500, 100);
    assert!(tiny.webview.bottom() <= 100);
}

#[test]
fn visible_find_bar_scales_from_44_dip_at_supported_dpis() {
    for (dpi, expected_pixels) in [(96, 44), (144, 66), (192, 88)] {
        let layout = ShellLayout::compute(
            ShellLayoutRequest::new(1600, 1200, dpi).with_find_bar_visible(true),
        );

        assert_eq!(layout.find_bar.height, expected_pixels, "dpi={dpi}");
    }
}

#[test]
fn visible_shell_surfaces_recompute_webview_bounds_from_client_size_and_dpi() {
    let layout = ShellLayout::compute(
        ShellLayoutRequest::new(1600, 1200, 144)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
    );

    assert_eq!(layout.sidebar.width, 420);
    assert_eq!(layout.webview.x, 420);
    assert_eq!(layout.webview.y, 198);
    assert_eq!(layout.webview.width, 1180);
    assert_eq!(layout.webview.height, 960);
    assert_eq!(layout.find_bar.height, 66);
    assert_eq!(layout.find_bar.y, 132);
    assert_eq!(layout.status_bar.y, 1158);
}

#[test]
fn hiding_optional_surfaces_gives_their_space_back_to_the_webview() {
    let layout = ShellLayout::compute(ShellLayoutRequest::new(1600, 1200, 192));

    // Without the sidebar the sheet keeps an 8-DIP deck margin (UI-14).
    assert_eq!(layout.webview.x, 16);
    assert_eq!(layout.webview.y, 176);
    assert_eq!(layout.webview.width, 1584);
    assert_eq!(layout.webview.height, 968);
    assert_eq!(layout.status_bar.y, 1144);
}

#[test]
fn constrained_client_never_produces_negative_or_out_of_client_webview_bounds() {
    let layout = ShellLayout::compute(
        ShellLayoutRequest::new(120, 160, 192)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
    );

    assert_eq!(layout.webview.x, 120);
    assert_eq!(layout.webview.y, 160);
    assert_eq!(layout.webview.width, 0);
    assert_eq!(layout.webview.height, 0);
    assert!(layout.webview.right() <= 120);
    assert!(layout.webview.bottom() <= 160);
}

#[test]
fn every_surface_stays_in_client_without_overlapping_at_normal_and_tiny_sizes() {
    for request in [
        ShellLayoutRequest::new(1600, 1200, 96)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
        ShellLayoutRequest::new(120, 160, 192)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
    ] {
        let layout = ShellLayout::compute(request);
        assert_rectangles_stay_in_client_and_do_not_overlap(
            layout,
            request.client_width,
            request.client_height,
        );
    }
}

#[test]
fn zero_and_tiny_clients_degrade_to_only_the_surfaces_that_fit() {
    let zero = ShellLayout::compute(
        ShellLayoutRequest::new(0, 0, 96)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
    );
    assert_eq!(zero.command_bar, PixelRect::default());
    assert_eq!(zero.tab_strip, PixelRect::default());
    assert_eq!(zero.sidebar, PixelRect::default());
    assert_eq!(zero.webview, PixelRect::default());
    assert_eq!(zero.find_bar, PixelRect::default());
    assert_eq!(zero.status_bar, PixelRect::default());

    let tiny = ShellLayout::compute(
        ShellLayoutRequest::new(500, 100, 96)
            .with_sidebar_visible(true)
            .with_find_bar_visible(true),
    );
    assert_eq!(tiny.command_bar.height, 44);
    assert_eq!(tiny.tab_strip.height, 44);
    assert_eq!(tiny.status_bar.height, 12);
    assert_eq!(tiny.find_bar.height, 0);
    assert_eq!(
        tiny.sidebar,
        PixelRect {
            x: 0,
            y: 88,
            width: 280,
            height: 0
        }
    );
    assert_eq!(
        tiny.webview,
        PixelRect {
            x: 280,
            y: 88,
            width: 220,
            height: 0
        }
    );
    assert_rectangles_stay_in_client_and_do_not_overlap(tiny, 500, 100);
}

#[test]
fn the_initial_window_scales_its_client_area_with_dpi_and_fits_the_work_area() {
    let roomy = (u32::MAX, u32::MAX);
    for dpi in [96, 120, 144, 168, 192, 240, 288] {
        let (width, height) = initial_window_size(dpi, (16, 59), roomy);
        let client = (width - 16, height - 59);
        assert_eq!(
            client,
            (scale_to_dpi(1100, dpi), scale_to_dpi(760, dpi)),
            "dpi={dpi}"
        );
        // A DPI-scaled start is never the compact layout.
        assert!(!is_compact(client.0, dpi), "dpi={dpi}");
    }
    assert_eq!(INITIAL_CLIENT, (1100, 760));
    // MulDiv rounding: 1100 * 168 / 96 = 1925, 760 * 120 / 96 = 950.
    assert_eq!(scale_to_dpi(1100, 168), 1925);
    assert_eq!(scale_to_dpi(760, 120), 950);
    assert_eq!(scale_to_dpi(1, 144), 2);
    // Clamped to a small work area.
    assert_eq!(
        initial_window_size(192, (32, 118), (1920, 1040)),
        (1920, 1040)
    );
    assert_eq!(initial_window_size(96, (16, 59), (1000, 2000)), (1000, 819));
}

/// The sheet is the document column: right of the sidebar (or of the 8-DIP
/// deck margin), from the tab strip to the status bar. The find bar, the
/// breadcrumb row, the diagnostics row and the WebView tile it from the top
/// down, at every supported scale (UI-14).
#[test]
fn the_sheet_holds_the_rows_and_the_webview_at_every_scale() {
    for dpi in DPIS {
        for sidebar in [false, true] {
            for (find, breadcrumb, diagnostics) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (false, false, true),
                (true, true, true),
            ] {
                let layout = ShellLayout::compute(
                    ShellLayoutRequest::new(1925, 1330, dpi)
                        .with_sidebar_visible(sidebar)
                        .with_find_bar_visible(find)
                        .with_breadcrumb_visible(breadcrumb)
                        .with_diagnostics_visible(diagnostics),
                );
                let context =
                    format!("dpi={dpi} sidebar={sidebar} rows={find},{breadcrumb},{diagnostics}");
                let sheet = layout.sheet;
                let margin = if sidebar {
                    layout.sidebar.right()
                } else {
                    Dip::SHEET_MARGIN.to_pixels(dpi)
                };
                assert_eq!(sheet.x, margin, "{context}");
                assert_eq!(sheet.y, layout.tab_strip.bottom(), "{context}");
                assert_eq!(sheet.right(), 1925, "{context}");
                assert_eq!(sheet.bottom(), layout.status_bar.y, "{context}");
                // The rows and the WebView share the sheet's columns.
                for row in [
                    layout.find_bar,
                    layout.breadcrumb,
                    layout.diagnostics,
                    layout.webview,
                ] {
                    assert_eq!(row.x, sheet.x, "{context}");
                    assert_eq!(row.width, sheet.width, "{context}");
                }
                // They tile it from the top down, without gaps.
                assert_eq!(layout.find_bar.y, sheet.y, "{context}");
                assert_eq!(layout.breadcrumb.y, layout.find_bar.bottom(), "{context}");
                assert_eq!(
                    layout.diagnostics.y,
                    layout.breadcrumb.bottom(),
                    "{context}"
                );
                assert_eq!(layout.webview.y, layout.diagnostics.bottom(), "{context}");
                assert_eq!(layout.webview.bottom(), sheet.bottom(), "{context}");
                // The WebView is the sheet minus the rows above it.
                let rows = layout.sheet_rows();
                assert_eq!(rows.y, sheet.y, "{context}");
                assert_eq!(rows.bottom(), layout.webview.y, "{context}");
                assert_eq!(
                    rows.height + layout.webview.height,
                    sheet.height,
                    "{context}"
                );
                let expected_rows = u32::from(find) * Dip::INTERACTION_TARGET.to_pixels(dpi)
                    + u32::from(breadcrumb) * Dip::BREADCRUMB_HEIGHT.to_pixels(dpi)
                    + u32::from(diagnostics) * Dip::DIAGNOSTICS_HEIGHT.to_pixels(dpi);
                assert_eq!(rows.height, expected_rows, "{context}");
                assert_rectangles_stay_in_client_and_do_not_overlap(layout, 1925, 1330);
            }
        }
    }
}

/// The sheet's deck margin is 8 DIPs at every scale, and only without the
/// sidebar; with it the sheet meets the sidebar's right edge.
#[test]
fn the_sheet_margin_shows_only_without_the_sidebar() {
    for (dpi, margin) in [(96, 8), (120, 10), (144, 12), (168, 14), (192, 16)] {
        let hidden = ShellLayout::compute(ShellLayoutRequest::new(1600, 1200, dpi));
        assert_eq!(hidden.sheet.x, margin, "dpi={dpi}");
        assert_eq!(hidden.sheet.width, 1600 - margin, "dpi={dpi}");
        assert_eq!(hidden.sidebar.width, 0, "dpi={dpi}");
        let shown = ShellLayout::compute(
            ShellLayoutRequest::new(1600, 1200, dpi).with_sidebar_visible(true),
        );
        assert_eq!(shown.sheet.x, shown.sidebar.right(), "dpi={dpi}");
        assert_eq!(
            shown.sheet.x,
            Dip::SIDEBAR_WIDTH.to_pixels(dpi),
            "dpi={dpi}"
        );
    }
    // A client narrower than the margin has an empty sheet inside it.
    let narrow = ShellLayout::compute(ShellLayoutRequest::new(5, 400, 96));
    assert_eq!(narrow.sheet.x, 5);
    assert_eq!(narrow.sheet.width, 0);
}

/// The diagnostics row is 64 DIPs: a 48-DIP card with an 8-DIP margin on
/// every side, so the 44-DIP Close target fits inside the card (UI-17).
#[test]
fn the_diagnostics_card_sits_inside_its_row_at_every_scale() {
    for dpi in DPIS {
        let layout = ShellLayout::compute(
            ShellLayoutRequest::new(1600, 1200, dpi)
                .with_sidebar_visible(true)
                .with_diagnostics_visible(true),
        );
        let row = layout.diagnostics;
        assert_eq!(
            row.height,
            Dip::DIAGNOSTICS_HEIGHT.to_pixels(dpi),
            "dpi={dpi}"
        );
        let card = diagnostics_card(row, dpi);
        let margin = Dip::DIAGNOSTICS_MARGIN.to_pixels(dpi);
        assert_eq!(card.x, row.x + margin, "dpi={dpi}");
        assert_eq!(card.y, row.y + margin, "dpi={dpi}");
        assert_eq!(card.right(), row.right() - margin, "dpi={dpi}");
        assert_eq!(
            card.height,
            Dip::DIAGNOSTICS_CARD.to_pixels(dpi),
            "dpi={dpi}"
        );
        assert!(card.bottom() <= row.bottom() - margin, "dpi={dpi}");
        assert!(
            card.height >= Dip::INTERACTION_TARGET.to_pixels(dpi) + 2,
            "dpi={dpi}: the Close target and the card border fit"
        );
    }
    // A squeezed row keeps the card inside it.
    let squeezed = PixelRect {
        x: 10,
        y: 20,
        width: 30,
        height: 20,
    };
    let card = diagnostics_card(squeezed, 96);
    assert!(card.x >= squeezed.x && card.right() <= squeezed.right());
    assert!(card.y >= squeezed.y && card.bottom() <= squeezed.bottom());
}

/// The status bar: the text at the left, the 96 x 4-DIP meter, its percent
/// label 8 DIPs right of it (UI-32) and the zoom text right-aligned 12 DIPs
/// from the end, at every scale (spec 5.9).
#[test]
fn the_status_bar_places_the_text_the_meter_and_the_zoom() {
    for dpi in DPIS {
        let layout = ShellLayout::compute(ShellLayoutRequest::new(1925, 1330, dpi));
        let bar = layout.status_bar;
        let gap = Dip::STATUS_GAP.to_pixels(dpi);
        for zoom in [false, true] {
            let parts = status_parts(bar, dpi, zoom);
            let context = format!("dpi={dpi} zoom={zoom}");
            assert_eq!(parts.text.x, bar.x + gap, "{context}");
            assert_eq!(
                parts.meter.width,
                Dip::METER_WIDTH.to_pixels(dpi),
                "{context}"
            );
            assert_eq!(
                parts.meter.height,
                Dip::METER_HEIGHT.to_pixels(dpi),
                "{context}"
            );
            // Centred vertically (to the pixel).
            let above = parts.meter.y - bar.y;
            let below = bar.bottom() - parts.meter.bottom();
            assert!(above.abs_diff(below) <= 1, "{context}");
            assert!(parts.text.right() + gap <= parts.meter.x, "{context}");
            // UI-32: the percent label follows the meter on the bar's height.
            let label_gap = Dip::STATUS_LABEL_GAP.to_pixels(dpi);
            assert_eq!(
                parts.meter.right() + label_gap,
                parts.percent.x,
                "{context}"
            );
            assert_eq!(
                parts.percent.width,
                Dip::STATUS_PERCENT_WIDTH.to_pixels(dpi),
                "{context}"
            );
            assert_eq!(parts.percent.y, bar.y, "{context}");
            assert_eq!(parts.percent.height, bar.height, "{context}");
            if zoom {
                assert_eq!(
                    parts.zoom.width,
                    Dip::STATUS_ZOOM_WIDTH.to_pixels(dpi),
                    "{context}"
                );
                assert_eq!(parts.percent.right() + gap, parts.zoom.x, "{context}");
                assert_eq!(parts.zoom.right(), bar.right() - gap, "{context}");
                assert_eq!(parts.zoom.y, bar.y, "{context}");
                assert_eq!(parts.zoom.height, bar.height, "{context}");
            } else {
                assert_eq!(parts.zoom.width, 0, "{context}");
                assert_eq!(parts.percent.right(), bar.right() - gap, "{context}");
            }
            for part in [parts.text, parts.meter, parts.percent, parts.zoom] {
                assert!(part.x >= bar.x && part.right() <= bar.right(), "{context}");
                assert!(
                    part.y >= bar.y && part.bottom() <= bar.bottom(),
                    "{context}"
                );
            }
        }
    }
}

/// A narrow status bar drops the zoom text first, then the meter, so the
/// text keeps at least half of the bar.
#[test]
fn a_narrow_status_bar_gives_the_text_priority() {
    let bar = |width| PixelRect {
        x: 0,
        y: 100,
        width,
        height: 28,
    };
    // Wide: everything.
    let wide = status_parts(bar(800), 96, true);
    assert!(wide.meter.width > 0 && wide.zoom.width > 0);
    // The meter slot is 96 + 8 + 36 + 12 = 152 (with the percent label,
    // UI-32; was 108); 24 + 2 x (152 + 56) = 440 needed for both: at 400
    // only the meter fits.
    let middle = status_parts(bar(400), 96, true);
    assert!(middle.meter.width > 0);
    assert_eq!(middle.zoom.width, 0);
    // Too narrow for the meter too.
    let narrow = status_parts(bar(200), 96, true);
    assert_eq!(narrow.meter.width, 0);
    assert_eq!(narrow.zoom.width, 0);
    assert_eq!(narrow.text.width, 200 - 24);
    assert_eq!(narrow.percent.width, 0);
    for (parts, width) in [(wide, 800), (middle, 400), (narrow, 200)] {
        assert!(parts.text.width * 2 >= width - 24, "{width}");
    }
    // An empty bar has empty parts.
    let empty = status_parts(bar(0), 96, true);
    assert_eq!(empty.text.width, 0);
    assert_eq!(empty.meter.width, 0);
}

#[test]
fn the_meter_fill_follows_the_percentage() {
    assert_eq!(meter_fill(96, 0), 0);
    assert_eq!(meter_fill(96, 50), 48);
    assert_eq!(meter_fill(96, 34), 32);
    assert_eq!(meter_fill(96, 100), 96);
    assert_eq!(meter_fill(96, 255), 96);
    assert_eq!(meter_fill(0, 50), 0);
}

/// The integrated frame (spec 4.1, UI-39): a 44-DIP title band on top holds
/// the brand, the tabs and the caption buttons; the command bar is under
/// it; there is no tab row; nothing overlaps.
#[test]
fn the_integrated_frame_puts_the_tabs_in_a_44_dip_title_band() {
    for dpi in DPIS {
        let px = |dips: u32| Dip(dips).to_pixels(dpi);
        let width = 1600;
        let request = ShellLayoutRequest::new(width, 1200, dpi)
            .with_sidebar_visible(true)
            .with_breadcrumb_visible(true)
            .with_title_band(true);
        let layout = ShellLayout::compute(request);
        let classic = ShellLayout::compute(request.with_title_band(false));
        assert_eq!(layout.title_band.y, 0, "{dpi}");
        assert_eq!(layout.title_band.width, width, "{dpi}");
        assert_eq!(layout.title_band.height, px(44), "{dpi}");
        // The command bar keeps its 44-DIP row under the band.
        assert_eq!(layout.command_bar.y, px(44), "{dpi}");
        assert_eq!(layout.command_bar.height, px(44), "{dpi}");
        // The tabs fill the band between the brand and the drag area.
        assert_eq!(layout.tab_strip.y, 0, "{dpi}");
        assert_eq!(layout.tab_strip.height, px(44), "{dpi}");
        assert_eq!(layout.title_brand.width, px(136), "{dpi}");
        assert_eq!(layout.tab_strip.x, layout.title_brand.right(), "{dpi}");
        assert_eq!(
            layout.tab_strip.right(),
            width - 3 * px(46) - px(48),
            "{dpi}"
        );
        // The content starts where the classic frame's tab row ended: the
        // band replaces the system caption and the menu bar.
        assert_eq!(layout.sheet.y, classic.sheet.y, "{dpi}");
        assert_eq!(layout.sidebar, classic.sidebar, "{dpi}");
        assert_eq!(layout.webview, classic.webview, "{dpi}");
        assert_eq!(classic.title_band.height, 0, "{dpi}");
        assert_eq!(classic.title_brand.width, 0, "{dpi}");
        assert_rectangles_stay_in_client_and_do_not_overlap(layout, width, 1200);
        assert!(layout.title_band.bottom() <= layout.command_bar.y);
    }
}

/// The compact layout (< 720 DIPs) hides the wordmark: the brand keeps the
/// symbol only, and a narrow window never gives the tabs a negative width.
#[test]
fn the_compact_title_band_keeps_the_symbol_only() {
    let layout = ShellLayout::compute(ShellLayoutRequest::new(600, 700, 96).with_title_band(true));
    assert_eq!(layout.title_brand.width, 48);
    assert_eq!(layout.tab_strip.x, 48);
    assert_eq!(layout.tab_strip.width, 600 - 48 - 3 * 46 - 48);
    let tiny = ShellLayout::compute(ShellLayoutRequest::new(150, 300, 96).with_title_band(true));
    assert_eq!(tiny.tab_strip.width, 0);
    assert!(tiny.command_bar.y >= tiny.title_band.bottom());
}

/// UI revamp P8 (spec 3.9, UI-58): the find bar reveal and the sidebar show
/// and hide scale the find bar height and the sidebar width; the document
/// takes the rest, and 100 % is the resting layout.
#[test]
fn the_find_bar_and_sidebar_reveal_scale_their_size_and_the_document_follows() {
    let base = ShellLayoutRequest::new(1280, 800, 96)
        .with_sidebar_visible(true)
        .with_find_bar_visible(true);
    let rest = ShellLayout::compute(base);
    assert_eq!(ShellLayout::compute(base.with_find_bar_reveal(100)), rest);
    assert_eq!(ShellLayout::compute(base.with_sidebar_reveal(100)), rest);
    assert_eq!(rest.find_bar.height, 44);

    let half = ShellLayout::compute(base.with_find_bar_reveal(50));
    assert_eq!(half.find_bar.height, 22);
    assert_eq!(half.webview.y, rest.webview.y - 22);
    assert_eq!(half.webview.height, rest.webview.height + 22);
    let none = ShellLayout::compute(base.with_find_bar_reveal(0));
    assert_eq!(none.find_bar.height, 0);
    // Out of range is the resting layout.
    assert_eq!(ShellLayout::compute(base.with_find_bar_reveal(250)), rest);

    let sidebar = ShellLayout::compute(base.with_sidebar_reveal(50));
    assert_eq!(sidebar.sidebar.width, rest.sidebar.width / 2);
    assert_eq!(sidebar.sheet.x, sidebar.sidebar.width);
    assert_eq!(
        sidebar.sheet.x + sidebar.sheet.width,
        rest.sheet.x + rest.sheet.width
    );
    // Nearly closed: the sheet keeps the 8-DIP deck margin.
    let closing = ShellLayout::compute(base.with_sidebar_reveal(1));
    assert_eq!(closing.sheet.x, 8);
}
