//! Favorites, section bookmarks and the search history (Rust edition only,
//! COL-1 to COL-9 in `compat/decisions/library-and-home.md`).
//!
//! This module is pure: it holds the model, its limits and the JSON format.
//! `marknexia_files::library_store` owns the file (`library.json`, next to
//! `settings.json` and `reading-state.json`), and the shell decides when to
//! record and when to save.
//!
//! # Model
//!
//! * [`Favorite`]: a document the reader marked. One per document
//!   ([`document_key`]), the most recently added first, at most
//!   [`MAX_FAVORITES`].
//! * [`Bookmark`]: a heading anchor in a document, with the heading text
//!   when it is known. One per (document, anchor), the most recently added
//!   first, at most [`MAX_BOOKMARKS`].
//! * [`SearchEntry`]: a find query. One per query (compared without case),
//!   the most recent first, at most [`MAX_SEARCHES`]. Batch 3 records the
//!   queries; this batch only stores and lists them.
//!
//! # Format
//!
//! A JSON object with `version` 1, `favorites`, `bookmarks` and
//! `searches`. Unknown properties are ignored. A document larger than
//! [`MAX_LIBRARY_BYTES`], a document that is not valid JSON or does not have
//! the expected shape, or a missing version is rejected as a whole
//! ([`LibraryError`]); the caller then starts from an empty library. An
//! entry with an invalid path, anchor or query is dropped on its own.
//!
//! The file is separate from `reading-state.json` so that a build that
//! knows only the reading state (batch 2A) never drops these lists when it
//! rewrites its own file.

use serde::{Deserialize, Serialize};

use crate::reading_state::{MAX_TIMESTAMP, document_key, is_valid_anchor};

/// The file name of the store, next to `settings.json`.
pub const LIBRARY_FILE_NAME: &str = "library.json";
/// The format version that this build reads and writes.
pub const FORMAT_VERSION: u64 = 1;
/// The most favorites kept; the oldest go first.
pub const MAX_FAVORITES: usize = 200;
/// The most bookmarks kept; the oldest go first.
pub const MAX_BOOKMARKS: usize = 500;
/// The most search queries kept; the oldest go first.
pub const MAX_SEARCHES: usize = 100;
/// The longest search query kept, in UTF-8 bytes.
pub const MAX_QUERY_BYTES: usize = 256;
/// The longest heading text kept, in UTF-8 bytes (longer text is cut at a
/// character boundary).
pub const MAX_TITLE_BYTES: usize = 256;
/// Larger files are rejected, and [`Library::to_json`] never writes more.
pub const MAX_LIBRARY_BYTES: usize = 1024 * 1024;

/// A marked document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Favorite {
    path: String,
    key: String,
    added: u64,
}

impl Favorite {
    /// The path as it was marked (for display and to open).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// [`document_key`] of [`Self::path`].
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// When it was marked (Unix seconds).
    #[must_use]
    pub fn added(&self) -> u64 {
        self.added
    }
}

/// A heading of a document the reader marked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bookmark {
    path: String,
    key: String,
    anchor: String,
    title: Option<String>,
    added: u64,
}

impl Bookmark {
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The heading id ([`is_valid_anchor`]).
    #[must_use]
    pub fn anchor(&self) -> &str {
        &self.anchor
    }

    /// The heading text, when it was known.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    #[must_use]
    pub fn added(&self) -> u64 {
        self.added
    }
}

/// A find query.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchEntry {
    query: String,
    at: u64,
}

impl SearchEntry {
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// When it was last searched (Unix seconds).
    #[must_use]
    pub fn at(&self) -> u64 {
        self.at
    }
}

/// True when `query` can be stored: not blank, not longer than
/// [`MAX_QUERY_BYTES`], and without control characters.
#[must_use]
pub fn is_valid_query(query: &str) -> bool {
    !query.trim().is_empty()
        && query.len() <= MAX_QUERY_BYTES
        && !query.chars().any(char::is_control)
}

