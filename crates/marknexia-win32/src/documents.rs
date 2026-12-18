//! Document opening: startup paths, safe bounded reads, .NET-compatible
//! decoding, bounded off-thread rendering, and stale-result discard. The only
//! OS call is the handle-type check in [`read_source`]; no HWND or COM.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fmt, fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use marknexia_core::contracts::AppTheme;
use marknexia_core::reading::ReadingPreferences;
use marknexia_files::{
    bounded_read::{BoundedReadError, BoundedReader},
    path::GatedPath,
    repository::detect_repository_root,
};
use marknexia_rendering::{PageIdentity, PageKind, RenderContext, RenderError, Renderer};
use marknexia_webview::policy::HostDocument;

use crate::{chrome_model::OutlineEntry, doc_details::DocumentDetails, tabs::TabId};

/// Paths to open from the command line (arguments after the program name).
/// Every non-empty argument is a path; one leading `--` separator is dropped.
/// `file:///` and `file://` arguments are converted like the .NET
/// `PathCanonicalizer` (prefix removed, percent-decoded, `/` to `\`).
/// Relative paths resolve against the current directory.
#[must_use]
pub fn startup_paths<I>(arguments: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = OsString>,
{
    let mut separator_seen = false;
    arguments
        .into_iter()
        .filter(|argument| {
            if !separator_seen && argument == "--" {
                separator_seen = true;
                return false;
            }
            !argument.is_empty()
        })
        .map(|argument| {
            let path = file_uri_path(&argument).unwrap_or_else(|| PathBuf::from(argument));
            std::path::absolute(&path).unwrap_or(path)
        })
        .collect()
}

/// .NET `PathCanonicalizer.CanonicalizePath` file-URI handling.
fn file_uri_path(argument: &OsString) -> Option<PathBuf> {
    let text = argument.to_str()?;
    let prefix = text
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("file:///"))
        .map(|_| 8)
        .or_else(|| {
            text.get(..7)
                .filter(|p| p.eq_ignore_ascii_case("file://"))
                .map(|_| 7)
        })?;
    Some(PathBuf::from(
        percent_decode(&text[prefix..]).replace('/', "\\"),
    ))
}

