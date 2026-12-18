//! The folder walk that feeds the full-text index (Rust edition only,
//! FTS-3 to FTS-6 in `compat/decisions/full-text-search.md`).
//!
//! Every function here does blocking file-system I/O: the shell calls them
//! on a worker thread only. A root on an offline share can block until the
//! network times out; that blocks the worker, never the UI.
//!
//! Rules:
//! - only Markdown files are indexed: the extensions of
//!   [`is_supported_markdown_file`] (the repository tree's set);
//! - folders in [`SEARCH_IGNORED_DIRECTORIES`], folders whose name starts
//!   with `.` and hidden folders are not entered; hidden files are skipped;
//! - an entry with `FILE_ATTRIBUTE_REPARSE_POINT` (junction, symbolic link,
//!   mount point) is never entered or read, so the walk never leaves the
//!   root through a link; every path must also pass the lexical gate and lie
//!   within the root ([`GatedPath::is_within`]);
//! - the walk is iterative and bounded by [`WalkLimits`]; the index is
//!   bounded by its own [`IndexLimits`](marknexia_core::full_text::IndexLimits);
//! - a root that cannot be read is reported as unavailable; the other roots
//!   are still indexed;
//! - `cancel` is polled between directory entries and between files; a
//!   cancelled refresh keeps what it indexed so far and removes nothing.

use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use marknexia_core::full_text::{FileStamp, FullTextIndex, IndexRefusal, path_key};

use crate::{
    bounded_read::{BoundedReadError, BoundedReader},
    path::GatedPath,
    repository::{compare_ordinal_ignore_case, hidden_and_reparse, is_supported_markdown_file},
};

/// Folders that the search walk never enters: version control, build
/// output and tool folders. Names starting with `.` are skipped too.
pub const SEARCH_IGNORED_DIRECTORIES: [&str; 15] = [
    ".git",
    ".vs",
    "target",
    "node_modules",
    "bin",
    "obj",
    "dist",
    "build",
    "out",
    "artifacts",
    "publish",
    "TestResults",
    "coverage",
    ".idea",
    ".vscode",
];

/// Bounds for one root's walk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalkLimits {
    /// Folder levels below the root that are entered.
    pub max_depth: usize,
    /// Directory entries read, including skipped ones.
    pub max_entries: usize,
    /// Markdown files listed.
    pub max_files: usize,
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self {
            max_depth: 64,
            max_entries: 1_000_000,
            max_files: 50_000,
        }
    }
}

/// True when the walk does not enter a folder named `name`.
#[must_use]
pub fn is_skipped_directory(name: &str, hidden: bool) -> bool {
    hidden
        || name.starts_with('.')
        || SEARCH_IGNORED_DIRECTORIES
            .iter()
            .any(|ignored| compare_ordinal_ignore_case(ignored, name).is_eq())
}

/// Why a root could not be walked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WalkError {
    Cancelled,
    /// Missing, not a folder, not readable, or not a supported path.
    Unavailable,
}

/// The Markdown files under one root.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RootWalk {
    pub files: Vec<(PathBuf, FileStamp)>,
    /// A [`WalkLimits`] bound shortened the walk.
    pub limits_hit: bool,
}

fn stamp_of(metadata: &fs::Metadata) -> FileStamp {
    FileStamp {
        modified: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |elapsed| elapsed.as_nanos()),
        size: metadata.len(),
    }
}

/// Lists the Markdown files under `root` (see the module rules).
///
/// # Errors
///
/// [`WalkError::Unavailable`] when the root itself cannot be listed;
/// [`WalkError::Cancelled`] when `cancel` returned true.
pub fn walk_root(
    root: &Path,
    limits: &WalkLimits,
    cancel: &dyn Fn() -> bool,
) -> Result<RootWalk, WalkError> {
    let text = root.to_str().ok_or(WalkError::Unavailable)?;
    let gate = GatedPath::new(text).map_err(|_| WalkError::Unavailable)?;
    // The root may itself be a link: the user chose that path.
    if !fs::metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(WalkError::Unavailable);
    }
    let mut walk = RootWalk::default();
    let mut entries = 0_usize;
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((folder, depth)) = pending.pop() {
        if cancel() {
            return Err(WalkError::Cancelled);
        }
        let listing = match fs::read_dir(&folder) {
            Ok(listing) => listing,
            Err(_) if depth == 0 => return Err(WalkError::Unavailable),
            // A subfolder that cannot be read is skipped.
            Err(_) => continue,
        };
        let mut folders: Vec<PathBuf> = Vec::new();
        for item in listing {
            if cancel() {
                return Err(WalkError::Cancelled);
            }
            if entries >= limits.max_entries {
                walk.limits_hit = true;
                return Ok(walk);
            }
            entries += 1;
            let Ok(item) = item else {
                continue;
            };
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            // The listing's own data: it does not follow a reparse point.
            let Ok(metadata) = item.metadata() else {
                continue;
            };
            let (hidden, reparse) = hidden_and_reparse(&metadata, &name);
            if reparse {
                continue;
            }
            let path = folder.join(&name);
            let inside = path
                .to_str()
                .and_then(|text| GatedPath::new(text).ok())
                .is_some_and(|child| child.is_within(&gate));
            if !inside {
                continue;
            }
            if metadata.is_dir() {
                if is_skipped_directory(&name, hidden) {
                    continue;
                }
                if depth >= limits.max_depth {
                    walk.limits_hit = true;
                    continue;
                }
                folders.push(path);
            } else if metadata.is_file() && !hidden && is_supported_markdown_file(&name) {
                if walk.files.len() >= limits.max_files {
                    walk.limits_hit = true;
                    return Ok(walk);
                }
                walk.files.push((path, stamp_of(&metadata)));
            }
        }
        // Visit subfolders in listing order.
        pending.extend(folders.into_iter().rev().map(|path| (path, depth + 1)));
    }
    Ok(walk)
}

