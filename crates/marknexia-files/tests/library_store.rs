//! The library file on disk (COL-2): missing, round trip, corrupt,
//! oversized and newer files.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use marknexia_core::library::{Library, MAX_LIBRARY_BYTES};
use marknexia_files::library_store::{library_path, load, save};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "marknexia-library-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    fn path(&self) -> PathBuf {
        library_path(&self.0.join("settings.json"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_file_sits_next_to_the_settings_file() {
    let path = library_path(std::path::Path::new("C:\\data\\Marknexia\\settings.json"));
    assert_eq!(path, PathBuf::from("C:\\data\\Marknexia\\library.json"));
}

#[test]
fn a_missing_file_is_an_empty_writable_library() {
    let scratch = Scratch::new("missing");
    let loaded = load(&scratch.path());
    assert_eq!(loaded.library, Library::new());
    assert!(loaded.writable);
    assert!(loaded.notice.is_none());
}

#[test]
fn a_saved_library_loads_back() {
    let scratch = Scratch::new("round-trip");
    let mut library = Library::new();
    library.add_favorite("C:\\docs\\a.md", 10);
    library.add_bookmark("C:\\docs\\a.md", "usage", Some("Usage"), 11);
    library.record_search("needle", 12);
    save(&scratch.path(), &library).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.library, library);
    assert!(loaded.writable);
    assert!(loaded.notice.is_none());
    // No temporary file is left behind.
    let names: Vec<_> = fs::read_dir(&scratch.0).unwrap().collect();
    assert_eq!(names.len(), 1);
}

#[test]
fn a_corrupt_file_resets_to_empty_and_is_replaced_on_save() {
    let scratch = Scratch::new("corrupt");
    fs::write(scratch.path(), b"{\"version\": 1, \"favorites\": [").unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.library, Library::new());
    assert!(loaded.writable);
    assert!(loaded.notice.unwrap().contains("start empty"));
    save(&scratch.path(), &loaded.library).unwrap();
    assert!(load(&scratch.path()).notice.is_none());
}

#[test]
fn an_oversized_file_is_not_read() {
    let scratch = Scratch::new("oversized");
    fs::write(scratch.path(), vec![b' '; MAX_LIBRARY_BYTES + 1]).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.library, Library::new());
    assert!(loaded.writable);
    assert!(loaded.notice.is_some());
}

#[test]
fn a_newer_file_is_kept() {
    let scratch = Scratch::new("newer");
    fs::write(scratch.path(), br#"{"version": 4, "favorites": []}"#).unwrap();
    let loaded = load(&scratch.path());
    assert_eq!(loaded.library, Library::new());
    assert!(!loaded.writable);
    assert!(loaded.notice.unwrap().contains("newer version"));
}
