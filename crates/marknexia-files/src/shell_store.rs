//! The Rust-only shell file: the library folders, the interface zoom and the
//! Editing setting (EDIT-1, `compat/decisions/optional-editing.md`).
//!
//! The file sits next to `settings.json` and is called `rust-shell.json`. The
//! .NET settings schema is not touched; the .NET edition never reads this
//! file. Decision record: `compat/decisions/library-and-interface-zoom.md`.
//!
//! * Missing file: defaults (no library folders, 100 percent zoom). The first
//!   save creates the file.
//! * Corrupt file (not JSON, not an object, too large, wrong property types
//!   at the top level): the file is moved to an unused
//!   `rust-shell.json.corrupt-<id>`, the defaults are used and
//!   [`ShellNotice::Corrupt`] tells the caller (fail closed: no guessed
//!   folders are ever scanned). If the move fails the store is read-only, so
//!   the file is not overwritten.
//! * Unreadable file: defaults, read-only.
//! * Newer schema version: known values are read, the store is read-only.
//! * Every write is atomic ([`write_atomically`]).
//!
//! Single entries are lenient: a library folder that is not a string, fails
//! the path gate or repeats an earlier one is dropped, and the list is cut at
//! [`MAX_LIBRARY_ROOTS`]. An unknown zoom value snaps to the nearest step.
//! `editingEnabled` is on only when it is the JSON value `true`; any other
//! value, or no value, keeps editing off (fail closed). A build that does not
//! know the property drops it when it saves, which turns editing off.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::atomic_write::{rename_no_replace, unique_suffix, write_atomically};
use crate::path::{GatedPath, PathError};

pub const SHELL_PREFS_FILE: &str = "rust-shell.json";
/// The most library folders the list keeps.
pub const MAX_LIBRARY_ROOTS: usize = 32;
/// The interface zoom steps, in percent.
pub const ZOOM_STEPS: [u32; 6] = [90, 100, 110, 125, 150, 175];
pub const DEFAULT_ZOOM: u32 = 100;
/// The file size limit; a larger file is corrupt.
pub const MAX_SHELL_BYTES: usize = 256 * 1024;
/// The schema version this build writes.
pub const SCHEMA_VERSION: u32 = 1;
const UNIQUE_NAME_ATTEMPTS: u32 = 16;

/// The shell file next to the settings file `settings_path`.
#[must_use]
pub fn shell_path_for(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name(SHELL_PREFS_FILE)
}

/// The zoom step nearest to `percent`; the lower step wins a tie.
#[must_use]
pub fn snap_zoom(percent: i64) -> u32 {
    ZOOM_STEPS
        .iter()
        .copied()
        .min_by_key(|step| (i64::from(*step) - percent).unsigned_abs())
        .unwrap_or(DEFAULT_ZOOM)
}

/// The next larger step, or the current one at the top.
#[must_use]
pub fn zoom_in(percent: u32) -> u32 {
    let current = snap_zoom(i64::from(percent));
    ZOOM_STEPS
        .iter()
        .copied()
        .find(|step| *step > current)
        .unwrap_or(current)
}

/// The next smaller step, or the current one at the bottom.
#[must_use]
pub fn zoom_out(percent: u32) -> u32 {
    let current = snap_zoom(i64::from(percent));
    ZOOM_STEPS
        .iter()
        .rev()
        .copied()
        .find(|step| *step < current)
        .unwrap_or(current)
}

/// Why a folder cannot join the library.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LibraryError {
    /// The path fails the lexical gate (drive or UNC share paths only).
    Unsupported(PathError),
    /// The folder is already in the list, at this position.
    Duplicate(usize),
    /// The list holds [`MAX_LIBRARY_ROOTS`] folders.
    Full,
}

impl fmt::Display for LibraryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(_) => formatter.write_str("the folder path is not supported"),
            Self::Duplicate(_) => formatter.write_str("the folder is already in the library"),
            Self::Full => write!(
                formatter,
                "the library holds at most {MAX_LIBRARY_ROOTS} folders"
            ),
        }
    }
}

