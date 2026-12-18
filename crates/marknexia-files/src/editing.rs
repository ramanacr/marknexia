//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the file-system rules.
//!
//! Every write stays inside one of the library roots that the user chose:
//!
//! 1. The target must lie inside a root by the lexical path gate
//!    ([`GatedPath::is_within`]).
//! 2. No folder between the root and the target, and not the target itself,
//!    may be a reparse point (a junction, a symbolic link or a mount point),
//!    so a link inside a library folder cannot lead a write outside it.
//! 3. The canonical path of the deepest existing folder must still lie inside
//!    the canonical root.
//!
//! Saves replace the file atomically ([`write_atomically`]: a flushed
//! temporary file in the same folder, then a rename). New documents and
//! renames never replace an existing file. Nothing here deletes a file: the
//! shell moves a file to the Recycle Bin with the Windows shell.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use marknexia_core::editing::{MAX_EDIT_BYTES, NameError, check_file_name};

use crate::atomic_write::{rename_no_replace, write_atomically, write_new_atomically};
use crate::path::{GatedPath, PathError};

/// `FILE_ATTRIBUTE_REPARSE_POINT`.
#[cfg(windows)]
const REPARSE_POINT: u32 = 0x400;
/// `FILE_ATTRIBUTE_READONLY`.
#[cfg(windows)]
const READ_ONLY: u32 = 0x1;

/// Why a file operation was refused or failed.
#[derive(Debug)]
pub enum EditError {
    /// The path fails the lexical gate.
    Unsupported(PathError),
    /// The path is not inside any library root.
    OutsideRoots,
    /// This folder or file is a reparse point (junction, link).
    ReparsePoint(PathBuf),
    /// The canonical path leaves the root.
    Escapes,
    /// The name is not valid.
    Name(NameError),
    /// A file with the new name exists.
    Exists(PathBuf),
    /// The file is missing or is not a file.
    NotAFile,
    /// The file is read-only.
    ReadOnly,
    Io(io::Error),
}

impl fmt::Display for EditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(_) => formatter.write_str("the path is not supported"),
            Self::OutsideRoots => formatter.write_str(
                "the document is not inside a library folder or the open repository",
            ),
            Self::ReparsePoint(path) => write!(
                formatter,
                "{} is a link or junction, so the change could leave the library folder",
                path.display()
            ),
            Self::Escapes => formatter.write_str("the path leads outside the library folder"),
            Self::Name(error) => write!(formatter, "{error}"),
            Self::Exists(path) => write!(
                formatter,
                "{} already exists",
                path.file_name()
                    .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
            ),
            Self::NotAFile => formatter.write_str("the document is missing or is not a file"),
            Self::ReadOnly => formatter.write_str("the file is read-only"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for EditError {}

impl From<io::Error> for EditError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The deepest of `roots` that holds `path` by the lexical gate.
#[must_use]
pub fn containing_root<'a>(roots: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
    let target = GatedPath::new(path.to_str()?).ok()?;
    roots
        .iter()
        .filter_map(|root| {
            let gated = GatedPath::new(root.to_str()?).ok()?;
            target
                .is_within(&gated)
                .then(|| (gated.depth(), root.as_path()))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, root)| root)
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn is_read_only(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & READ_ONLY != 0
    }
    #[cfg(not(windows))]
    {
        metadata.permissions().readonly()
    }
}

