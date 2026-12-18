//! Side-by-side reading: pane geometry, divider clamping and keys, the F6
//! order across the panes and the synchronized-scrolling echo guard.

use std::time::{Duration, Instant};

use marknexia_core::reading_state::{SPLIT_RATIO_DEFAULT, SPLIT_RATIO_MAX, SPLIT_RATIO_MIN};
use marknexia_win32::{
    layout::{Dip, PixelRect},
    split::{
        DIVIDER_WIDTH, DividerKey, KEY_STEP, LARGE_KEY_STEP, MIN_PANE_WIDTH, PANE_TAB_ID, Pane,
        SYNC_ECHO_WINDOW, SyncGuard, apply_divider_key, divider_key, divider_value,
        f6_moves_to_right_pane, ratio_from_pointer, split_rects,
    },
};

fn area(x: u32, width: u32) -> PixelRect {
    PixelRect {
        x,
        y: 88,
        width,
        height: 600,
    }
}

/// The panes and the divider tile the area exactly, at every DPI.
#[test]
fn panes_and_divider_tile_the_document_area() {
    for dpi in [96, 120, 144, 192, 288] {
        for width in [0, 1, 7, 100, 479, 800, 1_000, 2_560, 7_680] {
            for ratio in [0, SPLIT_RATIO_MIN, 333, SPLIT_RATIO_DEFAULT, 777, u16::MAX] {
                let area = area(280, width);
                let rects = split_rects(area, ratio, dpi);
                assert_eq!(rects.left.x, area.x);
                assert_eq!(rects.divider.x, rects.left.right());
                assert_eq!(rects.right.x, rects.divider.right());
                assert_eq!(rects.right.right(), area.right(), "{dpi} {width} {ratio}");
                for rect in [rects.left, rects.divider, rects.right] {
                    assert_eq!((rect.y, rect.height), (area.y, area.height));
                }
            }
        }
    }
}

#[test]
fn equal_panes_by_default() {
    let rects = split_rects(area(0, 1_008), SPLIT_RATIO_DEFAULT, 96);
    assert_eq!(rects.divider.width, DIVIDER_WIDTH.0);
    assert_eq!(rects.left.width, 500);
    assert_eq!(rects.right.width, 500);
}

/// A pane never gets narrower than the minimum while two fit; a narrower
/// area is shared equally rather than starving one pane.
#[test]
fn panes_keep_their_minimum_width() {
    for dpi in [96, 144, 192] {
        let minimum = MIN_PANE_WIDTH.to_pixels(dpi);
        let wide = area(0, minimum * 3 + DIVIDER_WIDTH.to_pixels(dpi));
        for ratio in [0, SPLIT_RATIO_MIN, SPLIT_RATIO_MAX, u16::MAX] {
            let rects = split_rects(wide, ratio, dpi);
            assert!(rects.left.width >= minimum, "{dpi} {ratio}");
            assert!(rects.right.width >= minimum, "{dpi} {ratio}");
        }
        let narrow = area(0, minimum + DIVIDER_WIDTH.to_pixels(dpi));
        let rects = split_rects(narrow, SPLIT_RATIO_MAX, dpi);
        assert!(rects.left.width.abs_diff(rects.right.width) <= 1);
    }
}

#[test]
fn the_stored_ratio_bounds_apply_to_the_layout() {
    let wide = area(0, 10_008);
    assert_eq!(split_rects(wide, 0, 96).left.width, 2_000);
    assert_eq!(split_rects(wide, u16::MAX, 96).left.width, 8_000);
}

#[test]
fn pointer_positions_map_to_clamped_ratios() {
    // The divider's centre at the middle of a 1 008-pixel area.
    assert_eq!(ratio_from_pointer(504, 1_008, 96), 500);
    assert_eq!(ratio_from_pointer(-50, 1_008, 96), SPLIT_RATIO_MIN);
    assert_eq!(ratio_from_pointer(0, 1_008, 96), SPLIT_RATIO_MIN);
    assert_eq!(ratio_from_pointer(5_000, 1_008, 96), SPLIT_RATIO_MAX);
    assert_eq!(ratio_from_pointer(10, 0, 96), SPLIT_RATIO_DEFAULT);
    assert_eq!(ratio_from_pointer(10, 4, 96), SPLIT_RATIO_DEFAULT);
    // Round trip: the ratio of a drag lays out where the pointer is.
    for x in [300, 450, 504, 620, 700] {
        let ratio = ratio_from_pointer(x, 1_008, 96);
        let rects = split_rects(area(0, 1_008), ratio, 96);
        let centre = rects.divider.x + rects.divider.width / 2;
        assert!(
            i64::from(centre).abs_diff(i64::from(x)) <= 1,
            "{x} {centre}"
        );
    }
}

