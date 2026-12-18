//! The model behind the Search documents dialog (Rust edition only, FTS-1
//! to FTS-12 in `compat/decisions/full-text-search.md`): which folders are
//! indexed, the scopes the user can pick, and the texts the dialog shows.
//!
//! Pure: no window, no file access. `window/chrome/search.rs` owns the
//! dialog and the worker thread.

use std::path::{Path, PathBuf};

use marknexia_core::full_text::{SearchOutcome, SearchResult};
use marknexia_files::{full_text_walk::RefreshReport, shell_store::root_contains};

/// The dialog title (also its UI Automation name).
pub const SEARCH_TITLE: &str = "Search documents";
/// Shown when the query is empty.
pub const EMPTY_QUERY_TEXT: &str = "Type the text to search for.";
/// Shown when there is nothing to search.
pub const NO_FOLDERS_TEXT: &str =
    "There is nothing to search yet. Add a library folder or open a repository or a document.";

/// Where a search looks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchScope {
    /// Every library folder, the open repository and the current
    /// document's folder.
    All,
    /// One folder (a library folder or the open repository) and its
    /// subfolders.
    Folder(PathBuf),
    /// The folder that holds the current document, and its subfolders.
    DocumentFolder(PathBuf),
    /// The current document only.
    Document(PathBuf),
}

impl SearchScope {
    /// True when `path` is in this scope.
    #[must_use]
    pub fn contains(&self, path: &Path) -> bool {
        let text = path.to_string_lossy();
        match self {
            Self::All => true,
            Self::Folder(root) | Self::DocumentFolder(root) => {
                root_contains(&root.to_string_lossy(), &text)
            }
            Self::Document(document) => same_path(document, path),
        }
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    marknexia_core::full_text::path_key(left) == marknexia_core::full_text::path_key(right)
}

/// One entry of the "Look in" list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeChoice {
    pub label: String,
    pub scope: SearchScope,
}

/// The folder name of `path` for display (the path itself for a drive or
/// share root).
#[must_use]
pub fn folder_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What the shell knows when the dialog opens.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchContext {
    /// The library folders, in display order.
    pub library: Vec<PathBuf>,
    /// The open repository folder, when there is one.
    pub repository: Option<PathBuf>,
    /// The active tab's document, when it shows a file.
    pub document: Option<PathBuf>,
}

impl SearchContext {
    fn covered(&self, path: &Path) -> bool {
        let text = path.to_string_lossy();
        self.library
            .iter()
            .chain(self.repository.iter())
            .any(|root| root_contains(&root.to_string_lossy(), &text))
    }