/// `title` without control characters and surrounding white space, cut to
/// [`MAX_TITLE_BYTES`] at a character boundary; `None` when nothing is left.
#[must_use]
pub fn clean_title(title: &str) -> Option<String> {
    let cleaned: String = title
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let mut cleaned = cleaned.trim();
    if cleaned.len() > MAX_TITLE_BYTES {
        let mut end = MAX_TITLE_BYTES;
        while !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        cleaned = cleaned[..end].trim_end();
    }
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// Why a stored library was not used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LibraryError {
    /// Larger than [`MAX_LIBRARY_BYTES`].
    TooLarge,
    /// Not JSON, or not the expected shape.
    Malformed,
    /// Written by a newer build. The caller must not overwrite it.
    NewerVersion(u64),
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(formatter, "the file is too large"),
            Self::Malformed => write!(formatter, "the file is not valid"),
            Self::NewerVersion(version) => {
                write!(
                    formatter,
                    "a newer version wrote the file (format {version})"
                )
            }
        }
    }
}

impl std::error::Error for LibraryError {}

/// Favorites, bookmarks and the search history.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Library {
    favorites: Vec<Favorite>,
    bookmarks: Vec<Bookmark>,
    searches: Vec<SearchEntry>,
}

impl Library {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The most recently added first.
    #[must_use]
    pub fn favorites(&self) -> &[Favorite] {
        &self.favorites
    }