impl std::error::Error for LibraryError {}

/// The stored form of a library folder: trimmed, `\` separators, no trailing
/// separator (a drive or share root keeps one). The path must pass the gate.
///
/// # Errors
///
/// [`LibraryError::Unsupported`] when the path fails the lexical gate.
pub fn normalize_root(text: &str) -> Result<String, LibraryError> {
    let trimmed = text.trim();
    GatedPath::new(trimmed).map_err(LibraryError::Unsupported)?;
    let mut normalized = trimmed.replace('/', "\\");
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    // `C:` plus the separator stays; a bare `C:` cannot reach this point
    // because the gate wants a separator after the drive.
    Ok(normalized)
}

/// True when both texts name the same folder (the gate's ASCII-only case
/// folding and component rules). Texts that fail the gate never match.
#[must_use]
pub fn same_root(left: &str, right: &str) -> bool {
    match (GatedPath::new(left.trim()), GatedPath::new(right.trim())) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// True when `path` is `root` or lies below it (component-wise, ASCII case
/// folding, the sandbox rule). Texts that fail the gate never match.
#[must_use]
pub fn root_contains(root: &str, path: &str) -> bool {
    match (GatedPath::new(root.trim()), GatedPath::new(path.trim())) {
        (Ok(root), Ok(path)) => path.is_within(&root),
        _ => false,
    }
}

/// The values of the shell file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellPrefs {
    /// The library folders, in display order.
    pub library_roots: Vec<String>,
    /// The interface zoom in percent; always one of [`ZOOM_STEPS`].
    pub interface_zoom: u32,
    /// Settings > Allow editing (EDIT-1). Off by default: the app is then
    /// read-only.
    pub editing_enabled: bool,
}

impl Default for ShellPrefs {
    fn default() -> Self {
        Self {
            library_roots: Vec::new(),
            interface_zoom: DEFAULT_ZOOM,
            editing_enabled: false,
        }
    }
}

impl ShellPrefs {
    /// Appends a folder. Returns its position.
    ///
    /// # Errors
    ///
    /// [`LibraryError`] when the folder is not supported, already listed or
    /// the list is full. The list is unchanged then.
    pub fn add_root(&mut self, text: &str) -> Result<usize, LibraryError> {
        let normalized = normalize_root(text)?;
        if let Some(position) = self
            .library_roots
            .iter()
            .position(|root| same_root(root, &normalized))
        {
            return Err(LibraryError::Duplicate(position));
        }
        if self.library_roots.len() >= MAX_LIBRARY_ROOTS {
            return Err(LibraryError::Full);
        }
        self.library_roots.push(normalized);
        Ok(self.library_roots.len() - 1)
    }

    /// Removes the folder at `position`; returns its text.
    pub fn remove_root(&mut self, position: usize) -> Option<String> {
        (position < self.library_roots.len()).then(|| self.library_roots.remove(position))
    }

    /// Moves the folder at `position` one place up or down. Returns the new
    /// position; `None` at the end of the list or for a bad position.
    pub fn move_root(&mut self, position: usize, up: bool) -> Option<usize> {
        if position >= self.library_roots.len() {
            return None;
        }
        let target = if up {
            position.checked_sub(1)?
        } else {
            let next = position + 1;
            (next < self.library_roots.len()).then_some(next)?
        };
        self.library_roots.swap(position, target);
        Some(target)
    }

    /// The position of the library folder that holds `path`; the deepest one
    /// when folders nest.
    #[must_use]
    pub fn root_for(&self, path: &str) -> Option<usize> {
        deepest_root(self.library_roots.iter().map(String::as_str), path)
    }
}