    /// The folders the index covers: the library folders, the repository
    /// (unless a library folder holds it) and the current document's folder
    /// (unless one of those holds it). No folder twice.
    #[must_use]
    pub fn index_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        let push = |roots: &mut Vec<PathBuf>, path: &Path| {
            let text = path.to_string_lossy();
            if !roots
                .iter()
                .any(|root| root_contains(&root.to_string_lossy(), &text))
            {
                // A new root may hold earlier ones: keep only the outer one.
                roots.retain(|root| !root_contains(&text, &root.to_string_lossy()));
                roots.push(path.to_path_buf());
            }
        };
        for root in self.library.iter().chain(self.repository.iter()) {
            push(&mut roots, root);
        }
        if let Some(folder) = self.document_folder()
            && !self.covered(&folder)
        {
            push(&mut roots, &folder);
        }
        roots
    }

    fn document_folder(&self) -> Option<PathBuf> {
        self.document
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    /// The "Look in" list: all, each library folder, the repository (when
    /// it is not a library folder), the current document's folder and the
    /// current document.
    #[must_use]
    pub fn scope_choices(&self) -> Vec<ScopeChoice> {
        let mut choices = vec![ScopeChoice {
            label: "All library folders and open documents".to_owned(),
            scope: SearchScope::All,
        }];
        for root in &self.library {
            choices.push(ScopeChoice {
                label: format!("Library folder: {}", folder_label(root)),
                scope: SearchScope::Folder(root.clone()),
            });
        }
        if let Some(repository) = &self.repository
            && !self.library.iter().any(|root| {
                marknexia_files::shell_store::same_root(
                    &root.to_string_lossy(),
                    &repository.to_string_lossy(),
                )
            })
        {
            choices.push(ScopeChoice {
                label: format!("Open repository: {}", folder_label(repository)),
                scope: SearchScope::Folder(repository.clone()),
            });
        }
        if let Some(folder) = self.document_folder() {
            choices.push(ScopeChoice {
                label: format!("Current document's folder: {}", folder_label(&folder)),
                scope: SearchScope::DocumentFolder(folder),
            });
        }
        if let Some(document) = &self.document {
            choices.push(ScopeChoice {
                label: format!("Current document: {}", folder_label(document)),
                scope: SearchScope::Document(document.clone()),
            });
        }
        choices
    }

    /// The display name of a result's file: its path below the deepest
    /// index root that holds it, else its file name.
    #[must_use]
    pub fn display_name(&self, path: &Path, roots: &[PathBuf]) -> String {
        let text = path.to_string_lossy();
        roots
            .iter()
            .filter(|root| root_contains(&root.to_string_lossy(), &text))
            .max_by_key(|root| root.as_os_str().len())
            .and_then(|root| path.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty())
            .map_or_else(
                || folder_label(path),
                |relative| relative.to_string_lossy().into_owned(),
            )
    }
}

/// The three columns of one result row: document, heading, match.
#[must_use]
pub fn result_columns(
    context: &SearchContext,
    roots: &[PathBuf],
    result: &SearchResult,
) -> [String; 3] {
    [
        context.display_name(&result.path, roots),
        result
            .heading
            .as_ref()
            .map_or_else(String::new, |heading| heading.text.clone()),
        format!("Line {}: {}", result.line, result.snippet),
    ]
}

/// The heading anchor to scroll to when a result opens; `None` for a match
/// above the first heading (the document opens at the top).
#[must_use]
pub fn result_fragment(result: &SearchResult) -> Option<String> {
    result
        .heading
        .as_ref()
        .map(|heading| heading.slug.clone())
        .filter(|slug| !slug.is_empty())
}

/// The status line while the index is being brought up to date.
#[must_use]
pub fn indexing_text(checked: usize) -> String {
    if checked == 0 {
        "Indexing documents\u{2026}".to_owned()
    } else {
        format!("Indexing documents\u{2026} {checked} files checked")
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The status line after a search: the counts, then what limited it.
#[must_use]
pub fn outcome_text(outcome: &SearchOutcome, report: &RefreshReport) -> String {
    let mut parts = Vec::new();
    if outcome.documents == 0 {
        parts.push("No matches.".to_owned());
    } else {
        parts.push(format!(
            "{} in {}.",
            plural(outcome.total_matches, "match", "matches"),
            plural(outcome.documents, "document", "documents")
        ));
    }
    if outcome.truncated {
        parts.push(format!("Showing the first {}.", outcome.results.len()));
    }
    if !report.unavailable.is_empty() {
        parts.push(format!(
            "{} could not be searched.",
            plural(report.unavailable.len(), "folder", "folders")
        ));
    }
    let skipped = report.too_large + report.unreadable;
    if skipped > 0 {
        parts.push(format!(
            "{} skipped (too large or unreadable).",
            plural(skipped, "file was", "files were")
        ));
    }
    if report.index_full > 0 {
        parts.push("The index is full; some documents are not searched.".to_owned());
    }
    if report.limits_hit {
        parts.push("Some folders are too large to search completely.".to_owned());
    }
    if outcome.cancelled || report.cancelled {
        parts.push("The search was stopped.".to_owned());
    }
    parts.join(" ")
}
