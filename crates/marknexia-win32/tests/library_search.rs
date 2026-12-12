//! The Search documents model (FTS-1, FTS-6, FTS-7, FTS-8): scopes, the
//! index roots, result rows, status text and the accelerator.

use std::path::{Path, PathBuf};

use marknexia_core::full_text::{Heading, SearchOutcome, SearchResult};
use marknexia_files::full_text_walk::RefreshReport;
use marknexia_win32::{
    chrome_model::{ChromeCommand, route_chrome_key},
    library_search::{
        SearchContext, SearchScope, indexing_text, outcome_text, result_columns, result_fragment,
    },
};

fn path(text: &str) -> PathBuf {
    PathBuf::from(text)
}

fn context() -> SearchContext {
    SearchContext {
        library: vec![path(r"C:\Notes"), path(r"D:\Docs")],
        repository: Some(path(r"E:\Repo")),
        document: Some(path(r"F:\Loose\readme.md")),
    }
}

#[test]
fn the_index_covers_each_outer_root_once() {
    assert_eq!(
        context().index_roots(),
        [
            path(r"C:\Notes"),
            path(r"D:\Docs"),
            path(r"E:\Repo"),
            path(r"F:\Loose"),
        ]
    );
    // The repository and the document are inside a library folder; an
    // inner library folder gives way to an outer one.
    let nested = SearchContext {
        library: vec![path(r"C:\Notes\Work"), path(r"C:\Notes")],
        repository: Some(path(r"c:\notes\work\repo")),
        document: Some(path(r"C:\Notes\Work\a.md")),
    };
    assert_eq!(nested.index_roots(), [path(r"C:\Notes")]);
    // A sibling whose name starts with a root's name is a different root.
    let siblings = SearchContext {
        library: vec![path(r"C:\Notes"), path(r"C:\NotesOld")],
        ..SearchContext::default()
    };
    assert_eq!(siblings.index_roots().len(), 2);
    assert!(SearchContext::default().index_roots().is_empty());
}

#[test]
fn the_scope_list_offers_each_place_once() {
    let choices = context().scope_choices();
    let scopes: Vec<_> = choices.iter().map(|choice| choice.scope.clone()).collect();
    assert_eq!(
        scopes,
        [
            SearchScope::All,
            SearchScope::Folder(path(r"C:\Notes")),
            SearchScope::Folder(path(r"D:\Docs")),
            SearchScope::Folder(path(r"E:\Repo")),
            SearchScope::DocumentFolder(path(r"F:\Loose")),
            SearchScope::Document(path(r"F:\Loose\readme.md")),
        ]
    );
    assert!(choices.iter().all(|choice| !choice.label.is_empty()));
    // A repository that is a library folder is not listed twice.
    let same = SearchContext {
        library: vec![path(r"C:\Repo")],
        repository: Some(path(r"c:\repo\")),
        document: None,
    };
    assert_eq!(same.scope_choices().len(), 2);
}

#[test]
fn scopes_hold_the_right_documents() {
    let folder = SearchScope::Folder(path(r"C:\Notes"));
    assert!(folder.contains(Path::new(r"C:\Notes\a.md")));
    assert!(folder.contains(Path::new(r"c:\notes\deep\b.md")));
    assert!(!folder.contains(Path::new(r"C:\NotesOld\a.md")));
    assert!(!folder.contains(Path::new(r"D:\a.md")));
    let document = SearchScope::Document(path(r"C:\Notes\a.md"));
    assert!(document.contains(Path::new(r"c:\NOTES\A.md")));
    assert!(!document.contains(Path::new(r"C:\Notes\b.md")));
    assert!(SearchScope::All.contains(Path::new(r"Z:\x.md")));
}

#[test]
fn rows_show_the_file_heading_and_match() {
    let context = context();
    let roots = context.index_roots();
    let result = SearchResult {
        path: path(r"C:\Notes\guides\setup.md"),
        line: 12,
        heading: Some(Heading {
            level: 2,
            text: "Install steps".to_owned(),
            slug: "install-steps".to_owned(),
        }),
        snippet: "run the installer".to_owned(),
    };
    assert_eq!(
        result_columns(&context, &roots, &result),
        [
            r"guides\setup.md".to_owned(),
            "Install steps".to_owned(),
            "Line 12: run the installer".to_owned(),
        ]
    );
    assert_eq!(result_fragment(&result).as_deref(), Some("install-steps"));
    let top = SearchResult {
        heading: None,
        ..result
    };
    assert_eq!(result_fragment(&top), None);
    assert_eq!(
        context.display_name(Path::new(r"X:\elsewhere\file.md"), &roots),
        "file.md"
    );
}

#[test]
fn the_status_names_counts_and_limits() {
    assert!(indexing_text(0).starts_with("Indexing documents"));
    assert!(indexing_text(400).contains("400 files checked"));
    let none = outcome_text(&SearchOutcome::default(), &RefreshReport::default());
    assert_eq!(none, "No matches.");
    let outcome = SearchOutcome {
        total_matches: 3,
        documents: 1,
        truncated: true,
        ..SearchOutcome::default()
    };
    let report = RefreshReport {
        unavailable: vec![path(r"Q:\gone")],
        too_large: 1,
        unreadable: 1,
        index_full: 2,
        ..RefreshReport::default()
    };
    let text = outcome_text(&outcome, &report);
    assert!(text.starts_with("3 matches in 1 document."), "{text}");
    assert!(text.contains("Showing the first"), "{text}");
    assert!(text.contains("1 folder could not be searched."), "{text}");
    assert!(text.contains("2 files were skipped"), "{text}");
    assert!(text.contains("The index is full"), "{text}");
}

#[test]
fn ctrl_shift_f_opens_the_search() {
    const VK_F: u16 = 0x46;
    assert_eq!(
        route_chrome_key(VK_F, true, true, false),
        Some(ChromeCommand::SearchDocuments)
    );
    // Ctrl+F stays the find bar of the document.
    assert_eq!(route_chrome_key(VK_F, true, false, false), None);
    assert_eq!(route_chrome_key(VK_F, true, true, true), None);
}