/// The position of the deepest root of `roots` that holds `path`.
#[must_use]
pub fn deepest_root<'a>(roots: impl Iterator<Item = &'a str>, path: &str) -> Option<usize> {
    let target = GatedPath::new(path.trim()).ok()?;
    roots
        .enumerate()
        .filter_map(|(position, root)| {
            let root = GatedPath::new(root.trim()).ok()?;
            target.is_within(&root).then(|| (root.depth(), position))
        })
        .max_by_key(|(depth, position)| (*depth, std::cmp::Reverse(*position)))
        .map(|(_, position)| position)
}

/// Why the file text could not be used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellParseError {
    TooLarge {
        bytes: usize,
    },
    NotJson,
    NotAnObject,
    /// `libraryRoots` is present and is not an array, or `interfaceZoom` is
    /// present and is not a number.
    WrongType(&'static str),
}

impl fmt::Display for ShellParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { bytes } => write!(formatter, "the file is too large ({bytes} bytes)"),
            Self::NotJson => formatter.write_str("the file is not valid JSON"),
            Self::NotAnObject => formatter.write_str("the file is not a JSON object"),
            Self::WrongType(name) => write!(formatter, "the property {name} has the wrong type"),
        }
    }
}

/// A parsed file: the values and the schema version found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedShell {
    pub prefs: ShellPrefs,
    pub schema_version: u32,
}

/// Reads the shell file text.
///
/// # Errors
///
/// [`ShellParseError`] when the text is not a usable document (see the module
/// documentation). Single bad entries do not fail the parse.
pub fn parse_shell(bytes: &[u8]) -> Result<ParsedShell, ShellParseError> {
    if bytes.len() > MAX_SHELL_BYTES {
        return Err(ShellParseError::TooLarge { bytes: bytes.len() });
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ShellParseError::NotJson)?;
    let Value::Object(object) = value else {
        return Err(ShellParseError::NotAnObject);
    };
    let mut prefs = ShellPrefs::default();
    match object.get("libraryRoots") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                if prefs.library_roots.len() >= MAX_LIBRARY_ROOTS {
                    break;
                }
                if let Value::String(text) = item {
                    // A bad, repeated or surplus entry is dropped.
                    let _ = prefs.add_root(text);
                }
            }
        }
        Some(_) => return Err(ShellParseError::WrongType("libraryRoots")),
    }
    match object.get("interfaceZoom") {
        None | Some(Value::Null) => {}
        Some(Value::Number(number)) => {
            let percent = number
                .as_i64()
                .or_else(|| number.as_f64().map(|float| float.round() as i64))
                .unwrap_or(i64::from(DEFAULT_ZOOM));
            prefs.interface_zoom = snap_zoom(percent);
        }
        Some(_) => return Err(ShellParseError::WrongType("interfaceZoom")),
    }
    prefs.editing_enabled = matches!(object.get("editingEnabled"), Some(Value::Bool(true)));
    let schema_version = object
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
        .unwrap_or(SCHEMA_VERSION);
    Ok(ParsedShell {
        prefs,
        schema_version,
    })
}

/// The file text for `prefs`.
#[must_use]
pub fn serialize_shell(prefs: &ShellPrefs) -> Vec<u8> {
    let mut object = Map::new();
    object.insert("version".to_owned(), json!(SCHEMA_VERSION));
    object.insert("interfaceZoom".to_owned(), json!(prefs.interface_zoom));
    object.insert("libraryRoots".to_owned(), json!(prefs.library_roots));
    object.insert("editingEnabled".to_owned(), json!(prefs.editing_enabled));
    let mut text = serde_json::to_vec_pretty(&Value::Object(object)).unwrap_or_default();
    text.push(b'\n');
    text
}

/// Something about the shell file that the user should be told.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellNotice {
    /// The file could not be used. It was moved to `preserved_as`, and the
    /// defaults are in use.
    Corrupt {
        reason: String,
        preserved_as: PathBuf,
    },
    /// The file could not be used and could not be moved aside. Defaults are
    /// in use and the store is read-only.
    CorruptNotPreserved { reason: String, error: String },
    /// The file exists but could not be read. Defaults are in use and the
    /// store is read-only.
    Unreadable { error: String },
    /// A newer build wrote the file. The store is read-only.
    NewerSchema { found: u32 },
}

