//! Local document images (.NET `Marknexia.Files.LocalAssetReader`).
//!
//! A rendered document's relative image (`![logo](icons/logo.png)`) is
//! requested by the page from its virtual origin. The broker decodes the
//! URL path once and hands the `/`-separated path relative to the
//! document's asset root (.NET `DocumentAssetContext.RootPath`) to
//! [`LocalAssetReader::read`]. The checks port the .NET reader:
//!
//! 1. the path has no `\`, NUL or control character (403);
//! 2. an empty path is 404; an extension outside [`content_type`] is 415;
//! 3. the candidate must lie lexically inside the root, and neither may be
//!    a UNC, device (`\\.\`) or verbatim (`\\?\`) path (403);
//! 4. no component from the volume root to the candidate may be a reparse
//!    point (junction, symbolic link, cloud placeholder) (403);
//! 5. a missing file or a folder is 404;
//! 6. the opened handle must be a disk file, at most
//!    [`MAX_ASSET_BYTES`] long (413), and its final path
//!    (`GetFinalPathNameByHandleW`) must lie inside the root's final path
//!    (403);
//! 7. other I/O failures are 404, with no file-system detail.
//!
//! Stricter than .NET: every component is also refused when it names a
//! reserved device (`CON`, `NUL`, `COM1`, ...), holds `:` (an alternate
//! data stream) or a wildcard, or ends in `.` or space; the read is
//! bounded even if the file grows after the size check; and containment
//! folds ASCII case only (see [`crate::path::CanonicalPath`]).
//!
//! The crate is portable and has no `unsafe` code, so the two handle
//! queries come from a [`HandleInspector`] supplied by the native caller.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use crate::path::{GatedPath, PathVolume, is_reserved_component};

/// .NET `LocalAssetReader.MaxAssetBytes` (32 MiB).
pub const MAX_ASSET_BYTES: u64 = 32 * 1024 * 1024;

/// One response for the WebView2 resource request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalAssetResponse {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl LocalAssetResponse {
    const fn empty(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            content_type: "text/plain; charset=utf-8",
            body: Vec::new(),
        }
    }

    /// 403: the request is outside what the document may read.
    #[must_use]
    pub const fn forbidden() -> Self {
        Self::empty(403, "Forbidden")
    }

    /// 404: no such file (also every I/O failure, without detail).
    #[must_use]
    pub const fn not_found() -> Self {
        Self::empty(404, "Not Found")
    }

    const fn unsupported_media_type() -> Self {
        Self::empty(415, "Unsupported Media Type")
    }

    const fn payload_too_large() -> Self {
        Self::empty(413, "Payload Too Large")
    }
}

/// Handle queries the portable reader cannot make without `unsafe` code.
pub trait HandleInspector {
    /// `GetFileType(handle) == FILE_TYPE_DISK`.
    fn is_disk_file(&self, file: &fs::File) -> bool;
    /// `GetFinalPathNameByHandleW` with a DOS volume name (`\\?\C:\...`),
    /// or `None` when Windows cannot name the handle that way.
    fn final_path(&self, file: &fs::File) -> Option<String>;
}

/// The .NET `ContentTypes` table: raster images and SVG. SVG is served as
/// `image/svg+xml` for `<img>` only (the broker grants image requests
/// only), where browsers never run its scripts; the response carries a
/// `sandbox` policy as defense in depth.
#[must_use]
pub fn content_type(relative_path: &str) -> Option<&'static str> {
    let name = relative_path.rsplit('/').next().unwrap_or_default();
    let extension = name.rfind('.').map(|index| &name[index + 1..])?;
    let extension = extension.to_ascii_lowercase();
    Some(match extension.as_str() {
        "apng" => "image/apng",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "jpeg" | "jpg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// Reads images below one immutable asset root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalAssetReader {
    root: PathBuf,
}

impl LocalAssetReader {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Serves `relative_path` (decoded once, `/`-separated, relative to the
    /// root). Blocks on file I/O: call it off the UI thread.
    #[must_use]
    pub fn read(&self, relative_path: &str, inspector: &dyn HandleInspector) -> LocalAssetResponse {
        if relative_path
            .chars()
            .any(|character| character == '\\' || character.is_control())
        {
            return LocalAssetResponse::forbidden();
        }
        let relative = relative_path.trim_start_matches('/');
        if relative.is_empty() {
            return LocalAssetResponse::not_found();
        }
        let Some(content_type) = content_type(relative) else {
            return LocalAssetResponse::unsupported_media_type();
        };
        let Some(root) = drive_root(&self.root) else {
            return LocalAssetResponse::forbidden();
        };
        // .NET `Path.GetFullPath(Path.Combine(root, relative))`: `.` and
        // `..` collapse lexically, and the result must stay in the root.
        let mut components: Vec<&str> = Vec::new();
        for component in relative.split('/') {
            match component {
                "" | "." => {}
                ".." => {
                    if components.pop().is_none() {
                        return LocalAssetResponse::forbidden();
                    }
                }
                name if !is_safe_component(name) => return LocalAssetResponse::forbidden(),
                name => components.push(name),
            }
        }
        if components.is_empty() {
            return LocalAssetResponse::not_found();
        }
        let mut candidate_text = root.text.clone();
        for component in &components {
            if !candidate_text.ends_with('\\') {
                candidate_text.push('\\');
            }
            candidate_text.push_str(component);
        }
        let within = GatedPath::new(&candidate_text)
            .is_ok_and(|candidate| drive_volume(&candidate) && candidate.is_within(&root.gated));
        if !within {
            return LocalAssetResponse::forbidden();
        }
        let candidate = PathBuf::from(&candidate_text);
        if has_reparse_point(&candidate_text) {
            return LocalAssetResponse::forbidden();
        }
        // .NET `File.Exists`: false for a folder or anything unreadable.
        if !fs::metadata(&candidate).is_ok_and(|metadata| metadata.is_file()) {
            return LocalAssetResponse::not_found();
        }
        let file = match open_shared_read(&candidate) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return LocalAssetResponse::forbidden();
            }
            Err(_) => return LocalAssetResponse::not_found(),
        };
        if !inspector.is_disk_file(&file) {
            return LocalAssetResponse::forbidden();
        }
        let Ok(metadata) = file.metadata() else {
            return LocalAssetResponse::not_found();
        };
        if !metadata.is_file() {
            return LocalAssetResponse::not_found();
        }
        if metadata.len() > MAX_ASSET_BYTES {
            return LocalAssetResponse::payload_too_large();
        }
        if !final_path_within_root(&file, &root.text, inspector) {
            return LocalAssetResponse::forbidden();
        }
        let mut body = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
        // The file may grow after the size check: read one byte past the
        // limit at most.
        match (&file).take(MAX_ASSET_BYTES + 1).read_to_end(&mut body) {
            Ok(_) if body.len() as u64 > MAX_ASSET_BYTES => LocalAssetResponse::payload_too_large(),
            Ok(_) => LocalAssetResponse {
                status: 200,
                reason: "OK",
                content_type,
                body,
            },
            Err(_) => LocalAssetResponse::not_found(),
        }
    }
}