/// `Uri.UnescapeDataString`: `%XX` escapes decode to bytes (UTF-8); a `%`
/// not followed by two hex digits stays literal.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |byte: u8| char::from(byte).to_digit(16);
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex),
                bytes.get(index + 2).copied().and_then(hex),
            )
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Tab title for a document: its file name.
#[must_use]
pub fn tab_title(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The encoding `decode_source` detected (.NET `FileService.DecodeBytes`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Be,
    Latin1,
}

/// .NET `FileService.DecodeBytes`, including its quirks:
/// - a UTF-8 BOM is stripped and the rest decoded with replacement;
/// - `FF FE` always means UTF-16 LE (the UTF-32 LE branch is unreachable
///   in .NET because the UTF-16 LE check runs first);
/// - `00 00 FE FF` is labelled UTF-32 BE but decoded with little-endian
///   `Encoding.UTF32`, exactly as .NET does;
/// - otherwise strict UTF-8, falling back to Latin-1.
///
/// Invalid UTF-16/UTF-32 code units become U+FFFD, like .NET's decoders.
#[must_use]
pub fn decode_source(bytes: &[u8]) -> (String, SourceEncoding) {
    if bytes.is_empty() {
        return (String::new(), SourceEncoding::Utf8);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (
            String::from_utf8_lossy(rest).into_owned(),
            SourceEncoding::Utf8Bom,
        );
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return (
            decode_utf16(rest, u16::from_le_bytes),
            SourceEncoding::Utf16Le,
        );
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return (
            decode_utf16(rest, u16::from_be_bytes),
            SourceEncoding::Utf16Be,
        );
    }
    if let Some(rest) = bytes.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        return (decode_utf32_le(rest), SourceEncoding::Utf32Be);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), SourceEncoding::Utf8),
        Err(_) => (
            bytes.iter().copied().map(char::from).collect(),
            SourceEncoding::Latin1,
        ),
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let mut text: String = char::decode_utf16(pairs.iter().map(|pair| unit(*pair)))
        .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    if !rest.is_empty() {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

fn decode_utf32_le(bytes: &[u8]) -> String {
    let (quads, rest) = bytes.as_chunks::<4>();
    let mut text: String = quads
        .iter()
        .map(|quad| {
            char::from_u32(u32::from_le_bytes(*quad)).unwrap_or(char::REPLACEMENT_CHARACTER)
        })
        .collect();
    if !rest.is_empty() {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenError {
    NotFound,
    /// Not a regular disk file on a drive or UNC share: device namespaces
    /// (`\\.\`, `\\?\GLOBALROOT`, other `\\?\` forms), pipes and mailslots,
    /// reserved device names, alternate data streams and non-disk handles
    /// are refused, before opening and again on the handle's final path.
    UnsupportedPath,
    Io(String),
    Render(RenderError),
    Identity(String),
    Display(String),
    /// The render worker panicked; only this document failed.
    Panicked,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("the file does not exist"),
            Self::UnsupportedPath => f.write_str(
                "only files on a drive letter or a network share can be opened \
                 (folder-mounted volumes without a drive letter are not supported)",
            ),
            Self::Io(error) => write!(f, "the file could not be read ({error})"),
            Self::Render(error) => error.fmt(f),
            Self::Identity(error) => write!(f, "no page identity ({error})"),
            Self::Display(error) => write!(f, "the page cannot be displayed ({error})"),
            Self::Panicked => f.write_str("rendering failed unexpectedly"),
        }
    }
}

/// `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`: a named-pipe server
/// reached through a path can at most identify, never impersonate, us. std
/// adds `SECURITY_SQOS_PRESENT` whenever QoS flags are set.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
/// `FILE_FLAG_SEQUENTIAL_SCAN`, as .NET `FileOptions.SequentialScan`.
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;

/// The lexical gate for a document path, applied to the requested path and
/// to the opened handle's final path: [`GatedPath::new`] (drive paths and
/// UNC share paths, as .NET allows; device namespaces, pipes, mailslots,
/// `IPC$`, explicit WebDAV forms, `.`/`..` components, reserved device
/// names, alternate data streams, wildcard and control characters are
/// refused). .NET would pass the explicit WebDAV forms (`@SSL` / `@port`
/// servers, the `DavWWWRoot` share) to the WebDAV redirector; refusing them
/// is a deliberate decision. The refusal is partial: when SMB fails, the
/// WebClient service may still send an ordinary share over WebDAV.
///
/// Opening a UNC path contacts the remote server (SMB, or WebDAV through
/// the WebClient fallback) and can block until the network times out; documents
/// are opened on render workers, never on the UI thread.
pub fn check_document_path(text: &str) -> Result<(), OpenError> {
    GatedPath::new(text)
        .map(drop)
        .map_err(|_| OpenError::UnsupportedPath)
}

/// Metadata of a file or folder, read through a handle opened for
/// attributes only with identification-only QoS (so a path that reaches a
/// named pipe can never be used to impersonate this process). Follows
/// symbolic links, like `fs::metadata`. Gate the path first; call off the UI
/// thread (a UNC path can block).
///
/// # Errors
///
/// The open or metadata error.
pub fn probe_metadata(path: &Path) -> std::io::Result<fs::Metadata> {
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// `FILE_READ_ATTRIBUTES`: metadata only, no data access.
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        /// `FILE_FLAG_BACKUP_SEMANTICS`: needed to open a folder.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const SHARE_ALL: u32 = 0x7;
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    options.read(true);
    options.open(path)?.metadata()
}

/// [`probe_metadata`] says `path` is a regular file.
#[must_use]
pub fn probe_is_file(path: &Path) -> bool {
    probe_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// [`probe_metadata`] says `path` is a folder.
#[must_use]
pub fn probe_is_dir(path: &Path) -> bool {
    probe_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The link resolver's file probe (.NET `FileService.FileExists`): `path`
/// passes the document path gate and opens, for attributes only and with
/// identification-only QoS, as a regular disk file. With `root`, the opened
/// handle must also lie inside the opened root (`GetFinalPathNameByHandleW`
/// on both, compared component-wise with the ASCII-only case fold of
/// `GatedPath::is_within`), so a reparse point inside the repository cannot
/// lead outside it (`compat/decisions/navigation-probe-order.md`, "native
/// file adapter"). Call off the UI thread.
#[must_use]
pub fn probe_document_file(path: &Path, root: Option<&Path>) -> bool {
    if path
        .to_str()
        .is_none_or(|text| check_document_path(text).is_err())
    {
        return false;
    }
    let Ok(file) = open_for_attributes(path) else {
        return false;
    };
    if !is_disk_file(&file) || !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let Some(root) = root else {
        return true;
    };
    let Some(target) = final_path(&file).and_then(|text| GatedPath::new(&text).ok()) else {
        return false;
    };
    let root = root
        .to_str()
        .filter(|text| check_document_path(text).is_ok())
        .and_then(|_| open_for_attributes(root).ok())
        .and_then(|handle| final_path(&handle))
        .and_then(|text| GatedPath::new(&text).ok());
    root.is_some_and(|root| target.is_within(&root))
}

/// A handle for attributes only (files and folders), as `probe_metadata`.
fn open_for_attributes(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const SHARE_ALL: u32 = 0x7;
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    options.read(true);
    options.open(path)
}

/// Reads a Markdown source like .NET `FileService.ReadTextAsync`, with
/// stricter checks on what may be opened:
/// - the path passes [`check_document_path`] (drive and UNC share paths);
/// - the handle is opened for reading with identification-only QoS and
///   must be a disk file (`GetFileType == FILE_TYPE_DISK`), a regular file,
///   and have a final path (`GetFinalPathNameByHandleW`) that again passes
///   [`check_document_path`], so a reparse point cannot lead to a pipe or
///   device namespace. .NET `FileStream` also refuses non-disk handles for
///   ordinary paths (`NotSupported_FileStreamOnNonFiles`), and `File.Exists`
///   excludes devices and directories;
/// - the size is checked with `check_size` (the renderer's
///   `check_source_size`) before reading, the read is bounded by `limit`
///   (the file may grow after the check), and an over-limit read reports the
///   file's current size;
/// - the bytes are decoded by [`decode_source`].
pub fn read_source(
    path: &Path,
    check_size: impl Fn(u64) -> Result<(), RenderError>,
    limit: u64,
) -> Result<String, OpenError> {
    read_source_with_facts(path, check_size, limit).map(|(text, _)| text)
}

/// What the opened file said about itself while it was read: its size and
/// its last-modified time, from the same handle the bytes came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceFacts {
    pub size_bytes: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// [`read_source`] with the file's [`SourceFacts`].
pub fn read_source_with_facts(
    path: &Path,
    check_size: impl Fn(u64) -> Result<(), RenderError>,
    limit: u64,
) -> Result<(String, SourceFacts), OpenError> {
    let text = path.to_str().ok_or(OpenError::UnsupportedPath)?;
    check_document_path(text)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    let file = options.open(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => OpenError::NotFound,
        // Opening a directory as a file is refused by Windows; report it as
        // the unsupported target it is, not as an I/O failure.
        _ if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) => {
            OpenError::UnsupportedPath
        }
        _ => OpenError::Io(error.kind().to_string()),
    })?;
    if !is_disk_file(&file) {
        return Err(OpenError::UnsupportedPath);
    }
    let metadata = file
        .metadata()
        .map_err(|error| OpenError::Io(error.kind().to_string()))?;
    if !metadata.is_file() {
        return Err(OpenError::UnsupportedPath);
    }
    let final_path = final_path(&file).ok_or(OpenError::UnsupportedPath)?;
    check_document_path(&final_path)?;
    check_size(metadata.len()).map_err(OpenError::Render)?;
    let bytes = BoundedReader::new(usize::try_from(limit).unwrap_or(usize::MAX))
        .read_from(&file)
        .map_err(|error| match error {
            BoundedReadError::TooLarge => {
                let current = file.metadata().map_or(0, |metadata| metadata.len());
                OpenError::Render(RenderError::SourceTooLarge {
                    // The file grew past the limit during the read.
                    size_bytes: current.max(limit.saturating_add(1)),
                    maximum_bytes: limit,
                })
            }
            BoundedReadError::Io => OpenError::Io("read failed".to_owned()),
        })?;
    let facts = SourceFacts {
        size_bytes: metadata.len(),
        modified: metadata.modified().ok(),
    };
    Ok((decode_source(&bytes).0, facts))
}

#[cfg(windows)]
#[allow(unsafe_code)] // One handle-type query on a handle this function owns.
fn is_disk_file(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_TYPE_DISK, GetFileType},
    };
    // SAFETY: the handle belongs to `file`, which outlives this call;
    // GetFileType only queries it.
    unsafe { GetFileType(HANDLE(file.as_raw_handle())) == FILE_TYPE_DISK }
}