/// Lower-case component texts of a canonical path, for comparison.
fn folded_components(path: &Path) -> Vec<String> {
    path.components()
        .filter(|component| !matches!(component, Component::CurDir))
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Checks that `path` (which may not exist yet) is inside one of `roots`,
/// with no reparse point below the root. Returns the root.
///
/// # Errors
///
/// [`EditError`] for the first rule that fails.
pub fn check_inside_roots(roots: &[PathBuf], path: &Path) -> Result<PathBuf, EditError> {
    let text = path.to_str().ok_or(EditError::OutsideRoots)?;
    GatedPath::new(text).map_err(EditError::Unsupported)?;
    let root = containing_root(roots, path)
        .ok_or(EditError::OutsideRoots)?
        .to_path_buf();
    // The parts below the root, from the root down to the target.
    let below: Vec<Component<'_>> = {
        let root_count = root.components().count();
        path.components().skip(root_count).collect()
    };
    if below.is_empty() {
        // The root itself is never a document.
        return Err(EditError::NotAFile);
    }
    let mut current = root.clone();
    let mut deepest_existing = root.clone();
    for component in below {
        match component {
            Component::Normal(part) => current.push(part),
            // The lexical gate removed `.` and `..` already; any other part
            // here would be a second root.
            _ => return Err(EditError::Escapes),
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(EditError::ReparsePoint(current));
                }
                if metadata.is_dir() {
                    deepest_existing.clone_from(&current);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(EditError::Io(error)),
        }
    }
    let canonical_root = fs::canonicalize(&root)?;
    let canonical = fs::canonicalize(&deepest_existing)?;
    let root_parts = folded_components(&canonical_root);
    let parts = folded_components(&canonical);
    if parts.len() < root_parts.len() || parts[..root_parts.len()] != root_parts[..] {
        return Err(EditError::Escapes);
    }
    Ok(root)
}

/// Reads a document for the editor: at most [`MAX_EDIT_BYTES`] + 1 bytes,
/// so the caller can tell that a file is too large.
///
/// # Errors
///
/// The I/O error, or [`EditError::NotAFile`].
pub fn read_document(path: &Path) -> Result<Vec<u8>, EditError> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(EditError::NotAFile);
    }
    let limit = u64::try_from(MAX_EDIT_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// True when the bytes on disk are not `baseline` any more (an external
/// change since the editor read the file), or the file is gone.
///
/// # Errors
///
/// An I/O error other than "not found".
pub fn changed_on_disk(path: &Path, baseline: &[u8]) -> Result<bool, EditError> {
    match read_document(path) {
        Ok(bytes) => Ok(bytes != baseline),
        Err(EditError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Saves `bytes` to the existing document `path` atomically.
///
/// # Errors
///
/// [`EditError`] when the path is not inside a root, is not a file, is
/// read-only, or the write fails. The file is unchanged then.
pub fn save_document(roots: &[PathBuf], path: &Path, bytes: &[u8]) -> Result<(), EditError> {
    check_inside_roots(roots, path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(EditError::NotAFile);
    }
    if is_read_only(&metadata) {
        return Err(EditError::ReadOnly);
    }
    write_atomically(path, bytes)?;
    Ok(())
}

/// Creates the document `name` in `folder` with `bytes`. An existing file is
/// never replaced.
///
/// # Errors
///
/// [`EditError`] when the name is not valid, the folder is not inside a
/// root, the file exists, or the write fails.
pub fn create_document(
    roots: &[PathBuf],
    folder: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<PathBuf, EditError> {
    check_file_name(name).map_err(EditError::Name)?;
    if !fs::metadata(folder).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(EditError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "the folder does not exist",
        )));
    }
    let path = folder.join(name);
    check_inside_roots(roots, &path)?;
    if fs::symlink_metadata(&path).is_ok() {
        return Err(EditError::Exists(path));
    }
    match write_new_atomically(&path, bytes) {
        Ok(()) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(EditError::Exists(path)),
        // A file system without hard links (FAT, exFAT): `create_new` still
        // never replaces a file.
        Err(_) if fs::symlink_metadata(&path).is_err() => {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        EditError::Exists(path.clone())
                    } else {
                        EditError::Io(error)
                    }
                })?;
            let written = file.write_all(bytes).and_then(|()| file.sync_all());
            if let Err(error) = written {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(EditError::Io(error));
            }
            Ok(path)
        }
        Err(error) => Err(EditError::Io(error)),
    }
}

