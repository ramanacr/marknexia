//! The reading-state file on disk (RS-2): missing, round trip, corrupt,
//! oversized and newer files.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use marknexia_core::reading_state::{MAX_STATE_BYTES, ReadingPosition, ReadingState};
use marknexia_files::reading_state_store::{load, reading_state_path, save};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "marknexia-reading-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    fn path(&self) -> PathBuf {
        reading_state_path(&self.0.join("settings.json"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_file_sits_next_to_the_settings_file() {
    let path = reading_state_path(std::path::Path::new("C:\\data\\Marknexia\\settings.json"));
    assert_eq!(
        path,
        PathBuf::from("C:\\data\\Marknexia\\reading-state.json")
    );
}

#[test]
fn a_missing_file_is_an_empty_writable_state() {
    let scratch = Scratch::new("missing");
    let loaded = load(&scratch.path());
    assert_eq!(loaded.state, ReadingState::new());
    assert!(loaded.writable);
    assert!(loaded.notice.is_none());
}

#[test]
fn saved_state_loads_back() {
    let scratch = Scratch::new("round-trip");
    let mut state = ReadingState::new();
    state.record_open("C:\\docs\\a.md", 10);
    state.record_position(
        "C:\\docs\\a.md",
        ReadingPosition::new(40, 100, Some("usage"), 1_200),
        11,
    );
    save(&scratch.path(), &state).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.state, state);
    assert!(loaded.writable);
    assert!(loaded.notice.is_none());
    // No temporary file is left behind.
    let names: Vec<_> = fs::read_dir(&scratch.0).unwrap().collect();
    assert_eq!(names.len(), 1);
}

#[test]
fn a_corrupt_file_resets_to_empty_and_is_replaced_on_save() {
    let scratch = Scratch::new("corrupt");
    fs::write(scratch.path(), b"{\"version\": 1, \"documents\": [").unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.state, ReadingState::new());
    assert!(loaded.writable);
    assert!(loaded.notice.unwrap().contains("starts empty"));
    save(&scratch.path(), &loaded.state).unwrap();
    assert!(load(&scratch.path()).notice.is_none());
}

#[test]
fn an_oversized_file_is_not_read() {
    let scratch = Scratch::new("oversized");
    fs::write(scratch.path(), vec![b' '; MAX_STATE_BYTES + 1]).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.state, ReadingState::new());
    assert!(loaded.writable);
    assert!(loaded.notice.is_some());
}

#[test]
fn a_newer_file_is_kept() {
    let scratch = Scratch::new("newer");
    fs::write(scratch.path(), br#"{"version": 7, "documents": []}"#).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.state, ReadingState::new());
    assert!(!loaded.writable);
    assert!(loaded.notice.unwrap().contains("newer version"));
}