/// The opened file's normalized DOS-volume final path (`\\?\C:\...` or
/// `\\?\UNC\server\share\...`), or `None` when Windows cannot name it that
/// way (the file is then refused).
#[cfg(windows)]
#[allow(unsafe_code)] // One path query on a handle this function owns.
fn final_path(file: &fs::File) -> Option<String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW,
            VOLUME_NAME_DOS,
        },
    };
    let handle = HANDLE(file.as_raw_handle());
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0);
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: the handle belongs to `file`, which outlives this call, and
        // the buffer is writable for its full length.
        let length = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, flags) } as usize;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            return String::from_utf16(&buffer[..length]).ok();
        }
        // Too small: `length` is the required size including the NUL.
        if length > 64 * 1024 {
            return None;
        }
        buffer.resize(length + 1, 0);
    }
}

#[cfg(not(windows))]
fn is_disk_file(_file: &fs::File) -> bool {
    true
}

#[cfg(not(windows))]
fn final_path(_file: &fs::File) -> Option<String> {
    None
}

/// Reads, renders and builds the hosted page for one file. Runs on a render
/// worker: the page (up to 128 MiB) is assembled here, never on the UI
/// thread, and only the `Send` `HostDocument` goes back.
pub fn build_document(
    job: &RenderJob,
    identity: impl FnOnce() -> Result<PageIdentity, String>,
) -> Result<HostDocument, OpenError> {
    build_document_with_outline(job, identity).map(|(document, _)| document)
}

/// [`build_document`] plus the document's headings for the sidebar outline
/// (.NET `RenderedDocument.Headings`).
pub fn build_document_with_outline(
    job: &RenderJob,
    identity: impl FnOnce() -> Result<PageIdentity, String>,
) -> Result<(HostDocument, Vec<OutlineEntry>), OpenError> {
    build_document_full(job, identity).map(|built| (built.document, built.outline))
}

/// A rendered file: the hosted page, the headings for the sidebar outline,
/// and the facts for the status bar and the Document details dialog (none
/// for a page the shell wrote itself).
pub struct BuiltDocument {
    pub document: HostDocument,
    pub outline: Vec<OutlineEntry>,
    pub details: Option<DocumentDetails>,
}

