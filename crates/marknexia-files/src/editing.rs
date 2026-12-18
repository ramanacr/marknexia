//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the file-system rules.
//!
//! Every write stays in the folder of the document that the user opened
//! (EDIT-8):
//!
//! 1. The path must pass the viewer's lexical path gate ([`GatedPath`]) and
//!    must be a drive path (`C:\...`). UNC, `\\?\` and `\\.\` paths, device
//!    names and alternate data streams are refused, as for local images
//!    (LIMG-5).
//! 2. No component from the volume root down to the target may be a reparse
//!    point (a junction, a symbolic link or a mount point), so a link can
//!    never lead a write to another place (EDIT-9).
//! 3. The target must be a regular file (or, for a new document, must not
//!    exist), never a folder, device or pipe.
//!
//! Saves replace the file atomically ([`write_atomically`]: a flushed
//! temporary file in the same folder, then `MoveFileExW` with
//! `MOVEFILE_REPLACE_EXISTING`). New documents and renames never replace an
//! existing file. Nothing here deletes a document.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use marknexia_core::editing::{MAX_EDIT_BYTES, NameError, check_file_name};

use crate::atomic_write::{rename_no_replace, write_atomically, write_new_atomically};
use crate::path::{GatedPath, PathError, PathVolume};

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
    /// A network (UNC) or device path: editing works on local drives only.
    NotLocal,
    /// This folder or file is a reparse point (junction, link).
    ReparsePoint(PathBuf),
    /// The name is not valid.
    Name(NameError),
    /// A file with the new name exists.
    Exists(PathBuf),
    /// The file is missing or is not a regular file.
    NotAFile,
    /// The file is read-only.
    ReadOnly,
    /// The text is larger than [`MAX_EDIT_BYTES`].
    TooLarge,
    Io(io::Error),
}

impl fmt::Display for EditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(_) => formatter.write_str("the path is not supported"),
            Self::NotLocal => formatter
                .write_str("only documents on a local drive can be edited (not a network path)"),
            Self::ReparsePoint(path) => write!(
                formatter,
                "{} is a link or junction, so the change could go to another folder",
                path.display()
            ),
            Self::Name(error) => write!(formatter, "{error}"),
            Self::Exists(path) => write!(
                formatter,
                "{} already exists",
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned()
                )
            ),
            Self::NotAFile => formatter.write_str("the document is missing or is not a file"),
            Self::ReadOnly => formatter.write_str("the file is read-only"),
            Self::TooLarge => write!(
                formatter,
                "the text is larger than the edit limit of {MAX_EDIT_BYTES} bytes"
            ),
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

/// Checks a path that the editor may write: the lexical gate, a local
/// drive, and no reparse point from the volume root down to the target.
/// The target itself may be missing (a new document); its folder must
/// exist.
///
/// # Errors
///
/// [`EditError`] for the first rule that fails.
pub fn check_edit_target(path: &Path) -> Result<(), EditError> {
    let text = path.to_str().ok_or(EditError::NotLocal)?;
    let gated = GatedPath::new(text).map_err(EditError::Unsupported)?;
    if !matches!(gated.volume(), PathVolume::Drive(_)) || text.starts_with('\\') {
        return Err(EditError::NotLocal);
    }
    let text = text.replace('/', "\\");
    let Some((volume, rest)) = text.split_at_checked(3) else {
        return Err(EditError::NotLocal);
    };
    if !volume.ends_with(":\\") {
        return Err(EditError::NotLocal);
    }
    let parts: Vec<&str> = rest.split('\\').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return Err(EditError::NotAFile);
    }
    let mut current = PathBuf::from(volume);
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(EditError::ReparsePoint(current));
                }
                let last = index + 1 == parts.len();
                if !last && !metadata.is_dir() {
                    return Err(EditError::NotAFile);
                }
            }
            // Only the target itself may be missing.
            Err(error) if error.kind() == io::ErrorKind::NotFound && index + 1 == parts.len() => {
                return Ok(());
            }
            Err(error) => return Err(EditError::Io(error)),
        }
    }
    Ok(())
}

/// Checks an existing document: [`check_edit_target`], and a regular file.
fn check_existing_file(path: &Path) -> Result<fs::Metadata, EditError> {
    check_edit_target(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(EditError::NotAFile);
    }
    Ok(metadata)
}

