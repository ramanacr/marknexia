//! The library file (`library.json`, Rust edition only, COL-2 in
//! `compat/decisions/library-and-home.md`): favorites, section bookmarks and
//! the search history. Load and atomic save, with the same rules as
//! `reading_state_store`:
//!
//! * Location: next to the settings file ([`library_path`]).
//! * Missing file: an empty library; the first save creates the file.
//! * A file that is too large or not valid: an empty library and a notice.
//!   The next save replaces the file.
//! * A file that cannot be read (other than not found), or that a newer
//!   build wrote: an empty library, a notice, and the store does not write,
//!   so that file is not lost.
//! * Every write is atomic ([`write_atomically`]).
//!
//! Nothing here panics on a hostile file: the read is bounded
//! ([`MAX_LIBRARY_BYTES`]) and the parser fails closed.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use marknexia_core::library::{LIBRARY_FILE_NAME, Library, LibraryError, MAX_LIBRARY_BYTES};

use crate::atomic_write::write_atomically;

/// The library file beside `settings_path`.
#[must_use]
pub fn library_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name(LIBRARY_FILE_NAME)
}

/// The result of [`load`].
#[derive(Debug)]
pub struct LoadedLibrary {
    pub library: Library,
    /// False when the file must not be replaced (unreadable, or newer).
    pub writable: bool,
    /// What the user should be told, when anything.
    pub notice: Option<String>,
}

/// Loads the file at `path`. Never fails: every problem gives an empty
/// library (see the module notes).
#[must_use]
pub fn load(path: &Path) -> LoadedLibrary {
    let bytes = match read_bounded(path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return LoadedLibrary {
                library: Library::new(),
                writable: true,
                notice: None,
            };
        }
        Err(ReadFailure::TooLarge) => return reset(LibraryError::TooLarge),
        Err(ReadFailure::Io(error)) => {
            return LoadedLibrary {
                library: Library::new(),
                writable: false,
                notice: Some(format!(
                    "Favorites and bookmarks could not be read ({error}). They are not saved in this session."
                )),
            };
        }
    };
    match Library::parse(&bytes) {
        Ok(library) => LoadedLibrary {
            library,
            writable: true,
            notice: None,
        },
        Err(LibraryError::NewerVersion(version)) => LoadedLibrary {
            library: Library::new(),
            writable: false,
            notice: Some(format!(
                "Favorites and bookmarks were saved by a newer version (format {version}). They are not saved in this session."
            )),
        },
        Err(error) => reset(error),
    }
}

/// Writes `library` to `path` atomically.
///
/// # Errors
///
/// The I/O error of the step that failed; the file is then unchanged.
pub fn save(path: &Path, library: &Library) -> io::Result<()> {
    write_atomically(path, &library.to_json())
}

fn reset(error: LibraryError) -> LoadedLibrary {
    LoadedLibrary {
        library: Library::new(),
        writable: true,
        notice: Some(format!(
            "Favorites and bookmarks could not be used ({error}) and start empty."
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
    let limit = u64::try_from(MAX_LIBRARY_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(ReadFailure::Io)?;
    if bytes.len() > MAX_LIBRARY_BYTES {
        return Err(ReadFailure::TooLarge);
    }
    Ok(Some(bytes))
}