/// Renames the document `from` to `new_name` in the same folder. An
/// existing file is never replaced; a change of letter case only is allowed.
///
/// # Errors
///
/// [`EditError`] when either path is not inside a root, `from` is not a
/// file, the name is not valid, a file with the new name exists, or the
/// rename fails.
pub fn rename_document(
    roots: &[PathBuf],
    from: &Path,
    new_name: &str,
) -> Result<PathBuf, EditError> {
    check_file_name(new_name).map_err(EditError::Name)?;
    check_inside_roots(roots, from)?;
    let metadata = fs::symlink_metadata(from)?;
    if !metadata.is_file() {
        return Err(EditError::NotAFile);
    }
    let folder = from.parent().ok_or(EditError::NotAFile)?;
    let to = folder.join(new_name);
    check_inside_roots(roots, &to)?;
    let same_file = from
        .file_name()
        .is_some_and(|old| old.to_string_lossy().to_lowercase() == new_name.to_lowercase());
    if same_file {
        if from.file_name().is_some_and(|old| old == new_name) {
            return Ok(to);
        }
        // Only the letter case changes: the same directory entry.
        fs::rename(from, &to)?;
        return Ok(to);
    }
    if fs::symlink_metadata(&to).is_ok() {
        return Err(EditError::Exists(to));
    }
    match rename_no_replace(from, &to) {
        Ok(()) => Ok(to),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(EditError::Exists(to)),
        // No hard links on this file system: the target was checked above.
        Err(_) if fs::symlink_metadata(&to).is_err() && fs::symlink_metadata(from).is_ok() => {
            fs::rename(from, &to)?;
            Ok(to)
        }
        Err(error) => Err(EditError::Io(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic_write::unique_suffix;
    use marknexia_core::editing::{decode_document, editor_text, encode_document};

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("marknexia-edit-{name}-{}", unique_suffix()));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn only_paths_inside_a_root_pass() {
        let root = scratch("roots");
        let roots = vec![root.clone()];
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("a.md"), "x").unwrap();
        assert_eq!(
            check_inside_roots(&roots, &root.join("sub").join("a.md")).unwrap(),
            root
        );
        // A file that does not exist yet, in an existing folder.
        assert!(check_inside_roots(&roots, &root.join("sub").join("new.md")).is_ok());
        assert!(matches!(
            check_inside_roots(&roots, &root),
            Err(EditError::NotAFile)
        ));
        let outside = root.parent().unwrap().join("elsewhere.md");
        assert!(matches!(
            check_inside_roots(&roots, &outside),
            Err(EditError::OutsideRoots)
        ));
        // A `..` escape is refused by the gate or the containment rule.
        let escape = PathBuf::from(format!("{}\\sub\\..\\..\\x.md", root.display()));
        assert!(matches!(
            check_inside_roots(&roots, &escape),
            Err(EditError::OutsideRoots | EditError::Unsupported(_) | EditError::Escapes)
        ));
        // A sibling folder that shares the name prefix is not inside.
        let sibling = PathBuf::from(format!("{}-old\\a.md", root.display()));
        assert!(matches!(
            check_inside_roots(&roots, &sibling),
            Err(EditError::OutsideRoots)
        ));
        assert!(matches!(
            check_inside_roots(&[], &root.join("a.md")),
            Err(EditError::OutsideRoots)
        ));
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_below_the_root_is_refused() {
        let root = scratch("junction");
        let outside = scratch("junction-target");
        fs::write(outside.join("a.md"), "x").unwrap();
        let link = root.join("link");
        // `mklink /J` needs no privilege (a symbolic link would).
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|output| output.status.success());
        if made {
            let roots = vec![root.clone()];
            assert!(matches!(
                check_inside_roots(&roots, &link.join("a.md")),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(matches!(
                save_document(&roots, &link.join("a.md"), b"changed"),
                Err(EditError::ReparsePoint(_))
            ));
            assert_eq!(fs::read(outside.join("a.md")).unwrap(), b"x");
            assert!(matches!(
                create_document(&roots, &link, "b.md", b"y"),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(!outside.join("b.md").exists());
            // Removing a junction leaves its target alone.
            fs::remove_dir(&link).unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn a_save_replaces_the_file_atomically_and_keeps_encoding_and_line_endings() {
        let root = scratch("save");
        let roots = vec![root.clone()];
        let path = root.join("doc.md");
        let original = b"\xEF\xBB\xBF# Title\n\nText\n".to_vec();
        fs::write(&path, &original).unwrap();
        let bytes = read_document(&path).unwrap();
        let decoded = decode_document(&bytes).unwrap();
        let edited = format!("{}More\r\n", editor_text(&decoded.text));
        let encoded = encode_document(&edited, decoded.encoding, decoded.line_ending);
        assert!(!changed_on_disk(&path, &bytes).unwrap());
        save_document(&roots, &path, &encoded).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"\xEF\xBB\xBF# Title\n\nText\nMore\n"
        );
        assert!(changed_on_disk(&path, &bytes).unwrap());
        // No temporary file is left behind.
        let names: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["doc.md"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_save_outside_the_roots_or_to_a_read_only_file_is_refused() {
        let root = scratch("save-refused");
        let other = scratch("save-other");
        let path = other.join("doc.md");
        fs::write(&path, "x").unwrap();
        assert!(matches!(
            save_document(&[root.clone()], &path, b"y"),
            Err(EditError::OutsideRoots)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"x");
        let inside = root.join("ro.md");
        fs::write(&inside, "x").unwrap();
        let mut permissions = fs::metadata(&inside).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&inside, permissions.clone()).unwrap();
        assert!(matches!(
            save_document(&[root.clone()], &inside, b"y"),
            Err(EditError::ReadOnly)
        ));
        assert_eq!(fs::read(&inside).unwrap(), b"x");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&inside, permissions).unwrap();
        assert!(matches!(
            save_document(&[root.clone()], &root.join("missing.md"), b"y"),
            Err(EditError::Io(_))
        ));
        assert!(changed_on_disk(&root.join("missing.md"), b"").unwrap());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn a_new_document_never_replaces_a_file() {
        let root = scratch("create");
        let roots = vec![root.clone()];
        let path = create_document(&roots, &root, "a.md", b"# a\n").unwrap();
        assert_eq!(path, root.join("a.md"));
        assert_eq!(fs::read(&path).unwrap(), b"# a\n");
        assert!(matches!(
            create_document(&roots, &root, "a.md", b"other"),
            Err(EditError::Exists(_))
        ));
        assert!(matches!(
            create_document(&roots, &root, "A.MD", b"other"),
            Err(EditError::Exists(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"# a\n");
        assert!(matches!(
            create_document(&roots, &root, "x\\y.md", b""),
            Err(EditError::Name(_))
        ));
        assert!(matches!(
            create_document(&roots, &root, "con.md", b""),
            Err(EditError::Name(_))
        ));
        assert!(create_document(&roots, &root.join("missing"), "b.md", b"").is_err());
        let other = scratch("create-other");
        assert!(matches!(
            create_document(&roots, &other, "b.md", b""),
            Err(EditError::OutsideRoots)
        ));
        assert!(!other.join("b.md").exists());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn a_rename_never_replaces_a_file_and_allows_a_case_change() {
        let root = scratch("rename");
        let roots = vec![root.clone()];
        fs::write(root.join("a.md"), "a").unwrap();
        fs::write(root.join("b.md"), "b").unwrap();
        assert!(matches!(
            rename_document(&roots, &root.join("a.md"), "b.md"),
            Err(EditError::Exists(_))
        ));
        assert!(matches!(
            rename_document(&roots, &root.join("a.md"), "B.md"),
            Err(EditError::Exists(_))
        ));
        assert_eq!(fs::read(root.join("a.md")).unwrap(), b"a");
        assert_eq!(fs::read(root.join("b.md")).unwrap(), b"b");
        let renamed = rename_document(&roots, &root.join("a.md"), "c.md").unwrap();
        assert_eq!(renamed, root.join("c.md"));
        assert!(!root.join("a.md").exists());
        assert_eq!(fs::read(&renamed).unwrap(), b"a");
        let cased = rename_document(&roots, &renamed, "C.md").unwrap();
        let names: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"C.md".to_owned()), "{names:?}");
        assert_eq!(fs::read(&cased).unwrap(), b"a");
        assert!(matches!(
            rename_document(&roots, &cased, "x/y.md"),
            Err(EditError::Name(_))
        ));
        assert!(matches!(
            rename_document(&roots, &root.join("missing.md"), "z.md"),
            Err(EditError::Io(_))
        ));
        fs::remove_dir_all(&root).unwrap();
    }
}
