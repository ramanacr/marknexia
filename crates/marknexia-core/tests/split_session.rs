//! The side-by-side layout in the saved session (SBS-6 in
//! `compat/decisions/side-by-side-reading.md`): bounded, round-tripped,
//! and backward compatible with files written before it existed.

use marknexia_core::reading_state::{
    ReadingPosition, ReadingState, SPLIT_RATIO_DEFAULT, SPLIT_RATIO_MAX, SPLIT_RATIO_MIN, Session,
    SessionTab, SplitSession, clamp_split_ratio,
};

fn state_with(split: Option<SplitSession>) -> ReadingState {
    let mut state = ReadingState::new();
    state.set_session(
        Session::new(
            vec![SessionTab::new("C:\\docs\\left.md", None).unwrap()],
            Some(0),
        )
        .with_split(split),
    );
    state
}

#[test]
fn a_file_without_a_split_loads_as_a_single_pane_session() {
    // The shape written by the batch 2A build.
    let old = br#"{"version":1,"restoreTabs":true,"session":{"active":0,"tabs":[{"path":"C:\\docs\\a.md"}]},"documents":[]}"#;
    let state = ReadingState::parse(old).unwrap();
    assert_eq!(state.session().tabs().len(), 1);
    assert!(state.session().split().is_none());
}

#[test]
fn a_single_pane_session_writes_no_split_property() {
    let json = String::from_utf8(state_with(None).to_json()).unwrap();
    assert!(!json.contains("split"));
}

#[test]
fn the_split_round_trips() {
    let position = ReadingPosition::new(120, 900, Some("usage"), 2_500);
    let split = SplitSession::new("D:\\notes\\right.md", Some(position), 640, true, true).unwrap();
    let state = state_with(Some(split.clone()));
    let parsed = ReadingState::parse(&state.to_json()).unwrap();
    assert_eq!(parsed.session().split(), Some(&split));
    assert_eq!(parsed, state);
}

#[test]
fn the_ratio_is_clamped_on_creation_and_on_load() {
    assert_eq!(clamp_split_ratio(0), SPLIT_RATIO_MIN);
    assert_eq!(clamp_split_ratio(u16::MAX), SPLIT_RATIO_MAX);
    assert_eq!(clamp_split_ratio(SPLIT_RATIO_DEFAULT), SPLIT_RATIO_DEFAULT);
    let split = SplitSession::new("C:\\a.md", None, 999, false, false).unwrap();
    assert_eq!(split.ratio(), SPLIT_RATIO_MAX);
    let stored = br#"{"version":1,"session":{"tabs":[],"split":{"path":"C:\\a.md","ratio":5}}}"#;
    let state = ReadingState::parse(stored).unwrap();
    assert_eq!(
        state.session().split().map(SplitSession::ratio),
        Some(SPLIT_RATIO_MIN)
    );
}

#[test]
fn missing_split_fields_take_their_defaults() {
    let stored = br#"{"version":1,"session":{"split":{"path":"C:\\a.md"}}}"#;
    let state = ReadingState::parse(stored).unwrap();
    let split = state.session().split().unwrap();
    assert_eq!(split.ratio(), SPLIT_RATIO_DEFAULT);
    assert!(!split.sync_scroll());
    assert!(!split.right_focused());
    assert!(split.position().is_none());
    // A split alone is something to restore.
    assert!(!state.session().is_empty());
}

#[test]
fn an_unusable_split_is_dropped_and_the_tabs_still_load() {
    for stored in [
        &br#"{"version":1,"session":{"tabs":[{"path":"C:\\a.md"}],"split":{"path":"relative.md"}}}"#[..],
        &br#"{"version":1,"session":{"tabs":[{"path":"C:\\a.md"}],"split":{"path":"C:\\a\u0001.md"}}}"#[..],
    ] {
        let state = ReadingState::parse(stored).unwrap();
        assert_eq!(state.session().tabs().len(), 1);
        assert!(state.session().split().is_none());
    }
    // A wrongly typed layout is dropped; the reading progress survives.
    let typed = br#"{"version":1,"session":{"tabs":[{"path":"C:\\a.md"}],"split":{"path":"C:\\a.md","ratio":"wide"}},"documents":[{"path":"C:\\a.md","lastOpened":5}]}"#;
    let state = ReadingState::parse(typed).unwrap();
    assert!(state.session().split().is_none());
    assert_eq!(state.session().tabs().len(), 1);
    assert_eq!(state.documents().len(), 1);
}

#[test]
fn relative_or_over_long_paths_make_no_split() {
    assert!(SplitSession::new("notes.md", None, 500, false, false).is_none());
    let long = format!("C:\\{}.md", "a".repeat(40_000));
    assert!(SplitSession::new(&long, None, 500, false, false).is_none());
}