impl fmt::Display for ShellNotice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt {
                reason,
                preserved_as,
            } => write!(
                formatter,
                "The library folders and interface zoom were reset ({reason}). The previous file was kept as {}.",
                preserved_as.display()
            ),
            Self::CorruptNotPreserved { reason, error } => write!(
                formatter,
                "The library folders could not be read ({reason}) or moved aside ({error}). Changes to them will not be saved."
            ),
            Self::Unreadable { error } => write!(
                formatter,
                "The library folders could not be read ({error}). Changes to them will not be saved."
            ),
            Self::NewerSchema { found } => write!(
                formatter,
                "The library file was written by a newer version (schema {found}). Changes to it will not be saved."
            ),
        }
    }
}

/// Why the store refuses to write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellReadOnly {
    Unreadable,
    CorruptNotPreserved,
    NewerSchema { found: u32 },
}

#[derive(Debug)]
pub enum ShellSaveError {
    ReadOnly(ShellReadOnly),
    Write(io::Error),
}

impl fmt::Display for ShellSaveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly(reason) => write!(formatter, "the file is read-only: {reason:?}"),
            Self::Write(error) => write!(formatter, "the write failed: {error}"),
        }
    }
}

impl std::error::Error for ShellSaveError {}

/// The values of one process, backed by one file.
#[derive(Debug)]
pub struct ShellStore {
    path: PathBuf,
    current: ShellPrefs,
    read_only: Option<ShellReadOnly>,
}

enum ReadOutcome {
    Missing,
    Unreadable(io::Error),
    TooLarge(usize),
    Bytes(Vec<u8>),
}

impl ShellStore {
    /// Opens the shell file at `path` and loads it.
    pub fn open(path: impl Into<PathBuf>) -> (Self, Option<ShellNotice>) {
        let mut store = Self {
            path: path.into(),
            current: ShellPrefs::default(),
            read_only: None,
        };
        let notice = store.reload();
        (store, notice)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn current(&self) -> &ShellPrefs {
        &self.current
    }

    #[must_use]
    pub fn read_only_reason(&self) -> Option<&ShellReadOnly> {
        self.read_only.as_ref()
    }

    /// Loads the file again.
    pub fn reload(&mut self) -> Option<ShellNotice> {
        self.current = ShellPrefs::default();
        self.read_only = None;
        let parsed = match read_file(&self.path) {
            ReadOutcome::Missing => return None,
            ReadOutcome::Unreadable(error) => {
                self.read_only = Some(ShellReadOnly::Unreadable);
                return Some(ShellNotice::Unreadable {
                    error: error.to_string(),
                });
            }
            ReadOutcome::TooLarge(bytes) => Err(ShellParseError::TooLarge { bytes }),
            ReadOutcome::Bytes(bytes) => parse_shell(&bytes),
        };
        match parsed {
            Ok(parsed) => {
                self.current = parsed.prefs;
                if parsed.schema_version > SCHEMA_VERSION {
                    let found = parsed.schema_version;
                    self.read_only = Some(ShellReadOnly::NewerSchema { found });
                    return Some(ShellNotice::NewerSchema { found });
                }
                None
            }
            Err(error) => Some(self.preserve_corrupt(&error)),
        }
    }

    /// Stores `prefs`. The in-memory values change in every case.
    ///
    /// # Errors
    ///
    /// [`ShellSaveError`] when the store is read-only or the write fails.
    pub fn save(&mut self, prefs: ShellPrefs) -> Result<(), ShellSaveError> {
        self.current = prefs;
        if let Some(reason) = &self.read_only {
            return Err(ShellSaveError::ReadOnly(reason.clone()));
        }
        write_atomically(&self.path, &serialize_shell(&self.current)).map_err(ShellSaveError::Write)
    }

    /// Changes the values and saves them.
    ///
    /// # Errors
    ///
    /// As [`Self::save`].
    pub fn update(&mut self, change: impl FnOnce(&mut ShellPrefs)) -> Result<(), ShellSaveError> {
        let mut prefs = self.current.clone();
        change(&mut prefs);
        self.save(prefs)
    }

    fn preserve_corrupt(&mut self, error: &ShellParseError) -> ShellNotice {
        let reason = error.to_string();
        match move_aside(&self.path) {
            Ok(preserved_as) => ShellNotice::Corrupt {
                reason,
                preserved_as,
            },
            Err(move_error) => {
                self.read_only = Some(ShellReadOnly::CorruptNotPreserved);
                ShellNotice::CorruptNotPreserved {
                    reason,
                    error: move_error.to_string(),
                }
            }
        }
    }
}

fn read_file(path: &Path) -> ReadOutcome {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return ReadOutcome::Missing,
        Err(error) => return ReadOutcome::Unreadable(error),
    };
    match file.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return ReadOutcome::Unreadable(io::Error::other("the path is not a file")),
        Err(error) => return ReadOutcome::Unreadable(error),
    }
    let limit = u64::try_from(MAX_SHELL_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    if let Err(error) = file.take(limit.saturating_add(1)).read_to_end(&mut bytes) {
        return ReadOutcome::Unreadable(error);
    }
    if bytes.len() > MAX_SHELL_BYTES {
        return ReadOutcome::TooLarge(bytes.len());
    }
    ReadOutcome::Bytes(bytes)
}

