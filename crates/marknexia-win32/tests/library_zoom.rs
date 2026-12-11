//! Library folders and interface zoom: the combined tree, the filter across
//! folders, the path row and the zoom model.
//! Decision record: `compat/decisions/library-and-interface-zoom.md`.

use std::path::{Path, PathBuf};

use marknexia_files::repository::{LimitsHit, RepositoryTree, RepositoryTreeNode};
use marknexia_win32::{
    breadcrumb::{ROOT_LABEL, breadcrumb_labelled},
    chrome_model::{
        ChromeCommand, LibraryRootState, LibraryRootView, TreeArena, help_text, library_header,
        root_folder_name, route_chrome_key,
    },
    tree_filter::{MAX_MATCHES, filter_tree},
    zoom,
};

fn node(
    base: &str,
    name: &str,
    folder: bool,
    children: Vec<RepositoryTreeNode>,
) -> RepositoryTreeNode {
    RepositoryTreeNode {
        display_name: name.to_owned(),
        full_path: PathBuf::from(format!(r"{base}\{name}")),
        is_folder: folder,
        children,
    }
}

fn arena(base: &str, children: Vec<RepositoryTreeNode>) -> TreeArena {
    let name = base.rsplit('\\').next().unwrap_or(base);
    TreeArena::from_tree(RepositoryTree {
        root: RepositoryTreeNode {
            display_name: name.to_owned(),
            full_path: PathBuf::from(base),
            is_folder: true,
            children,
        },
        limits_hit: LimitsHit::default(),
    })
}

fn notes() -> TreeArena {
    arena(
        r"C:\notes",
        vec![
            node(
                r"C:\notes",
                "docs",
                true,
                vec![node(r"C:\notes\docs", "guide.md", false, Vec::new())],
            ),
            node(r"C:\notes", "README.md", false, Vec::new()),
        ],
    )
}

fn work() -> TreeArena {
    arena(
        r"D:\work",
        vec![node(r"D:\work", "plan.md", false, Vec::new())],
    )
}

fn names(arena: &TreeArena, indices: &[usize]) -> Vec<String> {
    indices
        .iter()
        .map(|index| arena.node(*index).unwrap().name.clone())
        .collect()
}

#[test]
fn the_combined_tree_lists_the_folders_in_order() {
    let notes = notes();
    let work = work();
    let notes_path = PathBuf::from(r"C:\notes");
    let work_path = PathBuf::from(r"D:\work");
    let gone = PathBuf::from(r"E:\gone");
    let busy = PathBuf::from(r"F:\busy");
    let tree = TreeArena::from_library(&[
        LibraryRootView {
            path: &notes_path,
            state: LibraryRootState::Ready(&notes),
        },
        LibraryRootView {
            path: &gone,
            state: LibraryRootState::Unavailable,
        },
        LibraryRootView {
            path: &work_path,
            state: LibraryRootState::Ready(&work),
        },
        LibraryRootView {
            path: &busy,
            state: LibraryRootState::Scanning,
        },
    ]);
    assert!(tree.is_library());
    assert_eq!(
        names(&tree, tree.library_roots()),
        [
            "notes",
            "gone (unavailable)",
            "work",
            "busy (scanning\u{2026})"
        ]
    );
    // The container holds the folders; the folders keep their own children.
    assert_eq!(tree.root().unwrap().children, tree.library_roots());
    let notes_node = tree.node(tree.library_roots()[0]).unwrap();
    assert_eq!(names(&tree, &notes_node.children), ["docs", "README.md"]);
    // An unavailable folder has no children but keeps its path (for Retry).
    let gone_node = tree.node(tree.library_roots()[1]).unwrap();
    assert!(gone_node.children.is_empty());
    assert_eq!(gone_node.path, gone);
    // Positions of rows in the list.
    let last_work = tree.library_roots()[2] + 1;
    assert_eq!(tree.library_position_of(last_work), Some(2));
    assert_eq!(tree.library_position_of(0), None);
    assert_eq!(tree.library_position_of(10_000), None);
    assert_eq!(tree.library_position_of(tree.library_roots()[0]), Some(0));
    assert!(!TreeArena::default().is_library());
}

