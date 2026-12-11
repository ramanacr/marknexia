//! The reading-state file (`reading-state.json`, Rust edition only, RS-2 in
//! `compat/decisions/reading-progress-and-session.md`): load and atomic
//! save.
//!
//! The format lives in `marknexia_core::reading_state`. This module owns
//! the file:
//!
//! * Location: next to the settings file ([`reading_state_path`]).
//! * Missing file: an empty state; the first save creates the file.
//! * A file that is too large or not valid: an empty state and a notice.
//!   The next save replaces the file (reading progress is not worth a
//!   recovery copy, unlike the settings).
//! * A file that cannot be read (other than not found), or that a newer
//!   build wrote: an empty state, a notice, and the store does not write,
//!   so that file is not lost.
//! * Every write is atomic ([`write_atomically`]).
//!
//! Nothing here panics on a hostile file: the read is bounded
//! ([`MAX_STATE_BYTES`]) and the parser fails closed.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use marknexia_core::reading_state::{
    MAX_STATE_BYTES, READING_STATE_FILE_NAME, ReadingState, ReadingStateError,
};

use crate::atomic_write::write_atomically;

/// The reading-state file beside `settings_path`.
#[must_use]
pub fn reading_state_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name(READING_STATE_FILE_NAME)
}

/// The result of [`load`].
#[derive(Debug)]
pub struct LoadedReadingState {
    pub state: ReadingState,
    /// False when the file must not be replaced (unreadable, or newer).
    pub writable: bool,
    /// What the user should be told, when anything.
    pub notice: Option<String>,
}

/// Loads the file at `path`. Never fails: every problem gives an empty
/// state (see the module notes).
#[must_use]
pub fn load(path: &Path) -> LoadedReadingState {
    let bytes = match read_bounded(path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return LoadedReadingState {
                state: ReadingState::new(),
                writable: true,
                notice: None,
            };
        }
        Err(ReadFailure::TooLarge) => return reset(ReadingStateError::TooLarge),
        Err(ReadFailure::Io(error)) => {
            return LoadedReadingState {
                state: ReadingState::new(),
                writable: false,
                notice: Some(format!(
                    "Reading progress could not be read ({error}). It is not saved in this session."
                )),
            };
        }
    };
    match ReadingState::parse(&bytes) {
        Ok(state) => LoadedReadingState {
            state,
            writable: true,
            notice: None,
        },
        Err(ReadingStateError::NewerVersion(version)) => LoadedReadingState {
            state: ReadingState::new(),
            writable: false,
            notice: Some(format!(
                "Reading progress was saved by a newer version (format {version}). It is not saved in this session."
            )),
        },
        Err(error) => reset(error),
    }
}

/// Writes `state` to `path` atomically.
///
/// # Errors
///
/// The I/O error of the step that failed; the file is then unchanged.
pub fn save(path: &Path, state: &ReadingState) -> io::Result<()> {
    write_atomically(path, &state.to_json())
}

fn reset(error: ReadingStateError) -> LoadedReadingState {
    LoadedReadingState {
        state: ReadingState::new(),
        writable: true,
        notice: Some(format!(
            "Reading progress could not be used ({error}) and starts empty."
        )),
    }
}

enum ReadFailure {
    TooLarge,
    Io(io::Error),
}

/// The file's bytes, `None` when it does not exist.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, ReadFailure> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ReadFailure::Io(error)),
    };
    let limit = u64::try_from(MAX_STATE_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(ReadFailure::Io)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(ReadFailure::TooLarge);
    }
    Ok(Some(bytes))
}