/// [`build_document_with_outline`] plus the document's [`DocumentDetails`].
/// The statistics are one more pass over the source on this worker, after
/// the render and before the source is dropped; they stop when the job is
/// cancelled.
pub fn build_document_full(
    job: &RenderJob,
    identity: impl FnOnce() -> Result<PageIdentity, String>,
) -> Result<BuiltDocument, OpenError> {
    let identity = identity().map_err(OpenError::Identity)?;
    let renderer = Renderer::new();
    let (source, facts) = match (&job.builtin, &job.edited) {
        (Some(markdown), _) => (markdown.clone(), None),
        // EDIT-7: the editor's text goes through the same renderer and
        // sanitizer as the file; it has no file facts until it is saved.
        (None, Some(text)) => {
            renderer
                .check_source_size(u64::try_from(text.len()).unwrap_or(u64::MAX))
                .map_err(OpenError::Render)?;
            (text.clone(), None)
        }
        (None, None) => {
            let (source, facts) = read_source_with_facts(
                &job.path,
                |size| renderer.check_source_size(size),
                renderer.limits().max_source_bytes,
            )?;
            (source, Some(facts))
        }
    };
    let mut context = RenderContext::new(job.theme, identity);
    // .NET `DocumentAssetContext`: the page's `<base href>` names the
    // document's folder below its asset root, and relative images are read
    // from disk below that root. A shell page has no folder and no images.
    let asset_context = job
        .builtin
        .is_none()
        .then(|| document_asset_context(&job.path, job.asset_root_hint.as_deref()))
        .flatten();
    if let Some((_, directory)) = &asset_context {
        context.document_directory.clone_from(directory);
    }
    // The .NET `AllowRemoteAssets` setting selects the sanitizer's
    // `RemoteImagePolicy` (`AllowHttps` or `Blank`).
    context.allow_remote_assets = job.allow_remote_assets;
    // Rust edition only: the "Render text diagrams" setting (TDG-8).
    context.enable_text_diagrams = job.render_text_diagrams;
    // Rust edition only: the reading preferences (RP-2 to RP-6).
    context.reading = job.reading;
    // Rust edition only (UI revamp P5): the shell's own pages get their
    // `data-page` attribute; a document page is unchanged.
    context.page = job.page;
    // Closing the tab or starting a newer render for it sets the job's flag;
    // the render then stops at its next poll (between stages, inside the
    // sanitizer and inside highlighting) instead of finishing for nothing.
    let cancelled = || job.cancelled.load(Ordering::Acquire);
    let rendered = renderer
        .render_cancellable(&source, &context, &cancelled)
        .map_err(OpenError::Render)?;
    let details = facts.and_then(|facts| {
        marknexia_markdown::stats::analyze_cancellable(&source, &cancelled)
            .map(|stats| DocumentDetails::new(&job.path, facts.size_bytes, facts.modified, stats))
    });
    drop(source);
    let outline = rendered
        .headings()
        .iter()
        .map(|heading| OutlineEntry {
            text: heading.text.as_str().to_owned(),
            slug: heading.slug_id.as_str().to_owned(),
            level: heading.level,
        })
        .collect();
    HostDocument::from_rendered(
        job.tab_id,
        1,
        &job.title,
        rendered,
        &identity,
        job.allow_remote_assets,
    )
    .map(|document| match asset_context {
        Some((root, _)) => document.with_local_images(root),
        None => document,
    })
    .map(|document| BuiltDocument {
        document,
        outline,
        details,
    })
    .map_err(|error| OpenError::Display(format!("{error:?}")))
}

/// .NET `DocumentAssetContext.Create` with `ResolveRepositoryRootForDocument`:
/// the asset root is the open library folder or repository (`hint`) when
/// it holds the document, else the detected repository root, else the
/// document folder's parent (so a sibling folder reached with one `../`
/// loads). Returns the root and the document folder relative to it, `/`-
/// separated (empty at the root). `None` when the folder is not inside the
/// root or cannot be named in a URL path; the page then has no local
/// images. Runs on the render worker (repository detection reads the disk).
#[must_use]
pub fn document_asset_context(path: &Path, hint: Option<&Path>) -> Option<(PathBuf, String)> {
    let directory = path.parent().filter(|directory| directory.is_absolute())?;
    let root = hint
        .filter(|root| crate::chrome_model::reveal_allowed(path, Some(root)))
        .map(Path::to_path_buf)
        .or_else(|| {
            path.to_str()
                .and_then(|text| detect_repository_root(text).ok().flatten())
        })
        .unwrap_or_else(|| directory.parent().unwrap_or(directory).to_path_buf());
    let directory_text = directory.to_str()?.replace('/', "\\");
    let root_text = root.to_str()?.replace('/', "\\");
    let directory_text = directory_text.trim_end_matches('\\');
    let root_text = root_text.trim_end_matches('\\');
    let relative = if directory_text.eq_ignore_ascii_case(root_text) {
        String::new()
    } else {
        let head = directory_text.get(..root_text.len())?;
        let rest = directory_text.get(root_text.len()..)?.strip_prefix('\\')?;
        if !head.eq_ignore_ascii_case(root_text) {
            return None;
        }
        rest.replace('\\', "/")
    };
    // `RenderContext::document_directory` refuses these segments.
    if !relative.is_empty()
        && relative.split('/').any(|segment| {
            segment.is_empty() || segment == "." || segment == ".." || segment.contains(':')
        })
    {
        return None;
    }
    Some((root, relative))
}

/// The start page (.NET `WelcomePanel`, shown while no document is open):
/// the product name, the tagline, the description and how to begin. It is
/// Markdown rendered like any document, so it has the document template,
/// its stylesheet and the theme (light, dark, high contrast), and passes
/// the sanitizer and the page policy.
pub const WELCOME_MARKDOWN: &str = "\
# Marknexia

**Read. Explore. Understand.**