struct DriveRoot {
    /// `C:\folder` (or `C:\` for a volume root), `\` separators.
    text: String,
    gated: GatedPath,
}

/// The root as an absolute drive path. A UNC, device or verbatim root is
/// refused (.NET `IsUncPath` on the candidate, which starts with the root).
fn drive_root(root: &Path) -> Option<DriveRoot> {
    let text = root.to_str()?.replace('/', "\\");
    if text.starts_with('\\') || !root.is_absolute() {
        return None;
    }
    let mut text = text.trim_end_matches('\\').to_owned();
    if text.len() == 2 {
        // `C:` is the volume root `C:\`.
        text.push('\\');
    }
    let gated = GatedPath::new(&text).ok().filter(drive_volume)?;
    Some(DriveRoot { text, gated })
}

fn drive_volume(path: &GatedPath) -> bool {
    matches!(path.volume(), PathVolume::Drive(_))
}

fn is_safe_component(name: &str) -> bool {
    !is_reserved_component(name)
        && !name
            .chars()
            .any(|character| matches!(character, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
}

/// .NET `HasReparsePointInPath`: every existing component from the volume
/// root down to the candidate is checked; the walk stops at the first one
/// that does not exist (the read then reports 404). A component that
/// cannot be inspected counts as a reparse point.
fn has_reparse_point(candidate: &str) -> bool {
    let Some((volume, rest)) = candidate.split_at_checked(3) else {
        return true;
    };
    let mut current = PathBuf::from(volume);
    for component in rest.split('\\').filter(|part| !part.is_empty()) {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return true;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        }
    }
    false
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// .NET `FileShare.Read` with `FileOptions.SequentialScan`.
fn open_shared_read(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    options.open(path)
}

/// A handle on the root folder for its final path (.NET
/// `OpenDirectoryHandle`: no access rights, full sharing, backup semantics).
fn open_root(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options
            .access_mode(0)
            .share_mode(0x7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    options.read(true);
    options.open(path)
}

/// .NET `IsFinalPathWithinRoot`: the opened file's final path lies inside
/// the root's final path, and neither is a UNC path.
fn final_path_within_root(file: &fs::File, root: &str, inspector: &dyn HandleInspector) -> bool {
    let final_drive_path = |text: Option<String>| {
        text.and_then(|text| GatedPath::new(&text).ok())
            .filter(drive_volume)
    };
    let Some(target) = final_drive_path(inspector.final_path(file)) else {
        return false;
    };
    let Some(root) = open_root(Path::new(root))
        .ok()
        .and_then(|handle| final_drive_path(inspector.final_path(&handle)))
    else {
        return false;
    };
    target.is_within(&root)
}

#[cfg(test)]
mod tests {
    use super::content_type;

    #[test]
    fn the_extension_table_matches_dotnet() {
        for (path, expected) in [
            ("a.apng", Some("image/apng")),
            ("a.AVIF", Some("image/avif")),
            ("dir/a.bmp", Some("image/bmp")),
            ("a.gif", Some("image/gif")),
            ("a.ico", Some("image/x-icon")),
            ("a.jpeg", Some("image/jpeg")),
            ("a.JPG", Some("image/jpeg")),
            ("a.png", Some("image/png")),
            ("a.svg", Some("image/svg+xml")),
            ("a.webp", Some("image/webp")),
            ("a.svgz", None),
            ("a.html", None),
            ("a.png.js", None),
            ("png", None),
            ("dir.png/a", None),
        ] {
            assert_eq!(content_type(path), expected, "{path}");
        }
    }
}