    /// The most recently added first.
    #[must_use]
    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }

    /// The most recent first.
    #[must_use]
    pub fn searches(&self) -> &[SearchEntry] {
        &self.searches
    }

    #[must_use]
    pub fn is_favorite(&self, path: &str) -> bool {
        document_key(path).is_some_and(|key| self.favorites.iter().any(|item| item.key == key))
    }

    /// Marks `path` at `now`. Returns `false` (and changes nothing) when it
    /// has no [`document_key`] or is already a favorite.
    pub fn add_favorite(&mut self, path: &str, now: u64) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        if self.favorites.iter().any(|item| item.key == key) {
            return false;
        }
        self.favorites.insert(
            0,
            Favorite {
                path: path.to_owned(),
                key,
                added: now.min(MAX_TIMESTAMP),
            },
        );
        self.favorites.truncate(MAX_FAVORITES);
        true
    }

    /// Unmarks `path`. Returns whether it was a favorite.
    pub fn remove_favorite(&mut self, path: &str) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        let before = self.favorites.len();
        self.favorites.retain(|item| item.key != key);
        before != self.favorites.len()
    }

    /// Marks or unmarks `path`. `Some(true)` when it is now a favorite,
    /// `Some(false)` when it no longer is, `None` for a path without a
    /// [`document_key`].
    pub fn toggle_favorite(&mut self, path: &str, now: u64) -> Option<bool> {
        document_key(path)?;
        if self.remove_favorite(path) {
            Some(false)
        } else {
            Some(self.add_favorite(path, now))
        }
    }

    /// Bookmarks `anchor` in `path` at `now`, with the heading `title` when
    /// it is known. A bookmark of the same heading moves to the front and
    /// takes the new title. Returns `false` (and changes nothing) for a path
    /// without a [`document_key`] or an invalid anchor.
    pub fn add_bookmark(
        &mut self,
        path: &str,
        anchor: &str,
        title: Option<&str>,
        now: u64,
    ) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        if !is_valid_anchor(anchor) {
            return false;
        }
        self.bookmarks
            .retain(|item| !(item.key == key && item.anchor == anchor));
        self.bookmarks.insert(
            0,
            Bookmark {
                path: path.to_owned(),
                key,
                anchor: anchor.to_owned(),
                title: title.and_then(clean_title),
                added: now.min(MAX_TIMESTAMP),
            },
        );
        self.bookmarks.truncate(MAX_BOOKMARKS);
        true
    }

    /// True when `anchor` in `path` is bookmarked.
    #[must_use]
    pub fn has_bookmark(&self, path: &str, anchor: &str) -> bool {
        document_key(path).is_some_and(|key| {
            self.bookmarks
                .iter()
                .any(|item| item.key == key && item.anchor == anchor)
        })
    }

    /// Removes the bookmark of `anchor` in `path`. Returns whether there
    /// was one.
    pub fn remove_bookmark(&mut self, path: &str, anchor: &str) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        let before = self.bookmarks.len();
        self.bookmarks
            .retain(|item| !(item.key == key && item.anchor == anchor));
        before != self.bookmarks.len()
    }

    /// Records `query` at `now`: the same query (without case) moves to the
    /// front. Returns `false` (and changes nothing) for an invalid query
    /// ([`is_valid_query`]).
    pub fn record_search(&mut self, query: &str, now: u64) -> bool {
        if !is_valid_query(query) {
            return false;
        }
        let folded = query.to_lowercase();
        self.searches
            .retain(|item| item.query.to_lowercase() != folded);
        self.searches.insert(
            0,
            SearchEntry {
                query: query.to_owned(),
                at: now.min(MAX_TIMESTAMP),
            },
        );
        self.searches.truncate(MAX_SEARCHES);
        true
    }

    /// Removes `query` (compared without case). Returns whether it was
    /// there.
    pub fn remove_search(&mut self, query: &str) -> bool {
        let folded = query.to_lowercase();
        let before = self.searches.len();
        self.searches
            .retain(|item| item.query.to_lowercase() != folded);
        before != self.searches.len()
    }

    /// A document was renamed or moved from `from` to `to` (EDIT-9): its
    /// favorite and its bookmarks follow it. An entry of `to` that already
    /// exists wins over the moved one. Returns whether anything changed.
    pub fn move_document(&mut self, from: &str, to: &str) -> bool {
        let (Some(old), Some(new)) = (document_key(from), document_key(to)) else {
            return false;
        };
        if old == new {
            // Only the spelling changed (letter case): keep the entries and
            // show the new spelling.
            let mut changed = false;
            for item in self.favorites.iter_mut().filter(|item| item.key == old) {
                changed |= item.path != to;
                to.clone_into(&mut item.path);
            }
            for item in self.bookmarks.iter_mut().filter(|item| item.key == old) {
                changed |= item.path != to;
                to.clone_into(&mut item.path);
            }
            return changed;
        }
        let mut changed = false;
        let target_favorite = self.favorites.iter().any(|item| item.key == new);
        if target_favorite {
            let before = self.favorites.len();
            self.favorites.retain(|item| item.key != old);
            changed |= before != self.favorites.len();
        } else {
            for item in self.favorites.iter_mut().filter(|item| item.key == old) {
                to.clone_into(&mut item.path);
                item.key.clone_from(&new);
                changed = true;
            }
        }
        let existing: Vec<String> = self
            .bookmarks
            .iter()
            .filter(|item| item.key == new)
            .map(|item| item.anchor.clone())
            .collect();
        let before = self.bookmarks.len();
        self.bookmarks
            .retain(|item| !(item.key == old && existing.contains(&item.anchor)));
        changed |= before != self.bookmarks.len();
        for item in self.bookmarks.iter_mut().filter(|item| item.key == old) {
            to.clone_into(&mut item.path);
            item.key.clone_from(&new);
            changed = true;
        }
        changed
    }

    /// A document was deleted (EDIT-9): its favorite and its bookmarks go.
    /// Returns whether anything changed.
    pub fn forget_document(&mut self, path: &str) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        let before = (self.favorites.len(), self.bookmarks.len());
        self.favorites.retain(|item| item.key != key);
        self.bookmarks.retain(|item| item.key != key);
        before != (self.favorites.len(), self.bookmarks.len())
    }

    /// Empties the search history. Returns whether it had entries.
    pub fn clear_searches(&mut self) -> bool {
        let had = !self.searches.is_empty();
        self.searches.clear();
        had
    }

    /// The JSON document, at most [`MAX_LIBRARY_BYTES`] long. When the full
    /// library is larger, the oldest entries are left out (searches first,
    /// then bookmarks, then favorites) until it fits.
    #[must_use]
    pub fn to_json(&self) -> Vec<u8> {
        let mut counts = [
            self.favorites.len(),
            self.bookmarks.len(),
            self.searches.len(),
        ];
        loop {
            let bytes = self.serialize(counts);
            if bytes.len() <= MAX_LIBRARY_BYTES || counts == [0, 0, 0] {
                return bytes;
            }
            // Shrink the last list that still has entries.
            if let Some(count) = counts.iter_mut().rev().find(|count| **count > 0) {
                *count = *count * 3 / 4;
            }
        }
    }

    fn serialize(&self, [favorites, bookmarks, searches]: [usize; 3]) -> Vec<u8> {
        let stored = StoredLibrary {
            version: Some(FORMAT_VERSION),
            favorites: self.favorites[..favorites]
                .iter()
                .map(|item| StoredFavorite {
                    path: item.path.clone(),
                    added: item.added,
                })
                .collect(),
            bookmarks: self.bookmarks[..bookmarks]
                .iter()
                .map(|item| StoredBookmark {
                    path: item.path.clone(),
                    anchor: item.anchor.clone(),
                    title: item.title.clone(),
                    added: item.added,
                })
                .collect(),
            searches: self.searches[..searches]
                .iter()
                .map(|item| StoredSearch {
                    query: item.query.clone(),
                    at: item.at,
                })
                .collect(),
        };
        // Serializing plain strings and integers cannot fail.
        serde_json::to_vec(&stored).unwrap_or_default()
    }

    /// Reads a stored library. Invalid entries are dropped, a second entry
    /// for the same item is dropped (the first wins), and the caps apply.
    ///
    /// # Errors
    ///
    /// [`LibraryError`] when the document cannot be used at all.
    pub fn parse(bytes: &[u8]) -> Result<Self, LibraryError> {
        if bytes.len() > MAX_LIBRARY_BYTES {
            return Err(LibraryError::TooLarge);
        }
        let stored: StoredLibrary =
            serde_json::from_slice(bytes).map_err(|_| LibraryError::Malformed)?;
        match stored.version {
            Some(FORMAT_VERSION) => {}
            Some(version) if version > FORMAT_VERSION => {
                return Err(LibraryError::NewerVersion(version));
            }
            _ => return Err(LibraryError::Malformed),
        }
        let mut library = Self::new();
        for item in stored.favorites {
            if library.favorites.len() == MAX_FAVORITES {
                break;
            }
            let Some(key) = document_key(&item.path) else {
                continue;
            };
            if library.favorites.iter().any(|kept| kept.key == key) {
                continue;
            }
            library.favorites.push(Favorite {
                path: item.path,
                key,
                added: item.added.min(MAX_TIMESTAMP),
            });
        }
        for item in stored.bookmarks {
            if library.bookmarks.len() == MAX_BOOKMARKS {
                break;
            }
            let Some(key) = document_key(&item.path) else {
                continue;
            };
            if !is_valid_anchor(&item.anchor)
                || library
                    .bookmarks
                    .iter()
                    .any(|kept| kept.key == key && kept.anchor == item.anchor)
            {
                continue;
            }
            library.bookmarks.push(Bookmark {
                path: item.path,
                key,
                anchor: item.anchor,
                title: item.title.as_deref().and_then(clean_title),
                added: item.added.min(MAX_TIMESTAMP),
            });
        }
        for item in stored.searches {
            if library.searches.len() == MAX_SEARCHES {
                break;
            }
            let folded = item.query.to_lowercase();
            if !is_valid_query(&item.query)
                || library
                    .searches
                    .iter()
                    .any(|kept| kept.query.to_lowercase() == folded)
            {
                continue;
            }
            library.searches.push(SearchEntry {
                query: item.query,
                at: item.at.min(MAX_TIMESTAMP),
            });
        }
        Ok(library)
    }
}