/// What one refresh did.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RefreshReport {
    /// Documents in the index afterwards.
    pub documents: usize,
    /// Files read (new or changed) in this refresh.
    pub read: usize,
    /// Roots that could not be walked.
    pub unavailable: Vec<PathBuf>,
    /// Files above the per-file cap.
    pub too_large: usize,
    /// Files left out because the index is full.
    pub index_full: usize,
    /// Files that could not be read.
    pub unreadable: usize,
    /// A walk limit shortened at least one root.
    pub limits_hit: bool,
    pub cancelled: bool,
}

/// Brings `index` up to date with the Markdown files under `roots`: new and
/// changed files (by modification time and size) are read, unchanged files
/// are kept, and documents no longer under any root are removed (unless the
/// refresh was cancelled). `progress` is called with the number of files
/// checked so far.
pub fn refresh_index(
    index: &mut FullTextIndex,
    roots: &[PathBuf],
    limits: &WalkLimits,
    cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(usize),
) -> RefreshReport {
    let mut report = RefreshReport::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut checked = 0_usize;
    let reader = BoundedReader::new(
        usize::try_from(index.limits().max_file_bytes)
            .unwrap_or(usize::MAX)
            .saturating_add(1),
    );
    'roots: for root in roots {
        let walk = match walk_root(root, limits, cancel) {
            Ok(walk) => walk,
            Err(WalkError::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(WalkError::Unavailable) => {
                report.unavailable.push(root.clone());
                continue;
            }
        };
        report.limits_hit |= walk.limits_hit;
        for (path, stamp) in walk.files {
            if cancel() {
                report.cancelled = true;
                break 'roots;
            }
            checked += 1;
            if checked.is_multiple_of(200) {
                progress(checked);
            }
            if !seen.insert(path_key(&path)) {
                continue;
            }
            if index.stamp(&path) == Some(stamp) {
                continue;
            }
            if stamp.size > index.limits().max_file_bytes {
                index.remove(&path);
                report.too_large += 1;
                continue;
            }
            let bytes = match read_file(&path, &reader) {
                Ok(bytes) => bytes,
                Err(ReadFailure::TooLarge) => {
                    index.remove(&path);
                    report.too_large += 1;
                    continue;
                }
                Err(ReadFailure::Io) => {
                    index.remove(&path);
                    report.unreadable += 1;
                    continue;
                }
            };
            report.read += 1;
            let text = String::from_utf8_lossy(&bytes);
            match index.upsert(&path, stamp, &text) {
                Ok(()) => {}
                Err(IndexRefusal::TooLarge) => report.too_large += 1,
                Err(IndexRefusal::Full) => report.index_full += 1,
            }
        }
    }
    if !report.cancelled {
        index.retain(|key| seen.contains(key));
    }
    progress(checked);
    report.documents = index.len();
    report
}

enum ReadFailure {
    TooLarge,
    Io,
}

fn read_file(path: &Path, reader: &BoundedReader) -> Result<Vec<u8>, ReadFailure> {
    let file = File::open(path).map_err(|_: io::Error| ReadFailure::Io)?;
    reader.read_from(file).map_err(|error| match error {
        BoundedReadError::TooLarge => ReadFailure::TooLarge,
        BoundedReadError::Io => ReadFailure::Io,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_tool_folders_are_skipped() {
        for name in [
            ".git",
            "TARGET",
            "node_modules",
            "bin",
            "obj",
            "dist",
            "build",
            "out",
            ".vs",
            ".hidden",
        ] {
            assert!(is_skipped_directory(name, false), "{name}");
        }
        assert!(is_skipped_directory("docs", true));
        assert!(!is_skipped_directory("docs", false));
        assert!(!is_skipped_directory("output", false));
    }
}
