//! Recent library search queries (Rust edition only, FTS-10 in
//! `compat/decisions/full-text-search.md`).
//!
//! This module is pure: the model, its limits and the JSON format.
//! `marknexia_files::search_history_store` owns the file
//! (`rust-search-history.json`, next to `settings.json`).
//!
//! The store is deliberately small and on its own, so that a later library
//! page can share it (or replace it) without touching the search itself.
//!
//! # Format
//!
//! `{"version":1,"queries":["newest","older",...]}`. Unknown properties are
//! ignored. A file larger than [`MAX_HISTORY_BYTES`], a file that is not
//! JSON of that shape, or a missing version is rejected as a whole
//! ([`SearchHistoryError`]); the caller then starts empty. An entry that is
//! not a usable query is dropped on its own.

use serde::{Deserialize, Serialize};

use crate::full_text::MAX_QUERY_CHARS;

/// The file name, next to `settings.json`.
pub const SEARCH_HISTORY_FILE_NAME: &str = "rust-search-history.json";
/// The format version this build reads and writes.
pub const FORMAT_VERSION: u64 = 1;
/// The most queries kept; the oldest go first.
pub const MAX_HISTORY_ENTRIES: usize = 50;
/// Larger files are rejected.
pub const MAX_HISTORY_BYTES: usize = 64 * 1024;

/// Why a history file could not be used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchHistoryError {
    TooLarge,
    Malformed,
    /// Written by a newer build; the caller must not overwrite it.
    NewerVersion(u64),
}

impl std::fmt::Display for SearchHistoryError {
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

impl std::error::Error for SearchHistoryError {}

/// The recent queries, newest first, unique, at most
/// [`MAX_HISTORY_ENTRIES`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchHistory {
    queries: Vec<String>,
}

#[derive(Deserialize)]
struct Stored {
    version: Option<u64>,
    #[serde(default)]
    queries: Vec<serde_json::Value>,
}

#[derive(Serialize)]
struct Written<'a> {
    version: u64,
    queries: &'a [String],
}

/// The stored form of a query: control characters removed, trimmed, at most
/// [`MAX_QUERY_CHARS`] characters; `None` when nothing is left.
#[must_use]
pub fn normalize_query(query: &str) -> Option<String> {
    let cleaned: String = query
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    let cut: String = trimmed.chars().take(MAX_QUERY_CHARS).collect();
    let cut = cut.trim();
    (!cut.is_empty()).then(|| cut.to_owned())
}

impl SearchHistory {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Newest first.
    #[must_use]
    pub fn queries(&self) -> &[String] {
        &self.queries
    }

    /// Puts `query` first. An equal entry moves up instead of repeating.
    /// Returns whether the list changed.
    pub fn record(&mut self, query: &str) -> bool {
        let Some(query) = normalize_query(query) else {
            return false;
        };
        if self.queries.first() == Some(&query) {
            return false;
        }
        self.queries.retain(|existing| *existing != query);
        self.queries.insert(0, query);
        self.queries.truncate(MAX_HISTORY_ENTRIES);
        true
    }

    /// Removes every entry. Returns whether the list changed.
    pub fn clear(&mut self) -> bool {
        let changed = !self.queries.is_empty();
        self.queries.clear();
        changed
    }

    /// Reads the file text.
    ///
    /// # Errors
    ///
    /// [`SearchHistoryError`] when the text cannot be used (see the module
    /// notes).
    pub fn parse(bytes: &[u8]) -> Result<Self, SearchHistoryError> {
        if bytes.len() > MAX_HISTORY_BYTES {
            return Err(SearchHistoryError::TooLarge);
        }
        let stored: Stored =
            serde_json::from_slice(bytes).map_err(|_| SearchHistoryError::Malformed)?;
        match stored.version {
            Some(FORMAT_VERSION) => {}
            Some(version) if version > FORMAT_VERSION => {
                return Err(SearchHistoryError::NewerVersion(version));
            }
            _ => return Err(SearchHistoryError::Malformed),
        }
        let mut queries: Vec<String> = Vec::new();
        for value in stored.queries {
            if queries.len() == MAX_HISTORY_ENTRIES {
                break;
            }
            let Some(query) = value.as_str().and_then(normalize_query) else {
                continue;
            };
            if !queries.contains(&query) {
                queries.push(query);
            }
        }
        Ok(Self { queries })
    }

    /// The file text. Always below [`MAX_HISTORY_BYTES`]: 50 queries of at
    /// most 200 characters, escaped, fit.
    #[must_use]
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(&Written {
            version: FORMAT_VERSION,
            queries: &self.queries,
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_dedups_and_bounds() {
        let mut history = SearchHistory::new();
        assert!(history.record(" alpha "));
        assert!(!history.record("alpha"));
        assert!(history.record("beta"));
        assert!(history.record("alpha"));
        assert_eq!(history.queries(), ["alpha", "beta"]);
        assert!(!history.record("  \t "));
        for index in 0..100 {
            history.record(&format!("q{index}"));
        }
        assert_eq!(history.queries().len(), MAX_HISTORY_ENTRIES);
        assert_eq!(history.queries()[0], "q99");
    }

    #[test]
    fn the_format_round_trips_and_fails_closed() {
        let mut history = SearchHistory::new();
        history.record("one \"quoted\"");
        history.record("two");
        let parsed = SearchHistory::parse(&history.to_json()).unwrap();
        assert_eq!(parsed, history);
        assert_eq!(
            SearchHistory::parse(b"{").unwrap_err(),
            SearchHistoryError::Malformed
        );
        assert_eq!(
            SearchHistory::parse(br#"{"queries":[]}"#).unwrap_err(),
            SearchHistoryError::Malformed
        );
        assert_eq!(
            SearchHistory::parse(br#"{"version":9,"queries":[]}"#).unwrap_err(),
            SearchHistoryError::NewerVersion(9)
        );
        let tolerant =
            SearchHistory::parse(br#"{"version":1,"queries":["a",3,"","a","b"],"x":1}"#).unwrap();
        assert_eq!(tolerant.queries(), ["a", "b"]);
        assert_eq!(
            SearchHistory::parse(&vec![b' '; MAX_HISTORY_BYTES + 1]).unwrap_err(),
            SearchHistoryError::TooLarge
        );
    }

    #[test]
    fn the_largest_history_fits_the_file_limit() {
        let mut history = SearchHistory::new();
        for index in 0..MAX_HISTORY_ENTRIES {
            history.record(&format!("{index}{}", "\u{1}\"\\".repeat(100)));
        }
        assert!(history.to_json().len() <= MAX_HISTORY_BYTES);
    }
}