// The stored shape. Unknown properties are ignored (no
// `deny_unknown_fields`) so a later version can add some.

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredLibrary {
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    favorites: Vec<StoredFavorite>,
    #[serde(default)]
    bookmarks: Vec<StoredBookmark>,
    #[serde(default)]
    searches: Vec<StoredSearch>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredFavorite {
    path: String,
    #[serde(default)]
    added: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredBookmark {
    path: String,
    anchor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default)]
    added: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSearch {
    query: String,
    #[serde(default)]
    at: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_document_keeps_its_favorite_and_bookmarks() {
        let mut library = Library::new();
        library.add_favorite("C:\\Docs\\a.md", 1);
        library.add_bookmark("C:\\Docs\\a.md", "intro", Some("Intro"), 2);
        library.add_bookmark("C:\\Docs\\a.md", "end", None, 3);
        library.add_bookmark("C:\\Docs\\b.md", "end", None, 4);
        assert!(library.move_document("c:/docs/A.md", "C:\\Docs\\c.md"));
        assert!(library.is_favorite("C:\\Docs\\c.md"));
        assert!(!library.is_favorite("C:\\Docs\\a.md"));
        assert!(library.has_bookmark("C:\\Docs\\c.md", "intro"));
        assert!(library.has_bookmark("C:\\Docs\\c.md", "end"));
        assert_eq!(library.bookmarks().len(), 3);
        assert_eq!(library.favorites()[0].path(), "C:\\Docs\\c.md");
        // Onto a document that has its own entries: those win.
        assert!(library.move_document("C:\\Docs\\c.md", "C:\\Docs\\b.md"));
        assert_eq!(
            library
                .bookmarks()
                .iter()
                .filter(|item| item.path().ends_with("b.md"))
                .count(),
            2
        );
        assert_eq!(library.bookmarks().len(), 2);
        // A case-only rename keeps the entry and shows the new spelling.
        assert!(library.move_document("C:\\Docs\\b.md", "C:\\Docs\\B.md"));
        assert_eq!(library.favorites()[0].path(), "C:\\Docs\\B.md");
        assert!(!library.move_document("relative.md", "C:\\x.md"));
        assert!(!library.move_document("C:\\none.md", "C:\\x.md"));
    }

    #[test]
    fn a_deleted_document_leaves_the_library() {
        let mut library = Library::new();
        library.add_favorite("C:\\Docs\\a.md", 1);
        library.add_bookmark("C:\\Docs\\a.md", "intro", None, 2);
        library.add_bookmark("C:\\Docs\\b.md", "intro", None, 3);
        assert!(library.forget_document("c:/docs/a.md"));
        assert!(library.favorites().is_empty());
        assert_eq!(library.bookmarks().len(), 1);
        assert!(!library.forget_document("c:/docs/a.md"));
    }

    #[test]
    fn favorites_are_unique_per_document_and_toggle() {
        let mut library = Library::new();
        assert!(library.add_favorite("C:\\Docs\\A.md", 1));
        assert!(!library.add_favorite("c:/docs/a.md", 2));
        assert!(library.is_favorite("C:\\DOCS\\a.md"));
        assert_eq!(library.toggle_favorite("c:/docs/a.md", 3), Some(false));
        assert!(!library.is_favorite("C:\\Docs\\A.md"));
        assert_eq!(library.toggle_favorite("C:\\Docs\\A.md", 4), Some(true));
        assert_eq!(library.toggle_favorite("relative.md", 5), None);
        assert!(!library.add_favorite("relative.md", 5));
        assert_eq!(library.favorites()[0].added(), 4);
    }

    #[test]
    fn favorites_keep_the_newest_and_are_capped() {
        let mut library = Library::new();
        for index in 0..(MAX_FAVORITES + 5) {
            library.add_favorite(&format!("C:\\f\\{index}.md"), index as u64);
        }
        assert_eq!(library.favorites().len(), MAX_FAVORITES);
        assert_eq!(
            library.favorites()[0].path(),
            format!("C:\\f\\{}.md", MAX_FAVORITES + 4)
        );
        assert!(!library.is_favorite("C:\\f\\0.md"));
    }

    #[test]
    fn bookmarks_are_unique_per_heading_and_move_to_the_front() {
        let mut library = Library::new();
        assert!(library.add_bookmark("C:\\a.md", "setup", Some("Setup"), 1));
        assert!(library.add_bookmark("C:\\a.md", "usage", None, 2));
        assert!(library.add_bookmark("c:/A.md", "setup", Some(" Set\tup  "), 3));
        assert_eq!(library.bookmarks().len(), 2);
        assert_eq!(library.bookmarks()[0].anchor(), "setup");
        assert_eq!(library.bookmarks()[0].title(), Some("Set up"));
        assert!(library.has_bookmark("C:\\A.MD", "usage"));
        assert!(!library.add_bookmark("C:\\a.md", "", None, 4));
        assert!(!library.add_bookmark("C:\\a.md", "a\u{0}", None, 4));
        assert!(!library.add_bookmark("a.md", "x", None, 4));
        assert!(library.remove_bookmark("C:\\a.md", "usage"));
        assert!(!library.remove_bookmark("C:\\a.md", "usage"));
    }

    #[test]
    fn titles_are_cleaned_and_cut_at_a_character_boundary() {
        assert_eq!(clean_title("   "), None);
        assert_eq!(clean_title("a\nb").as_deref(), Some("a b"));
        let long = "\u{e9}".repeat(MAX_TITLE_BYTES);
        let cut = clean_title(&long).unwrap();
        assert!(cut.len() <= MAX_TITLE_BYTES);
        assert!(cut.chars().all(|character| character == '\u{e9}'));
    }

    #[test]
    fn searches_ignore_case_and_are_capped() {
        let mut library = Library::new();
        assert!(library.record_search("Install", 1));
        assert!(library.record_search("usage", 2));
        assert!(library.record_search("INSTALL", 3));
        let queries: Vec<&str> = library.searches().iter().map(SearchEntry::query).collect();
        assert_eq!(queries, ["INSTALL", "usage"]);
        assert!(!library.record_search("   ", 4));
        assert!(!library.record_search(&"x".repeat(MAX_QUERY_BYTES + 1), 4));
        assert!(!library.record_search("a\u{7}", 4));
        for index in 0..(MAX_SEARCHES + 3) {
            library.record_search(&format!("q{index}"), 10 + index as u64);
        }
        assert_eq!(library.searches().len(), MAX_SEARCHES);
        assert!(library.remove_search("Q102"));
        assert!(library.clear_searches());
        assert!(!library.clear_searches());
    }

    #[test]
    fn round_trips_through_json() {
        let mut library = Library::new();
        library.add_favorite("C:\\docs\\a.md", 10);
        library.add_favorite("\\\\server\\share\\b.md", 11);
        library.add_bookmark("C:\\docs\\a.md", "setup", Some("Setup"), 12);
        library.add_bookmark("C:\\docs\\a.md", "faq", None, 13);
        library.record_search("needle", 14);
        let json = library.to_json();
        assert_eq!(Library::parse(&json), Ok(library));
    }

    #[test]
    fn hostile_documents_fail_closed() {
        assert_eq!(Library::parse(b"not json"), Err(LibraryError::Malformed));
        assert_eq!(Library::parse(b"{}"), Err(LibraryError::Malformed));
        assert_eq!(
            Library::parse(br#"{"version": 0}"#),
            Err(LibraryError::Malformed)
        );
        assert_eq!(
            Library::parse(br#"{"version": 9}"#),
            Err(LibraryError::NewerVersion(9))
        );
        assert_eq!(
            Library::parse(br#"{"version": 1, "favorites": [{"path": 5}]}"#),
            Err(LibraryError::Malformed)
        );
        assert_eq!(
            Library::parse(&vec![b' '; MAX_LIBRARY_BYTES + 1]),
            Err(LibraryError::TooLarge)
        );
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert_eq!(
            Library::parse(deep.as_bytes()),
            Err(LibraryError::Malformed)
        );
    }

    #[test]
    fn invalid_entries_are_dropped_one_by_one() {
        let library = Library::parse(
            br#"{"version": 1, "future": true,
                "favorites": [{"path": "relative.md"}, {"path": "C:\\a.md", "added": 99999999999999},
                              {"path": "c:/A.md"}],
                "bookmarks": [{"path": "C:\\a.md", "anchor": ""},
                              {"path": "C:\\a.md", "anchor": "x", "title": "\u0001 X "},
                              {"path": "C:\\A.md", "anchor": "x"}],
                "searches": [{"query": " "}, {"query": "Find"}, {"query": "find"}]}"#,
        )
        .unwrap();
        assert_eq!(library.favorites().len(), 1);
        assert_eq!(library.favorites()[0].added(), MAX_TIMESTAMP);
        assert_eq!(library.bookmarks().len(), 1);
        assert_eq!(library.bookmarks()[0].title(), Some("X"));
        assert_eq!(library.searches().len(), 1);
        assert_eq!(library.searches()[0].query(), "Find");
    }

    #[test]
    fn output_never_exceeds_the_size_cap() {
        let mut library = Library::new();
        let long = "a".repeat(4_000);
        for index in 0..MAX_FAVORITES {
            library.add_favorite(&format!("C:\\{long}\\{index}.md"), index as u64);
        }
        for index in 0..MAX_BOOKMARKS {
            library.add_bookmark(&format!("C:\\{long}\\{index}.md"), "h", None, index as u64);
        }
        let json = library.to_json();
        assert!(json.len() <= MAX_LIBRARY_BYTES);
        let parsed = Library::parse(&json).unwrap();
        // Favorites are kept before bookmarks.
        assert_eq!(parsed.favorites().len(), MAX_FAVORITES);
        assert!(parsed.bookmarks().len() < MAX_BOOKMARKS);
        assert_eq!(parsed.bookmarks()[0], library.bookmarks()[0]);
    }
}