GitHub-style Markdown. Native on Windows.

Open a file or folder to begin:

- **Open** (Ctrl+O) opens a Markdown file.
- **Folder** (Ctrl+Shift+O) opens a repository; its files appear in the sidebar.
- Drop a Markdown file or a folder on the window.

Your recent files are in the sidebar, under **Recent files**.
";

/// The most recent documents and favorites the home page lists (COL-6).
pub const HOME_LIST_LIMIT: usize = 8;

/// The fragment prefix of the home page's actions. The page is the shell's
/// own Markdown: its links are same-page anchors that no heading uses, and
/// the shell runs the action instead of scrolling (COL-6).
const HOME_LINK_PREFIX: &str = "mx-home-";

/// An action link of the home page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HomeLink {
    OpenFile,
    OpenFolder,
    /// Collections, showing all recent documents.
    Library,
    /// Collections, showing the favorites.
    Favorites,
    /// The recent document at this position of the page's list.
    Recent(usize),
    /// The favorite at this position of the page's list.
    Favorite(usize),
    /// The handbook (Rust edition only, HELP-1).
    Handbook,
}

impl HomeLink {
    /// The fragment (without `#`) of the link.
    #[must_use]
    pub fn fragment(self) -> String {
        match self {
            Self::OpenFile => format!("{HOME_LINK_PREFIX}open-file"),
            Self::OpenFolder => format!("{HOME_LINK_PREFIX}open-folder"),
            Self::Library => format!("{HOME_LINK_PREFIX}collections"),
            Self::Favorites => format!("{HOME_LINK_PREFIX}favorites"),
            Self::Recent(index) => format!("{HOME_LINK_PREFIX}recent-{index}"),
            Self::Favorite(index) => format!("{HOME_LINK_PREFIX}favorite-{index}"),
            Self::Handbook => format!("{HOME_LINK_PREFIX}handbook"),
        }
    }

    /// The action of a link's `href` on the home page, `None` for any other
    /// link. Only the exact forms of [`Self::fragment`] are accepted.
    #[must_use]
    pub fn parse(href: &str) -> Option<Self> {
        let name = href.strip_prefix('#')?.strip_prefix(HOME_LINK_PREFIX)?;
        let index = |text: &str| -> Option<usize> {
            if text.is_empty()
                || text.len() > 3
                || !text.bytes().all(|byte| byte.is_ascii_digit())
                || (text.len() > 1 && text.starts_with('0'))
            {
                return None;
            }
            text.parse().ok().filter(|index| *index < HOME_LIST_LIMIT)
        };
        match name {
            "open-file" => Some(Self::OpenFile),
            "open-folder" => Some(Self::OpenFolder),
            "collections" => Some(Self::Library),
            "favorites" => Some(Self::Favorites),
            "handbook" => Some(Self::Handbook),
            _ => {
                if let Some(rest) = name.strip_prefix("recent-") {
                    index(rest).map(Self::Recent)
                } else {
                    index(name.strip_prefix("favorite-")?).map(Self::Favorite)
                }
            }
        }
    }
}

/// "name (folder)" for a list entry: the file name, then the folder that
/// holds it.
#[must_use]
pub fn document_label(path: &str) -> String {
    let path = Path::new(path);
    let name = tab_title(path);
    match path
        .parent()
        .map(Path::as_os_str)
        .filter(|parent| !parent.is_empty())
    {
        Some(parent) => format!("{name} ({})", parent.to_string_lossy()),
        None => name,
    }
}

/// The home page (COL-6): the start page shown while no document is open,
/// with its action links, the recent documents (path and share read) and
/// the favorites. At most [`HOME_LIST_LIMIT`] of each are listed; link
/// `n` of a list is entry `n`. Paths are escaped ([`markdown_text`]).
///
/// The structure (UI revamp P5, spec section 7): an `h1` "Marknexia" and
/// the tagline in a hero block, an `h2` "Start" with a list of the four
/// actions (each with its shortcut in `kbd`), then the "Recent documents"
/// and "Favorites" sections (an `h2` and a list, or the empty-state
/// paragraph), and a closing paragraph for drag and drop. The few HTML
/// wrappers (`div`, `section`, `span` with `mx-home-*` classes, `kbd`)
/// are elements and attributes the sanitizer keeps; the bundled
/// stylesheet lays them out under `[data-page="home"]`.
#[must_use]
pub fn home_markdown(recent: &[(String, Option<u8>)], favorites: &[String]) -> String {
    let mut page = String::from(
        "\
<div class=\"mx-home-hero\">

# Marknexia

Read. Explore. Understand.

</div>

## Start

",
    );
    for (link, text, hint) in [
        (HomeLink::OpenFile, "Open a Markdown file", "Ctrl+O"),
        (HomeLink::OpenFolder, "Open a folder", "Ctrl+Shift+O"),
        (HomeLink::Library, "Open collections", "Ctrl+L"),
        (HomeLink::Handbook, "Read the handbook", "F1"),
    ] {
        page.push_str(&format!(
            "- [{text}](#{}) <kbd>{hint}</kbd>\n",
            link.fragment()
        ));
    }
    page.push_str(
        "\n<div class=\"mx-home-lists\">\n<section class=\"mx-home-recent\">\n\n## Recent documents\n\n",
    );
    if recent.is_empty() {
        page.push_str("The documents you open appear here.\n\n");
    } else {
        for (index, (path, progress)) in recent.iter().take(HOME_LIST_LIMIT).enumerate() {
            let read = progress.map_or_else(String::new, |percent| {
                let text = if percent >= 100 {
                    "Finished".to_owned()
                } else {
                    format!("{percent}% read")
                };
                format!(
                    " <span class=\"mx-home-read\">{}</span>",
                    markdown_text(&text)
                )
            });
            page.push_str(&format!(
                "- {}{read}\n",
                home_entry_link(path, HomeLink::Recent(index))
            ));
        }
        page.push_str(&format!(
            "\n[All recent documents and reading progress](#{})\n\n",
            HomeLink::Library.fragment()
        ));
    }
    page.push_str("</section>\n<section class=\"mx-home-favorites\">\n\n## Favorites\n\n");
    if favorites.is_empty() {
        // The shortcut as a keycap (UI-34); the sentence's text is unchanged.
        page.push_str("Press <kbd>Ctrl+D</kbd> in a document to add it to your favorites.\n\n");
    } else {
        for (index, path) in favorites.iter().take(HOME_LIST_LIMIT).enumerate() {
            page.push_str(&format!(
                "- {}\n",
                home_entry_link(path, HomeLink::Favorite(index))
            ));
        }
        page.push_str(&format!(
            "\n[All favorites and bookmarks](#{})\n\n",
            HomeLink::Favorites.fragment()
        ));
    }
    page.push_str("</section>\n</div>\n\nDrop a Markdown file or a folder on the window.\n");
    page
}