#[test]
fn folders_with_the_same_name_show_their_paths() {
    let first = arena(r"C:\a\docs", Vec::new());
    let second = arena(r"D:\b\Docs", Vec::new());
    let first_path = PathBuf::from(r"C:\a\docs");
    let second_path = PathBuf::from(r"D:\b\Docs");
    let tree = TreeArena::from_library(&[
        LibraryRootView {
            path: &first_path,
            state: LibraryRootState::Ready(&first),
        },
        LibraryRootView {
            path: &second_path,
            state: LibraryRootState::Ready(&second),
        },
    ]);
    assert_eq!(
        names(&tree, tree.library_roots()),
        [r"C:\a\docs", r"D:\b\Docs"]
    );
}

#[test]
fn root_names() {
    assert_eq!(root_folder_name(Path::new(r"C:\notes")), "notes");
    assert_eq!(root_folder_name(Path::new(r"C:\notes\")), "notes");
    assert_eq!(root_folder_name(Path::new(r"D:\")), r"D:\");
    assert_eq!(
        root_folder_name(Path::new(r"\\server\share")),
        r"\\server\share"
    );
    assert_eq!(root_folder_name(Path::new(r"\\server\share\a\b")), "b");
}

#[test]
fn the_filter_works_across_every_folder() {
    let notes = notes();
    let work = work();
    let notes_path = PathBuf::from(r"C:\notes");
    let work_path = PathBuf::from(r"D:\work");
    let tree = TreeArena::from_library(&[
        LibraryRootView {
            path: &notes_path,
            state: LibraryRootState::Ready(&notes),
        },
        LibraryRootView {
            path: &work_path,
            state: LibraryRootState::Ready(&work),
        },
    ]);
    let view = filter_tree(&tree, ".md", MAX_MATCHES);
    let shown: Vec<&str> = view
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        shown,
        [
            "Library",
            "notes",
            "docs",
            "guide.md",
            "README.md",
            "work",
            "plan.md"
        ]
    );
    assert_eq!(view.matches, 3);
    // The folder's own name is not part of the path that is matched, so the
    // result is the same as in a single repository.
    let by_root_name = filter_tree(&tree, "notes", MAX_MATCHES);
    assert_eq!(by_root_name.matches, 0);
    let by_inner_path = filter_tree(&tree, "docs/guide", MAX_MATCHES);
    assert_eq!(by_inner_path.matches, 1);
    // A match in only one folder leaves the other folder out.
    let only_work = filter_tree(&tree, "plan", MAX_MATCHES);
    let shown: Vec<&str> = only_work
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(shown, ["Library", "work", "plan.md"]);
    // The folder rows are children of the hidden container, entry 0.
    assert_eq!(only_work.entries[1].parent, Some(0));
}

#[test]
fn the_folder_chain_starts_in_the_named_library_folder() {
    let notes = notes();
    let work = work();
    let notes_path = PathBuf::from(r"C:\notes");
    let work_path = PathBuf::from(r"D:\work");
    let tree = TreeArena::from_library(&[
        LibraryRootView {
            path: &notes_path,
            state: LibraryRootState::Ready(&notes),
        },
        LibraryRootView {
            path: &work_path,
            state: LibraryRootState::Ready(&work),
        },
    ]);
    let chain = tree
        .library_folder_chain(Path::new(r"c:\NOTES"), &["docs".to_owned()])
        .unwrap();
    assert_eq!(names(&tree, &chain), ["notes", "docs"]);
    let root_only = tree.library_folder_chain(&work_path, &[]).unwrap();
    assert_eq!(names(&tree, &root_only), ["work"]);
    assert_eq!(tree.library_folder_chain(Path::new(r"C:\other"), &[]), None);
    assert_eq!(
        tree.library_folder_chain(&notes_path, &["missing".to_owned()]),
        None
    );
}

#[test]
fn the_path_row_names_the_library_folder() {
    let row = breadcrumb_labelled(Some(r"C:\notes"), r"C:\notes\docs\guide.md", "notes");
    let labels: Vec<&str> = row
        .crumbs
        .iter()
        .map(|crumb| crumb.label.as_str())
        .collect();
    assert_eq!(labels, ["notes", "docs"]);
    assert_eq!(row.root, r"C:\notes");
    assert_eq!(row.crumbs[1].folder, ["docs"]);
    let outside = breadcrumb_labelled(Some(r"C:\notes"), r"D:\work\plan.md", "notes");
    assert!(outside.crumbs.is_empty());
    assert_eq!(outside.document, "plan.md");
    assert_eq!(outside.root, "");
    assert_eq!(
        marknexia_win32::breadcrumb::breadcrumb(Some(r"C:\notes"), r"C:\notes\a.md").crumbs[0]
            .label,
        ROOT_LABEL
    );
}

#[test]
fn headers() {
    assert_eq!(library_header(false), "Library");
    assert_eq!(library_header(true), "Library (incomplete)");
}

#[test]
fn zoom_chords_route_to_the_zoom_commands() {
    const OEM_PLUS: u16 = 0xBB;
    const OEM_MINUS: u16 = 0xBD;
    const ADD: u16 = 0x6B;
    const SUBTRACT: u16 = 0x6D;
    const ZERO: u16 = 0x30;
    const NUMPAD0: u16 = 0x60;
    assert_eq!(
        route_chrome_key(OEM_PLUS, true, true, false),
        Some(ChromeCommand::ZoomIn)
    );
    assert_eq!(
        route_chrome_key(ADD, true, true, false),
        Some(ChromeCommand::ZoomIn)
    );
    assert_eq!(
        route_chrome_key(OEM_MINUS, true, true, false),
        Some(ChromeCommand::ZoomOut)
    );
    assert_eq!(
        route_chrome_key(SUBTRACT, true, true, false),
        Some(ChromeCommand::ZoomOut)
    );
    assert_eq!(
        route_chrome_key(ZERO, true, true, false),
        Some(ChromeCommand::ZoomReset)
    );
    assert_eq!(
        route_chrome_key(NUMPAD0, true, true, false),
        Some(ChromeCommand::ZoomReset)
    );
    // The document keeps Ctrl+Plus, Ctrl+Minus and Ctrl+0.
    for key in [OEM_PLUS, OEM_MINUS, ADD, SUBTRACT, ZERO, NUMPAD0] {
        assert_eq!(route_chrome_key(key, true, false, false), None);
        assert_eq!(route_chrome_key(key, false, true, false), None);
        assert_eq!(route_chrome_key(key, true, true, true), None);
    }
    assert!(
        help_text()
            .lines()
            .any(|line| line.starts_with("Ctrl+Shift+Plus"))
    );
}

#[test]
fn the_chrome_dpi_is_the_window_dpi_at_the_zoom() {
    assert_eq!(zoom::scaled_dpi(96, 100), 96);
    assert_eq!(zoom::scaled_dpi(96, 125), 120);
    assert_eq!(zoom::scaled_dpi(144, 125), 180);
    assert_eq!(zoom::scaled_dpi(192, 175), 336);
    assert_eq!(zoom::scaled_dpi(96, 90), 86);
    assert_eq!(zoom::dialog_point_size_for(100), 9);
    assert_eq!(zoom::dialog_point_size_for(175), 16);
    assert_eq!(zoom::dialog_point_size_for(90), 8);
    assert_eq!(zoom::dialog_point_size_for(150), 14);
    assert_eq!(zoom::label(125), "125%");
    // The steps are the documented ones, and a stored value snaps to one.
    assert_eq!(zoom::ZOOM_STEPS, [90, 100, 110, 125, 150, 175]);
    assert_eq!(zoom::set_percent(130), 125);
    assert_eq!(zoom::percent(), 125);
    assert_eq!(zoom::chrome_dpi(96), 120);
    assert_eq!(zoom::set_percent(zoom::DEFAULT_ZOOM), 100);
}
