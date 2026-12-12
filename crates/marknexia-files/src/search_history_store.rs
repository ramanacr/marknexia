//! The search history file (`rust-search-history.json`, Rust edition only,
//! FTS-10 in `compat/decisions/full-text-search.md`): load and atomic save.
//!
//! The format lives in `marknexia_core::search_history`. This module owns
//! the file, with the reading-state store's rules:
//!
//! * Location: next to the settings file ([`search_history_path`]).
//! * Missing file: an empty history; the first save creates the file.
//! * A file that is too large or not valid: an empty history and a notice;
//!   the next save replaces it.
//! * A file that cannot be read (other than not found), or that a newer
//!   build wrote: an empty history, a notice, and the store does not write,
//!   so that file is not lost.
//! * Every write is atomic ([`write_atomically`]).

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use marknexia_core::search_history::{
    MAX_HISTORY_BYTES, SEARCH_HISTORY_FILE_NAME, SearchHistory, SearchHistoryError,
};

use crate::atomic_write::write_atomically;

/// The history file beside `settings_path`.
#[must_use]
pub fn search_history_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name(SEARCH_HISTORY_FILE_NAME)
}

/// The result of [`load`].
#[derive(Debug)]
pub struct LoadedHistory {
    pub history: SearchHistory,
    /// False when the file must not be replaced (unreadable, or newer).
    pub writable: bool,
    /// What the user should be told, when anything.
    pub notice: Option<String>,
}

/// Loads the file at `path`. Never fails: every problem gives an empty
/// history (see the module notes).
#[must_use]
pub fn load(path: &Path) -> LoadedHistory {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return LoadedHistory {
                history: SearchHistory::new(),
                writable: true,
                notice: None,
            };
        }
        Err(error) => return locked(&error.to_string()),
    };
    let mut bytes = Vec::new();
    let limit = u64::try_from(MAX_HISTORY_BYTES).unwrap_or(u64::MAX);
    if let Err(error) = file.take(limit + 1).read_to_end(&mut bytes) {
        return locked(&error.to_string());
    }
    match SearchHistory::parse(&bytes) {
        Ok(history) => LoadedHistory {
            history,
            writable: true,
            notice: None,
        },
        Err(SearchHistoryError::NewerVersion(version)) => LoadedHistory {
            history: SearchHistory::new(),
            writable: false,
            notice: Some(format!(
                "Search history was saved by a newer version (format {version}). It is not saved in this session."
            )),
        },
        Err(error) => LoadedHistory {
            history: SearchHistory::new(),
            writable: true,
            notice: Some(format!(
                "Search history could not be used ({error}) and starts empty."
            )),
        },
    }
}

fn locked(error: &str) -> LoadedHistory {
    LoadedHistory {
        history: SearchHistory::new(),
        writable: false,
        notice: Some(format!(
            "Search history could not be read ({error}). It is not saved in this session."
        )),
    }
}

/// Writes `history` to `path` atomically.
///
/// # Errors
///
/// The I/O error of the step that failed; the file is then unchanged.
pub fn save(path: &Path, history: &SearchHistory) -> io::Result<()> {
    write_atomically(path, &history.to_json())
}