/// The link of a home page list entry: the file name, then its folder in
/// a `mx-home-folder` span (the second line of the row), both escaped as
/// Markdown text. The link's accessible name stays [`document_label`]
/// ("name (folder)", HTML-escaped in `aria-label`), as before the layout.
fn home_entry_link(path: &str, link: HomeLink) -> String {
    let file = Path::new(path);
    let name = markdown_text(&tab_title(file));
    let text = match file
        .parent()
        .map(Path::as_os_str)
        .filter(|parent| !parent.is_empty())
    {
        Some(parent) => format!(
            "{name} <span class=\"mx-home-folder\">{}</span>",
            markdown_text(&parent.to_string_lossy())
        ),
        None => name,
    };
    format!(
        "<a href=\"#{}\" aria-label=\"{}\">{text}</a>",
        link.fragment(),
        attribute_text(&document_label(path))
    )
}

/// `text` for a double-quoted HTML attribute value: `&`, `<`, `>`, `"` and
/// `'` as character references, line breaks as spaces.
fn attribute_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            '\r' | '\n' => escaped.push(' '),
            character => escaped.push(character),
        }
    }
    escaped
}

/// The tab title of the start page (.NET has no tab for it; CHROME-27).
pub const WELCOME_TITLE: &str = "Welcome";

/// The start-page tab a newly opened document takes over, if `welcome` (the
/// start page's tab id) is still open. .NET has no tab for the start page:
/// `WelcomePanel` is hidden as soon as a document opens, so the first
/// document replaces the "Welcome" tab instead of opening beside it.
#[must_use]
pub fn reusable_start_page(welcome: Option<u64>, app: &crate::app::AppState) -> Option<TabId> {
    let welcome = welcome?;
    app.tabs()
        .tabs()
        .iter()
        .map(crate::tabs::Tab::id)
        .find(|id| id.get() == welcome)
}

/// Escapes `text` for a Markdown paragraph: every ASCII punctuation
/// character gets a backslash (CommonMark backslash escapes), so file
/// names and error texts render literally and never as markup or HTML.
#[must_use]
pub fn markdown_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for character in text.chars() {
        match character {
            '\r' | '\n' => escaped.push(' '),
            character if character.is_ascii_punctuation() => {
                escaped.push('\\');
                escaped.push(character);
            }
            character => escaped.push(character),
        }
    }
    escaped
}

/// A page the shell writes itself (a start page or an error message),
/// rendered on the calling thread through the document renderer, so it
/// always has the themed template: no shell page renders unstyled.
pub fn build_shell_page(
    tab_id: u64,
    title: &str,
    markdown: &str,
    theme: AppTheme,
    identity: impl FnOnce() -> Result<PageIdentity, String>,
) -> Result<HostDocument, OpenError> {
    build_shell_page_as(PageKind::Document, tab_id, title, markdown, theme, identity)
}

/// [`build_shell_page`] for a page of the `page` kind: the home page and
/// the handbook carry their `data-page` attribute (UI revamp P5).
pub fn build_shell_page_as(
    page: PageKind,
    tab_id: u64,
    title: &str,
    markdown: &str,
    theme: AppTheme,
    identity: impl FnOnce() -> Result<PageIdentity, String>,
) -> Result<HostDocument, OpenError> {
    let job = RenderJob {
        tab_id,
        ticket: 0,
        path: PathBuf::new(),
        title: title.to_owned(),
        theme,
        allow_remote_assets: false,
        render_text_diagrams: false,
        reading: ReadingPreferences::default(),
        builtin: Some(markdown.to_owned()),
        edited: None,
        page,
        asset_root_hint: None,
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    build_document(&job, identity)
}

/// A startup readiness signal for a measurement harness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupSignal {
    /// The first document finished navigating.
    FirstRender,
    /// No startup document can render.
    StartupFailed,
}

