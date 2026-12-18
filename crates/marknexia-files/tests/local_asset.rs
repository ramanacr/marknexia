#![cfg(windows)]

//! `LocalAssetReader` (.NET `LocalAssetReader`): containment, reparse
//! points, size cap, extension allowlist and the final-path check.

use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use marknexia_files::local_asset::{
    HandleInspector, LocalAssetReader, LocalAssetResponse, MAX_ASSET_BYTES,
};

/// A valid 1x1 RGBA PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0x60, 0xf8, 0x5f,
    0x0f, 0x00, 0x02, 0x87, 0x01, 0x80, 0xeb, 0x47, 0xba, 0x92, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "marknexia-local-asset-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        // The final path of the temp folder (8.3 names and junctions in
        // %TEMP% resolved), so the reparse walk sees no link above the root.
        let path = fs::canonicalize(&path).unwrap();
        let text = path.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
        Self(PathBuf::from(text))
    }

    fn root(&self) -> PathBuf {
        self.0.join("root")
    }

    fn write(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Junctions are removed as links, never followed.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Final paths by path (the real adapter asks the handle). A folder handle
/// is the root; a file handle is `file`.
struct ByPath {
    file: PathBuf,
    disk: bool,
}

impl ByPath {
    fn for_file(file: PathBuf) -> Self {
        Self { file, disk: true }
    }
}

fn final_text(path: &Path) -> Option<String> {
    fs::canonicalize(path)
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

impl HandleInspector for ByPath {
    fn is_disk_file(&self, _file: &fs::File) -> bool {
        self.disk
    }

    fn final_path(&self, file: &fs::File) -> Option<String> {
        if file.metadata().ok()?.is_dir() {
            // The reader's own root handle: the root this read was given.
            ROOT.with(|root| final_text(&root.take()?))
        } else {
            final_text(&self.file)
        }
    }
}

thread_local! {
    static ROOT: Cell<Option<PathBuf>> = const { Cell::new(None) };
}

fn read(root: &Path, relative: &str) -> LocalAssetResponse {
    read_with(root, relative, true)
}

fn read_with(root: &Path, relative: &str, disk: bool) -> LocalAssetResponse {
    ROOT.with(|cell| cell.set(Some(root.to_path_buf())));
    let file = root.join(relative.trim_start_matches('/').replace('/', "\\"));
    LocalAssetReader::new(root).read(relative, &ByPath { file, disk })
}

#[test]
fn a_relative_png_and_svg_load_with_their_content_types() {
    let scratch = Scratch::new("ok");
    scratch.write("root/branding-docs/icons/logo.png", PNG);
    scratch.write("root/a b/%20 literal.png", PNG);
    scratch.write(
        "root/diagram.SVG",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
    );
    let root = scratch.root();

    let png = read(&root, "branding-docs/icons/logo.png");
    assert_eq!((png.status, png.content_type), (200, "image/png"));
    assert_eq!(png.body, PNG);
    // Leading slashes and `.` segments collapse; a literal `%20` stays.
    assert_eq!(read(&root, "/./a b/%20 literal.png").status, 200);
    // `..` that stays inside the root collapses like `Path.GetFullPath`.
    assert_eq!(
        read(&root, "a b/../branding-docs/icons/logo.png").status,
        200
    );
    let svg = read(&root, "diagram.SVG");
    assert_eq!((svg.status, svg.content_type), (200, "image/svg+xml"));
}

#[test]
fn paths_outside_the_root_and_unsafe_text_are_forbidden() {
    let scratch = Scratch::new("escape");
    scratch.write("outside.png", PNG);
    scratch.write("root/inside.png", PNG);
    let root = scratch.root();
    for relative in [
        "../outside.png",
        "a/../../outside.png",
        "..\\outside.png",
        "inside\\..\\inside.png",
        "inside.png\0.png",
        "in\u{1}side.png",
        "CON.png",
        "nul.png",
        "dir/COM1.png",
        "inside.png:stream.png",
        "a:b.png",
        "wild*.png",
        "trailing. /x.png",
    ] {
        assert_eq!(read(&root, relative).status, 403, "{relative:?}");
    }
}

#[test]
fn missing_files_folders_and_other_types_are_not_served() {
    let scratch = Scratch::new("missing");
    scratch.write("root/folder.png/inner.txt", b"x");
    scratch.write("root/page.html", b"<script></script>");
    scratch.write("root/notes.txt", b"x");
    let root = scratch.root();
    assert_eq!(read(&root, "").status, 404);
    assert_eq!(read(&root, "/").status, 404);
    assert_eq!(read(&root, "absent.png").status, 404);
    assert_eq!(read(&root, "absent/deeper.png").status, 404);
    assert_eq!(read(&root, "folder.png").status, 404);
    assert_eq!(read(&root, "page.html").status, 415);
    assert_eq!(read(&root, "notes.txt").status, 415);
    assert_eq!(read(&root, "no-extension").status, 415);
}

#[test]
fn the_size_cap_is_32_mib() {
    let scratch = Scratch::new("size");
    scratch.write("root/exact.png", b"");
    scratch.write("root/large.png", b"");
    let root = scratch.root();
    fs::File::options()
        .write(true)
        .open(root.join("exact.png"))
        .unwrap()
        .set_len(MAX_ASSET_BYTES)
        .unwrap();
    fs::File::options()
        .write(true)
        .open(root.join("large.png"))
        .unwrap()
        .set_len(MAX_ASSET_BYTES + 1)
        .unwrap();
    let exact = read(&root, "exact.png");
    assert_eq!(exact.status, 200);
    assert_eq!(exact.body.len() as u64, MAX_ASSET_BYTES);
    let large = read(&root, "large.png");
    assert_eq!((large.status, large.body.len()), (413, 0));
}

#[test]
fn bad_roots_and_handles_are_forbidden() {
    let scratch = Scratch::new("roots");
    scratch.write("root/inside.png", PNG);
    scratch.write("other/outside.png", PNG);
    let root = scratch.root();
    for bad in [
        PathBuf::from(r"\\server\share\docs"),
        PathBuf::from(r"\\?\C:\docs"),
        PathBuf::from(r"\\.\C:\docs"),
        PathBuf::from("relative\\docs"),
    ] {
        assert_eq!(read(&bad, "inside.png").status, 403, "{bad:?}");
    }
    // A handle that is not a disk file (a pipe or device behind a link).
    assert_eq!(read_with(&root, "inside.png", false).status, 403);
    // A handle whose final path leaves the root (a link swapped in after
    // the reparse walk): the final-path check refuses it.
    ROOT.with(|cell| cell.set(Some(root.clone())));
    let escaped = LocalAssetReader::new(&root).read(
        "inside.png",
        &ByPath::for_file(scratch.0.join("other").join("outside.png")),
    );
    assert_eq!(escaped.status, 403);
}

#[test]
fn a_reparse_point_anywhere_on_the_path_is_forbidden() {
    let scratch = Scratch::new("reparse");
    scratch.write("root/real/inside.png", PNG);
    scratch.write("secret/outside.png", PNG);
    let root = scratch.root();
    let junction = |link: &Path, target: &Path| {
        let status = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J {link:?}");
    };
    // A junction leading out of the root and one staying inside it: .NET
    // refuses both.
    junction(&root.join("escape"), &scratch.0.join("secret"));
    junction(&root.join("alias"), &root.join("real"));
    assert_eq!(read(&root, "real/inside.png").status, 200);
    assert_eq!(read(&root, "escape/outside.png").status, 403);
    assert_eq!(read(&root, "alias/inside.png").status, 403);
    // A root reached through a junction is refused as well.
    junction(&scratch.0.join("root-link"), &root);
    assert_eq!(
        read(&scratch.0.join("root-link"), "real/inside.png").status,
        403
    );
}