/// Reads a document for the editor: at most [`MAX_EDIT_BYTES`] + 1 bytes,
/// so the caller can tell that a file is too large.
///
/// # Errors
///
/// [`EditError`] when the path is not editable, or the I/O error.
pub fn read_document(path: &Path) -> Result<Vec<u8>, EditError> {
    check_existing_file(path)?;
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
/// change since the editor read the file), or the file is gone. The whole
/// content is compared, so a change that keeps the size and the time is
/// still found (EDIT-4).
///
/// # Errors
///
/// An I/O error other than "not found".
pub fn changed_on_disk(path: &Path, baseline: &[u8]) -> Result<bool, EditError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let expected = u64::try_from(baseline.len()).unwrap_or(u64::MAX);
            if metadata.len() != expected {
                return Ok(true);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(EditError::Io(error)),
    }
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
/// [`EditError`] when the path is not editable, is not a regular file, is
/// read-only, the bytes are too large, or the write fails. The file is
/// unchanged then.
pub fn save_document(path: &Path, bytes: &[u8]) -> Result<(), EditError> {
    if bytes.len() > MAX_EDIT_BYTES {
        return Err(EditError::TooLarge);
    }
    let metadata = check_existing_file(path)?;
    if is_read_only(&metadata) {
        return Err(EditError::ReadOnly);
    }
    write_atomically(path, bytes)?;
    Ok(())
}

/// Creates the document `name` in `folder` (the folder of the open
/// document) with `bytes`. An existing file is never replaced.
///
/// # Errors
///
/// [`EditError`] when the name is not valid, the folder is not editable,
/// the file exists, or the write fails.
pub fn create_document(folder: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, EditError> {
    check_file_name(name).map_err(EditError::Name)?;
    if bytes.len() > MAX_EDIT_BYTES {
        return Err(EditError::TooLarge);
    }
    check_edit_target(folder)?;
    if !fs::symlink_metadata(folder).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(EditError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "the folder does not exist",
        )));
    }
    let path = folder.join(name);
    check_edit_target(&path)?;
    if fs::symlink_metadata(&path).is_ok() {
        return Err(EditError::Exists(path));
    }
    match write_new_atomically(&path, bytes) {
        Ok(()) => Ok(path),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(EditError::Exists(path)),
        Err(error) => Err(EditError::Io(error)),
    }
}