/// Decides `FirstRender` versus `StartupFailed`. Exactly one of them is
/// ever returned, once, in both startup modes.
/// - Startup tabs are the document tabs, or without document paths the
///   active placeholder (the empty-shell perf scenario waits for its
///   first render, and fails fast on `StartupFailed`).
/// - Each startup tab is pending until its navigation completes
///   ([`Self::rendered`]) or it fails or closes ([`Self::failed`]).
/// - `FirstRender` comes from the first rendered startup document;
///   `StartupFailed` comes when nothing is pending and nothing rendered,
///   or at once when WebView2 is unavailable.
#[derive(Debug, Default)]
pub struct StartupTracker {
    document_mode: bool,
    pending: BTreeSet<u64>,
    webview_unavailable: bool,
    signaled: Option<StartupSignal>,
}

impl StartupTracker {
    /// `document_mode` follows the requested paths; `pending` holds the
    /// startup tabs: those that opened for the paths (possibly none), or the
    /// active placeholder without paths.
    #[must_use]
    pub fn new(document_mode: bool, pending: impl IntoIterator<Item = u64>) -> Self {
        Self {
            document_mode,
            pending: pending.into_iter().collect(),
            webview_unavailable: false,
            signaled: None,
        }
    }

    #[must_use]
    pub fn document_mode(&self) -> bool {
        self.document_mode
    }

    #[must_use]
    pub fn signaled(&self) -> Option<StartupSignal> {
        self.signaled
    }

    /// A rendered document finished navigating (in document mode), or the
    /// placeholder did (without document paths).
    pub fn rendered(&mut self, tab_id: u64) -> Option<StartupSignal> {
        self.pending.remove(&tab_id);
        self.signal(StartupSignal::FirstRender)
    }

    /// A startup tab failed (read, render, controller or navigation) or
    /// closed before rendering.
    pub fn failed(&mut self, tab_id: u64) -> Option<StartupSignal> {
        self.pending.remove(&tab_id);
        self.evaluate()
    }

    /// WebView2 cannot start: no document can render in this process.
    pub fn webview_unavailable(&mut self) -> Option<StartupSignal> {
        self.webview_unavailable = true;
        self.evaluate()
    }

    /// Re-checks after startup tabs were registered (some paths may not
    /// have opened a tab at all).
    pub fn evaluate(&mut self) -> Option<StartupSignal> {
        if self.pending.is_empty() || self.webview_unavailable {
            self.signal(StartupSignal::StartupFailed)
        } else {
            None
        }
    }

    fn signal(&mut self, signal: StartupSignal) -> Option<StartupSignal> {
        if self.signaled.is_some() {
            return None;
        }
        self.signaled = Some(signal);
        Some(signal)
    }
}
/// Pending renders by tab. A result is accepted only while its ticket is still
/// the tab's current one: closing the tab (or starting a newer render for it)
/// makes an in-flight result stale, and its cancel flag lets a queued job skip
/// the work entirely and stops a running render at its next poll.
#[derive(Debug, Default)]
pub struct RenderTickets {
    next: u64,
    pending: BTreeMap<u64, (u64, Arc<AtomicBool>)>,
}