#[test]
fn divider_keys_step_and_clamp() {
    assert_eq!(
        divider_key(0x25, false, false, false),
        Some(DividerKey::Narrower(KEY_STEP))
    );
    assert_eq!(
        divider_key(0x27, true, false, false),
        Some(DividerKey::Wider(LARGE_KEY_STEP))
    );
    assert_eq!(
        divider_key(0x24, false, false, false),
        Some(DividerKey::Narrowest)
    );
    assert_eq!(
        divider_key(0x23, false, false, false),
        Some(DividerKey::Widest)
    );
    assert_eq!(divider_key(0x25, false, true, false), None);
    assert_eq!(divider_key(0x25, false, false, true), None);
    assert_eq!(divider_key(0x24, true, false, false), None);
    assert_eq!(divider_key(0x26, false, false, false), None);

    assert_eq!(apply_divider_key(500, DividerKey::Narrower(KEY_STEP)), 480);
    assert_eq!(
        apply_divider_key(500, DividerKey::Wider(LARGE_KEY_STEP)),
        600
    );
    assert_eq!(
        apply_divider_key(SPLIT_RATIO_MIN + 5, DividerKey::Narrower(KEY_STEP)),
        SPLIT_RATIO_MIN
    );
    assert_eq!(
        apply_divider_key(SPLIT_RATIO_MAX, DividerKey::Wider(LARGE_KEY_STEP)),
        SPLIT_RATIO_MAX
    );
    assert_eq!(
        apply_divider_key(500, DividerKey::Narrowest),
        SPLIT_RATIO_MIN
    );
    assert_eq!(apply_divider_key(500, DividerKey::Widest), SPLIT_RATIO_MAX);
}

#[test]
fn the_divider_value_names_the_left_share() {
    assert_eq!(divider_value(500), "Left document 50 percent of the width");
    assert_eq!(divider_value(645), "Left document 65 percent of the width");
    assert_eq!(divider_value(0), "Left document 20 percent of the width");
}

#[test]
fn f6_visits_the_right_pane_after_the_left() {
    assert!(f6_moves_to_right_pane(true, true, Pane::Left));
    assert!(!f6_moves_to_right_pane(true, true, Pane::Right));
    assert!(!f6_moves_to_right_pane(false, true, Pane::Left));
    assert!(!f6_moves_to_right_pane(true, false, Pane::Left));
}

#[test]
fn panes_have_their_own_names() {
    assert_eq!(Pane::Left.accessible_name(), "Left document");
    assert_eq!(Pane::Right.accessible_name(), "Right document");
    assert_eq!(Pane::Left.other(), Pane::Right);
    assert_eq!(Pane::Right.other(), Pane::Left);
}

#[test]
fn the_pane_tab_id_is_exact_in_javascript_and_beyond_tab_ids() {
    const { assert!(PANE_TAB_ID < (1 << 53)) };
    assert!(PANE_TAB_ID > u64::from(u32::MAX));
}

#[test]
fn synchronized_scrolling_ignores_its_own_echo() {
    let start = Instant::now();
    let mut guard = SyncGuard::default();
    // The reader scrolls the left pane: mirrored into the right.
    assert!(guard.mirror(Pane::Left, start));
    // The right pane reports the programmatic scroll: ignored.
    assert!(!guard.mirror(Pane::Right, start + Duration::from_millis(50)));
    // The reader keeps scrolling the left pane: still mirrored.
    assert!(guard.mirror(Pane::Left, start + Duration::from_millis(100)));
    // After the quiet window the right pane drives again.
    let later = start + Duration::from_millis(100) + SYNC_ECHO_WINDOW;
    assert!(guard.mirror(Pane::Right, later));
    assert!(!guard.mirror(Pane::Left, later + Duration::from_millis(10)));
    guard.reset();
    assert!(guard.mirror(Pane::Left, later + Duration::from_millis(20)));
}

#[test]
fn layout_dips_scale_with_dpi() {
    assert_eq!(DIVIDER_WIDTH.to_pixels(192), 16);
    assert_eq!(MIN_PANE_WIDTH.to_pixels(144), Dip(360).0);
}