/// Renames the document `from` to `new_name` in the same folder. An
/// existing file is never replaced; a change of letter case only is allowed.
///
/// # Errors
///
/// [`EditError`] when either path is not editable, `from` is not a regular
/// file, the name is not valid, a file with the new name exists, or the
/// rename fails.
pub fn rename_document(from: &Path, new_name: &str) -> Result<PathBuf, EditError> {
    check_file_name(new_name).map_err(EditError::Name)?;
    check_existing_file(from)?;
    let folder = from.parent().ok_or(EditError::NotAFile)?;
    let to = folder.join(new_name);
    check_edit_target(&to)?;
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

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(windows)]
    #[test]
    fn network_device_and_traversal_paths_are_refused() {
        for path in [
            r"\\server\share\a.md",
            r"\\?\C:\docs\a.md",
            r"\\.\pipe\a",
            r"\\?\UNC\server\share\a.md",
            r"C:\docs\..\a.md",
            r"C:\docs\CON",
            r"C:\docs\a.md:stream",
            "relative.md",
        ] {
            assert!(
                matches!(
                    check_edit_target(Path::new(path)),
                    Err(EditError::NotLocal | EditError::Unsupported(_))
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn a_missing_folder_or_a_file_as_folder_is_refused() {
        let root = scratch("target");
        fs::write(root.join("a.md"), "x").unwrap();
        assert!(check_edit_target(&root.join("a.md")).is_ok());
        assert!(check_edit_target(&root.join("new.md")).is_ok());
        assert!(check_edit_target(&root.join("missing").join("new.md")).is_err());
        assert!(matches!(
            check_edit_target(&root.join("a.md").join("b.md")),
            Err(EditError::NotAFile)
        ));
        assert!(matches!(read_document(&root), Err(EditError::NotAFile)));
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_on_the_path_is_refused() {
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
            assert!(matches!(
                check_edit_target(&link.join("a.md")),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(matches!(
                read_document(&link.join("a.md")),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(matches!(
                save_document(&link.join("a.md"), b"changed"),
                Err(EditError::ReparsePoint(_))
            ));
            assert_eq!(fs::read(outside.join("a.md")).unwrap(), b"x");
            assert!(matches!(
                create_document(&link, "b.md", b"y"),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(!outside.join("b.md").exists());
            assert!(matches!(
                rename_document(&link.join("a.md"), "c.md"),
                Err(EditError::ReparsePoint(_))
            ));
            assert!(outside.join("a.md").exists());
            // Removing a junction leaves its target alone.
            fs::remove_dir(&link).unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn a_save_replaces_the_file_atomically_and_keeps_encoding_and_line_endings() {
        let root = scratch("save");
        let path = root.join("doc.md");
        let original = b"\xEF\xBB\xBF# Title\n\nText\n".to_vec();
        fs::write(&path, &original).unwrap();
        let bytes = read_document(&path).unwrap();
        let decoded = decode_document(&bytes).unwrap();
        let edited = format!("{}More\r\n", editor_text(&decoded.text));
        let encoded = encode_document(&edited, decoded.encoding, decoded.line_ending);
        assert!(!changed_on_disk(&path, &bytes).unwrap());
        save_document(&path, &encoded).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"\xEF\xBB\xBF# Title\n\nText\nMore\n"
        );
        assert!(changed_on_disk(&path, &bytes).unwrap());
        // No temporary file is left behind.
        assert_eq!(names(&root), ["doc.md"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn utf16_files_round_trip_through_a_save() {
        let root = scratch("utf16");
        for (name, original) in [
            ("le.md", b"\xFF\xFE#\x00 \x00A\x00\r\x00\n\x00".to_vec()),
            ("be.md", b"\xFE\xFF\x00#\x00 \x00A\x00\n".to_vec()),
        ] {
            let path = root.join(name);
            fs::write(&path, &original).unwrap();
            let bytes = read_document(&path).unwrap();
            let decoded = decode_document(&bytes).unwrap();
            let unchanged = encode_document(
                &editor_text(&decoded.text),
                decoded.encoding,
                decoded.line_ending,
            );
            save_document(&path, &unchanged).unwrap();
            assert_eq!(fs::read(&path).unwrap(), original, "{name}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_external_change_of_the_same_size_is_found() {
        let root = scratch("conflict");
        let path = root.join("doc.md");
        fs::write(&path, b"abc").unwrap();
        let baseline = read_document(&path).unwrap();
        assert!(!changed_on_disk(&path, &baseline).unwrap());
        fs::write(&path, b"abd").unwrap();
        assert!(changed_on_disk(&path, &baseline).unwrap());
        fs::write(&path, b"abcd").unwrap();
        assert!(changed_on_disk(&path, &baseline).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(changed_on_disk(&path, &baseline).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_save_to_a_read_only_missing_or_oversized_target_is_refused() {
        let root = scratch("save-refused");
        let inside = root.join("ro.md");
        fs::write(&inside, "x").unwrap();
        let mut permissions = fs::metadata(&inside).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&inside, permissions.clone()).unwrap();
        assert!(matches!(
            save_document(&inside, b"y"),
            Err(EditError::ReadOnly)
        ));
        assert_eq!(fs::read(&inside).unwrap(), b"x");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&inside, permissions).unwrap();
        assert!(matches!(
            save_document(&root.join("missing.md"), b"y"),
            Err(EditError::Io(_))
        ));
        assert!(!root.join("missing.md").exists());
        let big = vec![b'a'; MAX_EDIT_BYTES + 1];
        assert!(matches!(
            save_document(&inside, &big),
            Err(EditError::TooLarge)
        ));
        assert_eq!(fs::read(&inside).unwrap(), b"x");
        assert!(matches!(
            save_document(&root, b"y"),
            Err(EditError::NotAFile)
        ));
        assert_eq!(names(&root), ["ro.md"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_new_document_never_replaces_a_file() {
        let root = scratch("create");
        let path = create_document(&root, "a.md", b"# a\n").unwrap();
        assert_eq!(path, root.join("a.md"));
        assert_eq!(fs::read(&path).unwrap(), b"# a\n");
        assert!(matches!(
            create_document(&root, "a.md", b"other"),
            Err(EditError::Exists(_))
        ));
        assert!(matches!(
            create_document(&root, "A.MD", b"other"),
            Err(EditError::Exists(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"# a\n");
        assert!(matches!(
            create_document(&root, "x\\y.md", b""),
            Err(EditError::Name(_))
        ));
        assert!(matches!(
            create_document(&root, "..", b""),
            Err(EditError::Name(_))
        ));
        assert!(matches!(
            create_document(&root, "con.md", b""),
            Err(EditError::Name(_))
        ));
        assert!(create_document(&root.join("missing"), "b.md", b"").is_err());
        assert_eq!(names(&root), ["a.md"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_rename_never_replaces_a_file_and_allows_a_case_change() {
        let root = scratch("rename");
        fs::write(root.join("a.md"), "a").unwrap();
        fs::write(root.join("b.md"), "b").unwrap();
        assert!(matches!(
            rename_document(&root.join("a.md"), "b.md"),
            Err(EditError::Exists(_))
        ));
        assert!(matches!(
            rename_document(&root.join("a.md"), "B.md"),
            Err(EditError::Exists(_))
        ));
        assert_eq!(fs::read(root.join("a.md")).unwrap(), b"a");
        assert_eq!(fs::read(root.join("b.md")).unwrap(), b"b");
        let renamed = rename_document(&root.join("a.md"), "c.md").unwrap();
        assert_eq!(renamed, root.join("c.md"));
        assert!(!root.join("a.md").exists());
        assert_eq!(fs::read(&renamed).unwrap(), b"a");
        let cased = rename_document(&renamed, "C.md").unwrap();
        assert!(names(&root).contains(&"C.md".to_owned()));
        assert_eq!(fs::read(&cased).unwrap(), b"a");
        assert!(matches!(
            rename_document(&cased, "x/y.md"),
            Err(EditError::Name(_))
        ));
        assert!(matches!(
            rename_document(&root.join("missing.md"), "z.md"),
            Err(EditError::Io(_))
        ));
        fs::remove_dir_all(&root).unwrap();
    }
}
