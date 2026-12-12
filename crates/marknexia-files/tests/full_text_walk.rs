#![cfg(windows)]

//! The full-text walk and refresh on disk (FTS-3 to FTS-6, FTS-10): skip
//! rules, links never followed, incremental refresh by time and size,
//! unreachable roots, cancellation, caps, and the history file.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use marknexia_core::full_text::{FullTextIndex, IndexLimits, Query, SearchOptions};
use marknexia_core::search_history::{MAX_HISTORY_BYTES, SearchHistory};
use marknexia_files::full_text_walk::{WalkError, WalkLimits, refresh_index, walk_root};
use marknexia_files::search_history_store::{load, save, search_history_path};

struct TempTree {
    root: PathBuf,
    links: Vec<PathBuf>,
}

impl TempTree {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "mnx-fts-{tag}-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        Self {
            root: std::path::absolute(root).unwrap(),
            links: Vec::new(),
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.replace('/', "\\"))
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn junction(&mut self, relative: &str, target: &Path) -> bool {
        let link = self.path(relative);
        let created = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(target)
            .output()
            .is_ok_and(|output| output.status.success());
        if created {
            self.links.push(link);
        }
        created
    }

    fn hide(&self, relative: &str) {
        let status = Command::new("attrib")
            .arg("+h")
            .arg(self.path(relative))
            .status()
            .unwrap();
        assert!(status.success());
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        for link in self.links.drain(..).rev() {
            let _ = fs::remove_dir(&link);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn names(
    tree: &TempTree,
    files: &[(PathBuf, marknexia_core::full_text::FileStamp)],
) -> Vec<String> {
    let mut names: Vec<String> = files
        .iter()
        .map(|(path, _)| {
            path.strip_prefix(&tree.root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    names
}

fn count(index: &FullTextIndex, text: &str) -> usize {
    let query = Query::new(text, SearchOptions::default()).unwrap();
    index.search(&query, |_| true, &|| false).documents
}

#[test]
fn only_markdown_outside_skipped_folders_is_listed() {
    let tree = TempTree::new("skip");
    for name in [
        "a.md",
        "b.markdown",
        "c.mdown",
        "d.mkdn",
        "e.MD",
        "notes.txt",
        "image.png",
        "docs/deep/f.md",
        ".git/g.md",
        "target/h.md",
        "node_modules/i.md",
        "bin/j.md",
        "obj/k.md",
        "dist/l.md",
        "build/m.md",
        "out/n.md",
        ".vs/o.md",
        ".hidden/p.md",
        "Hidden/q.md",
        "hidden-file.md",
    ] {
        tree.write(name, "# x\n");
    }
    tree.hide("Hidden");
    tree.hide("hidden-file.md");
    let walk = walk_root(&tree.root, &WalkLimits::default(), &|| false).unwrap();
    assert_eq!(
        names(&tree, &walk.files),
        [
            "a.md",
            "b.markdown",
            "c.mdown",
            "d.mkdn",
            "docs/deep/f.md",
            "e.MD"
        ]
    );
    assert!(!walk.limits_hit);
}

#[test]
fn junctions_are_never_followed() {
    let outside = TempTree::new("outside");
    outside.write("secret.md", "# secret\n");
    let mut tree = TempTree::new("links");
    tree.write("inside.md", "# inside\n");
    if !tree.junction("link", &outside.root) {
        eprintln!("SKIPPED: mklink /J is not available");
        return;
    }
    let walk = walk_root(&tree.root, &WalkLimits::default(), &|| false).unwrap();
    assert_eq!(names(&tree, &walk.files), ["inside.md"]);
}

#[test]
fn walk_limits_stop_the_walk() {
    let tree = TempTree::new("limits");
    for index in 0..5 {
        tree.write(&format!("f{index}.md"), "x");
    }
    tree.write("a/b/c/deep.md", "x");
    let limits = WalkLimits {
        max_files: 3,
        ..WalkLimits::default()
    };
    let walk = walk_root(&tree.root, &limits, &|| false).unwrap();
    assert_eq!(walk.files.len(), 3);
    assert!(walk.limits_hit);
    let shallow = WalkLimits {
        max_depth: 1,
        ..WalkLimits::default()
    };
    let walk = walk_root(&tree.root, &shallow, &|| false).unwrap();
    assert!(walk.limits_hit);
    assert!(!names(&tree, &walk.files).contains(&"a/b/c/deep.md".to_owned()));
}

#[test]
fn a_refresh_is_incremental_and_survives_missing_roots() {
    let tree = TempTree::new("refresh");
    tree.write("one.md", "# One\nalpha\n");
    let two = tree.write("sub/two.md", "# Two\nbeta\n");
    let missing = tree.path("missing");
    let mut index = FullTextIndex::default();
    let roots = vec![missing.clone(), tree.root.clone()];
    let report = refresh_index(
        &mut index,
        &roots,
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(report.documents, 2);
    assert_eq!(report.read, 2);
    assert_eq!(report.unavailable, [missing.clone()]);
    assert_eq!(count(&index, "alpha"), 1);

    // Nothing changed: nothing is read again.
    let report = refresh_index(
        &mut index,
        &roots,
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(report.read, 0);

    // A changed size is read again; a removed file leaves the index.
    fs::write(&two, "# Two\ngamma gamma\n").unwrap();
    fs::remove_file(tree.path("one.md")).unwrap();
    let report = refresh_index(
        &mut index,
        &roots,
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(report.read, 1);
    assert_eq!(report.documents, 1);
    assert_eq!(count(&index, "gamma"), 1);
    assert_eq!(count(&index, "alpha"), 0);
    assert_eq!(count(&index, "beta"), 0);

    // A root that went away takes its documents with it.
    let report = refresh_index(
        &mut index,
        &[missing],
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(report.documents, 0);
}

#[test]
fn a_cancelled_refresh_keeps_the_index() {
    let tree = TempTree::new("cancel");
    tree.write("one.md", "alpha\n");
    let mut index = FullTextIndex::default();
    refresh_index(
        &mut index,
        std::slice::from_ref(&tree.root),
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(index.len(), 1);
    let report = refresh_index(
        &mut index,
        std::slice::from_ref(&tree.root),
        &WalkLimits::default(),
        &|| true,
        &mut |_| {},
    );
    assert!(report.cancelled);
    assert_eq!(index.len(), 1);
    assert_eq!(
        walk_root(&tree.root, &WalkLimits::default(), &|| true),
        Err(WalkError::Cancelled)
    );
}

#[test]
fn index_caps_skip_large_files_and_stop_when_full() {
    let tree = TempTree::new("caps");
    tree.write("big.md", &"x".repeat(200));
    tree.write("a.md", "alpha");
    tree.write("b.md", "beta");
    tree.write("c.md", "gamma");
    let mut index = FullTextIndex::new(IndexLimits {
        max_documents: 2,
        max_file_bytes: 100,
        max_total_bytes: 1024,
    });
    let report = refresh_index(
        &mut index,
        std::slice::from_ref(&tree.root),
        &WalkLimits::default(),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(report.too_large, 1);
    assert_eq!(report.index_full, 1);
    assert_eq!(report.documents, 2);
}

#[test]
fn the_history_file_round_trips_and_tolerates_damage() {
    let tree = TempTree::new("history");
    let path = search_history_path(&tree.root.join("settings.json"));
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        "rust-search-history.json"
    );
    let loaded = load(&path);
    assert!(loaded.writable && loaded.notice.is_none());
    assert!(loaded.history.queries().is_empty());

    let mut history = SearchHistory::new();
    history.record("first");
    history.record("second");
    save(&path, &history).unwrap();
    assert_eq!(load(&path).history, history);

    fs::write(&path, b"{not json").unwrap();
    let loaded = load(&path);
    assert!(loaded.writable && loaded.notice.is_some());
    assert!(loaded.history.queries().is_empty());

    fs::write(&path, vec![b' '; MAX_HISTORY_BYTES + 10]).unwrap();
    let loaded = load(&path);
    assert!(loaded.writable && loaded.notice.is_some());

    fs::write(&path, br#"{"version":7,"queries":["x"]}"#).unwrap();
    let loaded = load(&path);
    assert!(!loaded.writable && loaded.notice.is_some());
}