impl RenderTickets {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a render for `tab_id`, superseding (and cancelling) any
    /// earlier one. Returns the ticket and the job's cancel flag.
    pub fn begin(&mut self, tab_id: u64) -> (u64, Arc<AtomicBool>) {
        self.next = self.next.wrapping_add(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some((_, previous)) = self
            .pending
            .insert(tab_id, (self.next, Arc::clone(&cancelled)))
        {
            previous.store(true, Ordering::Release);
        }
        (self.next, cancelled)
    }

    /// The tab closed; any queued or in-flight result for it is discarded.
    pub fn cancel(&mut self, tab_id: u64) {
        if let Some((_, cancelled)) = self.pending.remove(&tab_id) {
            cancelled.store(true, Ordering::Release);
        }
    }

    /// True exactly once for the current ticket of a live tab.
    pub fn complete(&mut self, tab_id: u64, ticket: u64) -> bool {
        if self.pending.get(&tab_id).map(|(current, _)| *current) == Some(ticket) {
            self.pending.remove(&tab_id);
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn is_pending(&self, tab_id: u64) -> bool {
        self.pending.contains_key(&tab_id)
    }
}

/// One file to render for one tab.
pub struct RenderJob {
    pub tab_id: u64,
    pub ticket: u64,
    pub path: PathBuf,
    pub title: String,
    pub theme: AppTheme,
    /// .NET `RenderContext.AllowRemoteAssets` (the persisted setting).
    pub allow_remote_assets: bool,
    /// `RenderContext::enable_text_diagrams` (the persisted
    /// `RenderTextDiagrams` setting, Rust edition only).
    pub render_text_diagrams: bool,
    /// `RenderContext::reading`: the stored reading preferences, with
    /// reduced motion forced on when Windows animations are off (RP-6).
    pub reading: ReadingPreferences,
    /// Shell-generated Markdown (the start page) rendered instead of the
    /// file at `path`, through the same renderer, template and theme.
    pub builtin: Option<String>,
    /// Optional editing (EDIT-7): the editor's text, rendered as the file
    /// at `path` (same title, asset root, sanitizer and page policy) instead
    /// of the bytes on disk. `None` renders the file.
    pub edited: Option<String>,
    /// The page kind (UI revamp P5): [`PageKind::Document`] for a file and
    /// for error pages, `Home` for the start page, `Handbook` for help.
    pub page: PageKind,
    /// The open library folder or repository, used as the document's asset
    /// root when it holds the document ([`document_asset_context`]).
    pub asset_root_hint: Option<PathBuf>,
    pub cancelled: Arc<AtomicBool>,
}

/// A worker's result, posted back to the UI thread.
pub struct RenderOutcome {
    pub tab_id: u64,
    pub ticket: u64,
    pub result: Result<HostDocument, OpenError>,
    /// The document's headings; empty when the render failed.
    pub outline: Vec<OutlineEntry>,
    /// The file's facts for the status bar and the details dialog; none
    /// when the render failed or for a page the shell wrote itself.
    pub details: Option<DocumentDetails>,
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<RenderOutcome>();
    assert_send::<RenderJob>();
};

/// Wakes the UI thread after a result was queued (the shell posts a message).
pub type Notify = Arc<dyn Fn() + Send + Sync>;
/// Draws a fresh page identity (the shell uses the OS RNG).
pub type IdentitySource = fn() -> Result<PageIdentity, String>;

/// A bounded pool of render workers fed by one FIFO queue. Workers start on
/// demand up to `max_workers` and stop when the pool is dropped. A panic
/// while rendering is caught and fails only that job's tab; a drop guard
/// still reports the tab if a panic ever escapes the catch.
pub struct RenderPool {
    jobs: mpsc::Sender<RenderJob>,
    queue: Arc<Mutex<mpsc::Receiver<RenderJob>>>,
    results: mpsc::Sender<RenderOutcome>,
    notify: Notify,
    identity: IdentitySource,
    workers: usize,
    max_workers: usize,
    stack_bytes: usize,
}

impl RenderPool {
    #[must_use]
    pub fn new(
        max_workers: usize,
        stack_bytes: usize,
        identity: IdentitySource,
        results: mpsc::Sender<RenderOutcome>,
        notify: Notify,
    ) -> Self {
        let (jobs, queue) = mpsc::channel();
        Self {
            jobs,
            queue: Arc::new(Mutex::new(queue)),
            results,
            notify,
            identity,
            workers: 0,
            max_workers: max_workers.max(1),
            stack_bytes,
        }
    }

    /// 2–4 workers: rendering is CPU-bound, and the UI thread plus WebView2
    /// need the remaining cores.
    #[must_use]
    pub fn default_workers() -> usize {
        std::thread::available_parallelism()
            .map_or(2, |count| count.get().saturating_sub(1))
            .clamp(2, 4)
    }

    #[must_use]
    pub fn worker_count(&self) -> usize {
        self.workers
    }

    /// Queues `job`, starting another worker when below the limit.
    pub fn submit(&mut self, job: RenderJob) -> Result<(), String> {
        if self.workers < self.max_workers {
            match self.spawn_worker() {
                Ok(()) => self.workers += 1,
                Err(error) if self.workers == 0 => return Err(error),
                Err(_) => {}
            }
        }
        self.jobs
            .send(job)
            .map_err(|_| "the render queue is closed".to_owned())
    }

    fn spawn_worker(&self) -> Result<(), String> {
        let queue = Arc::clone(&self.queue);
        let results = self.results.clone();
        let notify = Arc::clone(&self.notify);
        let identity = self.identity;
        std::thread::Builder::new()
            .name("marknexia-render".to_owned())
            .stack_size(self.stack_bytes)
            .spawn(move || {
                loop {
                    let next = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(job) = next else { break };
                    if job.cancelled.load(Ordering::Acquire) {
                        continue;
                    }
                    let mut reply = Reply {
                        tab_id: job.tab_id,
                        ticket: job.ticket,
                        results: &results,
                        notify: &notify,
                        done: false,
                    };
                    let result =
                        catch_unwind(AssertUnwindSafe(|| build_document_full(&job, identity)))
                            .unwrap_or(Err(OpenError::Panicked));
                    if job.cancelled.load(Ordering::Acquire) {
                        reply.done = true;
                    } else {
                        reply.send(result);
                    }
                }
            })
            .map(drop)
            .map_err(|error| format!("could not start a render worker: {error}"))
    }
}

/// Always answers its tab: dropped without `send` (a panic escaping the
/// catch), it reports `Panicked` so the tab never stays "Rendering…".
struct Reply<'a> {
    tab_id: u64,
    ticket: u64,
    results: &'a mpsc::Sender<RenderOutcome>,
    notify: &'a Notify,
    done: bool,
}

impl Reply<'_> {
    fn send(&mut self, result: Result<BuiltDocument, OpenError>) {
        self.done = true;
        let (result, outline, details) = match result {
            Ok(built) => (Ok(built.document), built.outline, built.details),
            Err(error) => (Err(error), Vec::new(), None),
        };
        let outcome = RenderOutcome {
            tab_id: self.tab_id,
            ticket: self.ticket,
            result,
            outline,
            details,
        };
        if self.results.send(outcome).is_ok() {
            (self.notify)();
        }
    }
}

impl Drop for Reply<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.send(Err(OpenError::Panicked));
        }
    }
}
