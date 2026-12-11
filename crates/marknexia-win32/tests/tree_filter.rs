//! The repository tree filter: matching rules and tree reduction.

use std::path::PathBuf;

use marknexia_files::repository::{LimitsHit, RepositoryTree, RepositoryTreeNode};
use marknexia_win32::{
    chrome_model::TreeArena,
    tree_filter::{
        MAX_MATCHES, filter_tree, fold_query, match_summary, normalize_query, path_matches,
    },
};

fn node(name: &str, folder: bool, children: Vec<RepositoryTreeNode>) -> RepositoryTreeNode {
    RepositoryTreeNode {
        display_name: name.to_owned(),
        full_path: PathBuf::from(format!(r"C:\repo\{name}")),
        is_folder: folder,
        children,
    }
}

fn file(name: &str) -> RepositoryTreeNode {
    node(name, false, Vec::new())
}

fn folder(name: &str, children: Vec<RepositoryTreeNode>) -> RepositoryTreeNode {
    node(name, true, children)
}

fn arena(children: Vec<RepositoryTreeNode>) -> TreeArena {
    TreeArena::from_tree(RepositoryTree {
        root: RepositoryTreeNode {
            display_name: "repo".to_owned(),
            full_path: PathBuf::from(r"C:\repo"),
            is_folder: true,
            children,
        },
        limits_hit: LimitsHit::default(),
    })
}

/// docs/{guide.md, api/{Reference.md, notes.txt}}, src/lib.rs, README.md
fn sample() -> TreeArena {
    arena(vec![
        folder(
            "docs",
            vec![
                file("guide.md"),
                folder("api", vec![file("Reference.md"), file("notes.txt")]),
            ],
        ),
        folder("src", vec![file("lib.rs")]),
        file("README.md"),
    ])
}

fn names(view: &marknexia_win32::tree_filter::FilterView) -> Vec<&str> {
    view.entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

#[test]
fn query_is_trimmed_and_uses_forward_slashes() {
    assert_eq!(normalize_query("  docs\\guide  "), "docs/guide");
    assert_eq!(normalize_query("   "), "");
    assert_eq!(fold_query(" DOCS\\Guide "), "docs/guide");
}

#[test]
fn path_matching_ignores_case_and_finds_names_and_paths() {
    let query = fold_query("GUIDE");
    assert!(path_matches("docs/Guide.md", &query));
    assert!(!path_matches("docs/api.md", &query));
    let by_path = fold_query("docs/api");
    assert!(path_matches("docs/api/Reference.md", &by_path));
    assert!(path_matches("anything", &fold_query("")));
}

#[test]
fn a_match_keeps_its_parent_folders_and_nothing_else() {
    let view = filter_tree(&sample(), "reference", MAX_MATCHES);
    assert_eq!(names(&view), ["repo", "docs", "api", "Reference.md"]);
    assert_eq!(view.matches, 1);
    assert!(!view.truncated);
    // Parents come before children and link by position.
    let parents: Vec<Option<usize>> = view.entries.iter().map(|entry| entry.parent).collect();
    assert_eq!(parents, [None, Some(0), Some(1), Some(2)]);
    assert!(view.entries[0].has_children);
    assert!(view.entries[2].has_children);
    assert!(!view.entries[3].has_children);
}

#[test]
fn the_query_matches_the_relative_path_not_only_the_name() {
    let view = filter_tree(&sample(), "docs/", MAX_MATCHES);
    assert_eq!(
        names(&view),
        [
            "repo",
            "docs",
            "guide.md",
            "api",
            "Reference.md",
            "notes.txt"
        ]
    );
    assert_eq!(view.matches, 3);
    // A backslash works like a slash.
    let backslash = filter_tree(&sample(), "docs\\api", MAX_MATCHES);
    assert_eq!(
        names(&backslash),
        ["repo", "docs", "api", "Reference.md", "notes.txt"]
    );
}

#[test]
fn folders_do_not_match_on_their_own() {
    // "src" is a folder name and also in the path of lib.rs: lib.rs matches
    // through its path. A folder without matching files stays hidden.
    let view = filter_tree(&sample(), "api", MAX_MATCHES);
    assert_eq!(
        names(&view),
        ["repo", "docs", "api", "Reference.md", "notes.txt"]
    );
    let empty_folder = arena(vec![folder("target", Vec::new()), file("a.md")]);
    let view = filter_tree(&empty_folder, "target", MAX_MATCHES);
    assert_eq!(view.matches, 0);
    assert!(view.entries.is_empty());
}

#[test]
fn no_match_gives_an_empty_view() {
    let view = filter_tree(&sample(), "zzz", MAX_MATCHES);
    assert!(view.entries.is_empty());
    assert_eq!(view.matches, 0);
    assert_eq!(view.heading("Repository"), "Repository \u{2014} no matches");
}

#[test]
fn matches_keep_tree_order() {
    let view = filter_tree(&sample(), ".", MAX_MATCHES);
    assert_eq!(
        names(&view),
        [
            "repo",
            "docs",
            "guide.md",
            "api",
            "Reference.md",
            "notes.txt",
            "src",
            "lib.rs",
            "README.md",
        ]
    );
    assert_eq!(view.matches, 5);
    let folders: Vec<usize> = view.folder_indices().collect();
    assert_eq!(folders.len(), 4);
}

#[test]
fn many_matches_are_capped_and_flagged() {
    let files: Vec<RepositoryTreeNode> = (0..50).map(|n| file(&format!("note{n}.md"))).collect();
    let view = filter_tree(&arena(files), "note", 10);
    assert_eq!(view.matches, 10);
    assert!(view.truncated);
    // The root and ten files.
    assert_eq!(view.entries.len(), 11);
    assert_eq!(
        view.heading("Repository"),
        "Repository \u{2014} first 10 matches"
    );
}

#[test]
fn an_empty_arena_gives_an_empty_view() {
    let view = filter_tree(&TreeArena::default(), "a", MAX_MATCHES);
    assert!(view.entries.is_empty());
}

#[test]
fn deep_trees_filter_without_recursion() {
    let mut deepest = file("leaf.md");
    for depth in 0..10_000 {
        deepest = folder(&format!("d{depth}"), vec![deepest]);
    }
    let arena = TreeArena::from_tree(RepositoryTree {
        root: deepest,
        limits_hit: LimitsHit::default(),
    });
    let view = filter_tree(&arena, "leaf", MAX_MATCHES);
    assert_eq!(view.matches, 1);
    assert_eq!(view.entries.len(), 10_001);
}

#[test]
fn match_summaries_are_short_and_grouped() {
    assert_eq!(match_summary(0, false), "no matches");
    assert_eq!(match_summary(1, false), "1 match");
    assert_eq!(match_summary(12, false), "12 matches");
    assert_eq!(match_summary(1_234, false), "1,234 matches");
    assert_eq!(match_summary(2_000, true), "first 2,000 matches");
}