/// Moves `path` to an unused `<name>.corrupt-<id>` sibling. An existing file
/// is never replaced.
fn move_aside(path: &Path) -> io::Result<PathBuf> {
    for _ in 0..UNIQUE_NAME_ATTEMPTS {
        let mut name = path
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        name.push(format!(".corrupt-{}", unique_suffix()));
        let candidate = path.with_file_name(name);
        match rename_no_replace(path, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no unused name for the corrupt file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("marknexia-shell-{name}-{}", unique_suffix()));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn zoom_steps_snap_and_walk() {
        assert_eq!(snap_zoom(100), 100);
        assert_eq!(snap_zoom(0), 90);
        assert_eq!(snap_zoom(1_000), 175);
        assert_eq!(snap_zoom(118), 125);
        // A tie goes to the lower step: 100 and 110 are 105 apart.
        assert_eq!(snap_zoom(105), 100);
        assert_eq!(zoom_in(100), 110);
        assert_eq!(zoom_in(175), 175);
        assert_eq!(zoom_out(100), 90);
        assert_eq!(zoom_out(90), 90);
        assert_eq!(zoom_in(120), 150);
    }

    #[test]
    fn roots_are_normalized_checked_and_bounded() {
        let mut prefs = ShellPrefs::default();
        assert_eq!(prefs.add_root(r"  D:/Notes\ "), Ok(0));
        assert_eq!(prefs.library_roots, [r"D:\Notes"]);
        assert_eq!(prefs.add_root(r"d:\notes"), Err(LibraryError::Duplicate(0)));
        assert!(matches!(
            prefs.add_root(r"..\x"),
            Err(LibraryError::Unsupported(_))
        ));
        assert!(matches!(
            prefs.add_root(r"\\.\pipe\x"),
            Err(LibraryError::Unsupported(_))
        ));
        assert_eq!(prefs.add_root(r"E:\"), Ok(1));
        assert_eq!(prefs.library_roots[1], r"E:\");
        for index in 0..MAX_LIBRARY_ROOTS - 2 {
            prefs.add_root(&format!(r"F:\n{index}")).unwrap();
        }
        assert_eq!(prefs.library_roots.len(), MAX_LIBRARY_ROOTS);
        assert_eq!(prefs.add_root(r"G:\extra"), Err(LibraryError::Full));
    }

    #[test]
    fn roots_move_and_are_removed() {
        let mut prefs = ShellPrefs::default();
        for root in [r"C:\a", r"C:\b", r"C:\c"] {
            prefs.add_root(root).unwrap();
        }
        assert_eq!(prefs.move_root(0, true), None);
        assert_eq!(prefs.move_root(2, false), None);
        assert_eq!(prefs.move_root(9, true), None);
        assert_eq!(prefs.move_root(1, true), Some(0));
        assert_eq!(prefs.library_roots, [r"C:\b", r"C:\a", r"C:\c"]);
        assert_eq!(prefs.move_root(0, false), Some(1));
        assert_eq!(prefs.remove_root(1).as_deref(), Some(r"C:\b"));
        assert_eq!(prefs.remove_root(5), None);
        assert_eq!(prefs.library_roots, [r"C:\a", r"C:\c"]);
    }

    #[test]
    fn the_deepest_root_holds_a_path() {
        let mut prefs = ShellPrefs::default();
        prefs.add_root(r"C:\docs").unwrap();
        prefs.add_root(r"C:\docs\team").unwrap();
        prefs.add_root(r"D:\docs").unwrap();
        assert_eq!(prefs.root_for(r"C:\docs\team\a.md"), Some(1));
        assert_eq!(prefs.root_for(r"c:\DOCS\b.md"), Some(0));
        assert_eq!(prefs.root_for(r"D:\docs\x\y.md"), Some(2));
        // A sibling that shares a name prefix is not inside.
        assert_eq!(prefs.root_for(r"C:\docs-old\a.md"), None);
        assert_eq!(prefs.root_for(r"E:\docs\a.md"), None);
        assert!(root_contains(r"C:\docs", r"C:\docs"));
        assert!(!root_contains(r"C:\docs\team", r"C:\docs\a.md"));
    }

    #[test]
    fn a_document_round_trips() {
        let mut prefs = ShellPrefs::default();
        prefs.add_root(r"C:\a").unwrap();
        prefs.add_root(r"\\server\share\b").unwrap();
        prefs.interface_zoom = 125;
        prefs.editing_enabled = true;
        let parsed = parse_shell(&serialize_shell(&prefs)).unwrap();
        assert_eq!(parsed.prefs, prefs);
        assert_eq!(parsed.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn editing_is_off_unless_the_file_says_true() {
        assert!(!ShellPrefs::default().editing_enabled);
        assert!(!parse_shell(b"{}").unwrap().prefs.editing_enabled);
        assert!(parse_shell(br#"{"editingEnabled":true}"#).unwrap().prefs.editing_enabled);
        for value in ["false", "1", "\"true\"", "null", "{}"] {
            let text = format!(r#"{{"editingEnabled":{value},"libraryRoots":["C:\\a"]}}"#);
            let parsed = parse_shell(text.as_bytes()).unwrap();
            assert!(!parsed.prefs.editing_enabled, "{value}");
            // A bad value does not cost the library folders.
            assert_eq!(parsed.prefs.library_roots, [r"C:\a"]);
        }
    }

    #[test]
    fn parsing_is_lenient_per_entry_and_strict_per_document() {
        let parsed = parse_shell(
            br#"{"version":1,"interfaceZoom":118,"libraryRoots":["C:\\a",5,"C:\\a","..\\x","D:\\b",null],"extra":true}"#,
        )
        .unwrap();
        assert_eq!(parsed.prefs.library_roots, [r"C:\a", r"D:\b"]);
        assert_eq!(parsed.prefs.interface_zoom, 125);
        assert_eq!(parse_shell(b"{}").unwrap().prefs, ShellPrefs::default());
        assert_eq!(parse_shell(b"[]"), Err(ShellParseError::NotAnObject));
        assert_eq!(parse_shell(b"{"), Err(ShellParseError::NotJson));
        assert_eq!(
            parse_shell(br#"{"libraryRoots":"C:\\a"}"#),
            Err(ShellParseError::WrongType("libraryRoots"))
        );
        assert_eq!(
            parse_shell(br#"{"interfaceZoom":"big"}"#),
            Err(ShellParseError::WrongType("interfaceZoom"))
        );
        let big = vec![b' '; MAX_SHELL_BYTES + 1];
        assert!(matches!(
            parse_shell(&big),
            Err(ShellParseError::TooLarge { .. })
        ));
        // More folders than the bound: the list is cut.
        let many: Vec<String> = (0..MAX_LIBRARY_ROOTS + 5)
            .map(|index| format!(r"C:\\n{index}"))
            .collect();
        let text = format!(r#"{{"libraryRoots":{}}}"#, json!(many));
        let parsed = parse_shell(text.as_bytes()).unwrap();
        assert_eq!(parsed.prefs.library_roots.len(), MAX_LIBRARY_ROOTS);
    }

    #[test]
    fn a_missing_file_gives_defaults_and_the_first_save_creates_it() {
        let directory = scratch("missing");
        let path = directory.join(SHELL_PREFS_FILE);
        let (mut store, notice) = ShellStore::open(&path);
        assert_eq!(notice, None);
        assert_eq!(store.current(), &ShellPrefs::default());
        store
            .update(|prefs| {
                prefs.add_root(r"C:\notes").unwrap();
                prefs.interface_zoom = 150;
            })
            .unwrap();
        let (reopened, notice) = ShellStore::open(&path);
        assert_eq!(notice, None);
        assert_eq!(reopened.current().library_roots, [r"C:\notes"]);
        assert_eq!(reopened.current().interface_zoom, 150);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_corrupt_file_is_kept_aside_and_the_defaults_apply() {
        let directory = scratch("corrupt");
        let path = directory.join(SHELL_PREFS_FILE);
        fs::write(&path, b"{ not json").unwrap();
        let (mut store, notice) = ShellStore::open(&path);
        let Some(ShellNotice::Corrupt { preserved_as, .. }) = notice else {
            panic!("expected a corrupt notice");
        };
        assert_eq!(fs::read(&preserved_as).unwrap(), b"{ not json");
        assert!(!path.exists());
        assert_eq!(store.current(), &ShellPrefs::default());
        assert_eq!(store.read_only_reason(), None);
        store.update(|prefs| prefs.interface_zoom = 90).unwrap();
        assert!(path.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_newer_file_is_read_but_never_overwritten() {
        let directory = scratch("newer");
        let path = directory.join(SHELL_PREFS_FILE);
        let newer = br#"{"version":9,"interfaceZoom":150,"libraryRoots":["C:\\a"]}"#;
        fs::write(&path, newer).unwrap();
        let (mut store, notice) = ShellStore::open(&path);
        assert_eq!(notice, Some(ShellNotice::NewerSchema { found: 9 }));
        assert_eq!(store.current().library_roots, [r"C:\a"]);
        let error = store.update(|prefs| prefs.interface_zoom = 90).unwrap_err();
        assert!(matches!(error, ShellSaveError::ReadOnly(_)));
        assert_eq!(fs::read(&path).unwrap(), newer);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_folder_in_place_of_the_file_is_unreadable_and_read_only() {
        let directory = scratch("unreadable");
        let path = directory.join(SHELL_PREFS_FILE);
        fs::create_dir_all(&path).unwrap();
        let (mut store, notice) = ShellStore::open(&path);
        assert!(matches!(notice, Some(ShellNotice::Unreadable { .. })));
        assert!(matches!(
            store.update(|prefs| prefs.interface_zoom = 90),
            Err(ShellSaveError::ReadOnly(ShellReadOnly::Unreadable))
        ));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_shell_file_sits_next_to_the_settings_file() {
        assert_eq!(
            shell_path_for(Path::new(
                r"C:\Users\x\AppData\Local\Marknexia\settings.json"
            )),
            Path::new(r"C:\Users\x\AppData\Local\Marknexia\rust-shell.json")
        );
    }
}
