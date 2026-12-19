//! Reading progress per document and the saved tab session (Rust edition
//! only, RS-1 to RS-9 in `compat/decisions/reading-progress-and-session.md`).
//!
//! This module is pure: it holds the model, its limits and the JSON format.
//! `marknexia_files::reading_state_store` owns the file
//! (`reading-state.json`, next to `settings.json`), and the shell decides
//! when to record and when to save.
//!
//! # Model
//!
//! * One [`DocumentRecord`] per document, keyed by [`document_key`]: the
//!   lexical canonical form of its absolute path. A record holds the last
//!   reading position, the time the document was last opened and the time
//!   its position last changed.
//! * The records are kept in least-recently-used order (the most recent
//!   first) and capped at [`MAX_DOCUMENTS`].
//! * One [`Session`]: the open tabs (path and position), in tab order, and
//!   the active tab. It is capped at [`MAX_SESSION_TABS`]. It may also hold
//!   the side-by-side layout ([`SplitSession`]): the right pane's document
//!   and position, the divider ratio, synchronized scrolling and which
//!   pane had the focus. Files without it load as a single-pane session.
//! * The "Restore open tabs at start" choice (default on).
//!
//! # Format
//!
//! A JSON object with `version` 1, `restoreTabs`, `session` and
//! `documents`. Unknown properties are ignored, so a later version can add
//! properties. A document larger than [`MAX_STATE_BYTES`], a document that
//! is not valid JSON or does not have the expected shape, or a missing
//! version is rejected as a whole ([`ReadingStateError`]); the caller then
//! starts from an empty state. A record whose path is not an absolute local
//! or UNC path is dropped on its own.
//!
//! The settings file (`settings.json`, shared with the .NET edition) is not
//! changed.

use serde::{Deserialize, Serialize};

use crate::recent::is_acceptable_path;

/// The file name of the store, next to `settings.json`.
pub const READING_STATE_FILE_NAME: &str = "reading-state.json";
/// The format version that this build reads and writes.
pub const FORMAT_VERSION: u64 = 1;
/// The most documents kept; the least recently used go first.
pub const MAX_DOCUMENTS: usize = 500;
/// The most tabs kept in the saved session.
pub const MAX_SESSION_TABS: usize = 64;
/// Larger files are rejected, and [`ReadingState::to_json`] never writes
/// more: it drops the least recently used documents first.
pub const MAX_STATE_BYTES: usize = 2 * 1024 * 1024;
/// The longest heading anchor kept, in UTF-8 bytes.
pub const MAX_ANCHOR_BYTES: usize = 256;
/// [`ReadingPosition::anchor_part`] is in units of 1/10 000 of a section.
pub const ANCHOR_PART_SCALE: u32 = 10_000;
/// Later timestamps (Unix seconds) are clamped to this value (the year
/// 2500), so a hostile file cannot put a document first for ever.
pub const MAX_TIMESTAMP: u64 = 16_725_225_600;

/// True when `anchor` can be stored as a heading anchor: not empty, not
/// longer than [`MAX_ANCHOR_BYTES`], and without control characters.
#[must_use]
pub fn is_valid_anchor(anchor: &str) -> bool {
    !anchor.is_empty() && anchor.len() <= MAX_ANCHOR_BYTES && !anchor.chars().any(char::is_control)
}

/// The key of a document: the lexical canonical form of `path`, or `None`
/// when `path` is not an absolute drive or UNC path
/// ([`is_acceptable_path`]).
///
/// The rules: `/` becomes `\`; empty and `.` components are removed; `..`
/// removes the component before it (a `..` above the root returns `None`);
/// ASCII letters become lower case. Non-ASCII letters are not folded, so
/// two names that NTFS keeps apart never share a key. The file system is
/// not touched: a link or a short (8.3) name is not resolved.
#[must_use]
pub fn document_key(path: &str) -> Option<String> {
    if !is_acceptable_path(path) {
        return None;
    }
    let unified = path.replace('/', "\\");
    let (prefix, rest) = if let Some(body) = unified.strip_prefix("\\\\") {
        let mut parts = body.splitn(3, '\\');
        let server = parts.next().filter(|part| !part.is_empty())?;
        let share = parts.next().filter(|part| !part.is_empty())?;
        (
            format!("\\\\{server}\\{share}"),
            parts.next().unwrap_or_default(),
        )
    } else {
        (unified.get(..2)?.to_owned(), unified.get(3..)?)
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            _ => segments.push(segment),
        }
    }
    let mut key = prefix;
    for segment in segments {
        key.push('\\');
        key.push_str(segment);
    }
    key.make_ascii_lowercase();
    Some(key)
}

/// Where the reader is in a document.
///
/// `top` and `max_top` are CSS pixels: the scroll offset and the largest
/// offset (0 when the document fits in the window). `anchor` is the id of
/// the last heading at or above the top of the window, and `anchor_part`
/// is how far the window top is from that heading to the next one, in
/// units of 1/[`ANCHOR_PART_SCALE`]. The shell restores the anchor first,
/// so a different window size or text size still shows the same text, and
/// uses `top / max_top` when the anchor is gone.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ReadingPosition {
    top: u32,
    max_top: u32,
    anchor: Option<String>,
    anchor_part: u32,
}

impl ReadingPosition {
    /// A position. An invalid anchor ([`is_valid_anchor`]) is dropped, and
    /// `anchor_part` is clamped to [`ANCHOR_PART_SCALE`] (0 without an
    /// anchor).
    #[must_use]
    pub fn new(top: u32, max_top: u32, anchor: Option<&str>, anchor_part: u32) -> Self {
        let anchor = anchor.filter(|anchor| is_valid_anchor(anchor));
        Self {
            top,
            max_top,
            anchor_part: if anchor.is_some() {
                anchor_part.min(ANCHOR_PART_SCALE)
            } else {
                0
            },
            anchor: anchor.map(str::to_owned),
        }
    }

    #[must_use]
    pub fn top(&self) -> u32 {
        self.top
    }

    #[must_use]
    pub fn max_top(&self) -> u32 {
        self.max_top
    }

    #[must_use]
    pub fn anchor(&self) -> Option<&str> {
        self.anchor.as_deref()
    }

    #[must_use]
    pub fn anchor_part(&self) -> u32 {
        self.anchor_part
    }

    /// The share of the document read, 0 to 100, as the status bar shows
    /// it: 100 when the document fits in the window.
    #[must_use]
    pub fn percent(&self) -> u8 {
        if self.max_top == 0 {
            return 100;
        }
        let top = u64::from(self.top.min(self.max_top));
        u8::try_from(top * 100 / u64::from(self.max_top)).unwrap_or(100)
    }

    /// `top / max_top` in units of 1/[`ANCHOR_PART_SCALE`] (0 when the
    /// document fits): the fallback when the anchor is gone.
    #[must_use]
    pub fn ratio(&self) -> u32 {
        if self.max_top == 0 {
            return 0;
        }
        let top = u64::from(self.top.min(self.max_top));
        u32::try_from(top * u64::from(ANCHOR_PART_SCALE) / u64::from(self.max_top))
            .unwrap_or(ANCHOR_PART_SCALE)
    }

    /// True at the start of the document: nothing to restore.
    #[must_use]
    pub fn is_start(&self) -> bool {
        self.top == 0
    }
}

/// What is known about one document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentRecord {
    path: String,
    key: String,
    position: Option<ReadingPosition>,
    last_opened: u64,
    last_read: u64,
}

impl DocumentRecord {
    /// The path as it was last opened (for display).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// [`document_key`] of [`Self::path`].
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The last reading position; `None` before the first scroll report.
    #[must_use]
    pub fn position(&self) -> Option<&ReadingPosition> {
        self.position.as_ref()
    }

    /// The share read, 0 to 100; `None` before the first scroll report.
    #[must_use]
    pub fn progress(&self) -> Option<u8> {
        self.position.as_ref().map(ReadingPosition::percent)
    }

    /// When the document was last opened (Unix seconds).
    #[must_use]
    pub fn last_opened(&self) -> u64 {
        self.last_opened
    }

    /// When the reading position last changed (Unix seconds); 0 before the
    /// first scroll report.
    #[must_use]
    pub fn last_read(&self) -> u64 {
        self.last_read
    }
}

/// One saved tab.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTab {
    path: String,
    position: Option<ReadingPosition>,
}

impl SessionTab {
    /// A tab, or `None` when `path` has no [`document_key`].
    #[must_use]
    pub fn new(path: &str, position: Option<ReadingPosition>) -> Option<Self> {
        document_key(path)?;
        Some(Self {
            path: path.to_owned(),
            position,
        })
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn position(&self) -> Option<&ReadingPosition> {
        self.position.as_ref()
    }
}

/// The narrowest share of the document area the left pane may have, in
/// thousandths.
pub const SPLIT_RATIO_MIN: u16 = 200;
/// The widest share of the document area the left pane may have.
pub const SPLIT_RATIO_MAX: u16 = 800;
/// Two equal panes.
pub const SPLIT_RATIO_DEFAULT: u16 = 500;

/// `ratio` (thousandths of the document area for the left pane) within
/// [`SPLIT_RATIO_MIN`] ..= [`SPLIT_RATIO_MAX`].
#[must_use]
pub fn clamp_split_ratio(ratio: u16) -> u16 {
    ratio.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
}

/// The side-by-side layout at exit (Rust edition only): the document in
/// the right pane, where the reader was in it, the left pane's share of
/// the width, synchronized scrolling, and whether the right pane had the
/// keyboard focus. The left pane shows the active tab.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitSession {
    path: String,
    position: Option<ReadingPosition>,
    ratio: u16,
    sync_scroll: bool,
    right_focused: bool,
}

impl SplitSession {
    /// The layout, or `None` when `path` has no [`document_key`]. `ratio` is
    /// clamped ([`clamp_split_ratio`]).
    #[must_use]
    pub fn new(
        path: &str,
        position: Option<ReadingPosition>,
        ratio: u16,
        sync_scroll: bool,
        right_focused: bool,
    ) -> Option<Self> {
        document_key(path)?;
        Some(Self {
            path: path.to_owned(),
            position,
            ratio: clamp_split_ratio(ratio),
            sync_scroll,
            right_focused,
        })
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn position(&self) -> Option<&ReadingPosition> {
        self.position.as_ref()
    }

    /// The left pane's share of the document area, in thousandths.
    #[must_use]
    pub fn ratio(&self) -> u16 {
        self.ratio
    }

    #[must_use]
    pub fn sync_scroll(&self) -> bool {
        self.sync_scroll
    }

    #[must_use]
    pub fn right_focused(&self) -> bool {
        self.right_focused
    }
}

/// The tabs that were open, in tab order, and the active one.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Session {
    tabs: Vec<SessionTab>,
    active: Option<usize>,
    split: Option<SplitSession>,
}

impl Session {
    /// A session from `tabs` in tab order. A second tab with the same
    /// document is dropped, the list is capped at [`MAX_SESSION_TABS`],
    /// and `active` follows its tab (or becomes `None` when that tab was
    /// dropped or is out of range).
    #[must_use]
    pub fn new(tabs: Vec<SessionTab>, active: Option<usize>) -> Self {
        let active_key = active
            .and_then(|index| tabs.get(index))
            .and_then(|tab| document_key(&tab.path));
        let mut keys: Vec<String> = Vec::new();
        let mut kept = Vec::new();
        for tab in tabs {
            if kept.len() == MAX_SESSION_TABS {
                break;
            }
            let Some(key) = document_key(&tab.path) else {
                continue;
            };
            if keys.contains(&key) {
                continue;
            }
            keys.push(key);
            kept.push(tab);
        }
        let active = active_key.and_then(|active| keys.iter().position(|key| *key == active));
        Self {
            tabs: kept,
            active,
            split: None,
        }
    }

    /// The session with the side-by-side layout `split` (or none).
    #[must_use]
    pub fn with_split(mut self, split: Option<SplitSession>) -> Self {
        self.split = split;
        self
    }

    /// The side-by-side layout, when the window was split.
    #[must_use]
    pub fn split(&self) -> Option<&SplitSession> {
        self.split.as_ref()
    }

    #[must_use]
    pub fn tabs(&self) -> &[SessionTab] {
        &self.tabs
    }

    /// The index of the active tab in [`Self::tabs`].
    #[must_use]
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    #[must_use]
    pub fn active_tab(&self) -> Option<&SessionTab> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty() && self.split.is_none()
    }
}

/// Why a stored document was not used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadingStateError {
    /// Larger than [`MAX_STATE_BYTES`].
    TooLarge,
    /// Not JSON, or not the expected shape.
    Malformed,
    /// Written by a newer build ([`FORMAT_VERSION`] is lower). The caller
    /// must not overwrite it.
    NewerVersion(u64),
}

impl std::fmt::Display for ReadingStateError {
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

impl std::error::Error for ReadingStateError {}

/// Reading progress, the saved session and the restore choice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadingState {
    /// Most recently used first; unique keys; at most [`MAX_DOCUMENTS`].
    documents: Vec<DocumentRecord>,
    session: Session,
    restore_tabs: bool,
}

impl Default for ReadingState {
    fn default() -> Self {
        Self {
            documents: Vec::new(),
            session: Session::default(),
            restore_tabs: true,
        }
    }
}

impl ReadingState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every record, the most recently used first.
    #[must_use]
    pub fn documents(&self) -> &[DocumentRecord] {
        &self.documents
    }

    /// Up to `limit` records, the most recently opened first (ties keep
    /// the most recently used first). For a library or home page.
    #[must_use]
    pub fn recent_documents(&self, limit: usize) -> Vec<&DocumentRecord> {
        let mut recent: Vec<&DocumentRecord> = self.documents.iter().collect();
        recent.sort_by_key(|record| std::cmp::Reverse(record.last_opened));
        recent.truncate(limit);
        recent
    }

    /// The record of `path`, when there is one.
    #[must_use]
    pub fn document(&self, path: &str) -> Option<&DocumentRecord> {
        let key = document_key(path)?;
        self.documents.iter().find(|record| record.key == key)
    }

    /// The last reading position of `path`.
    #[must_use]
    pub fn position(&self, path: &str) -> Option<&ReadingPosition> {
        self.document(path)?.position()
    }

    /// The share of `path` read, 0 to 100.
    #[must_use]
    pub fn progress(&self, path: &str) -> Option<u8> {
        self.document(path)?.progress()
    }

    /// When `path` was last opened (Unix seconds).
    #[must_use]
    pub fn last_opened(&self, path: &str) -> Option<u64> {
        Some(self.document(path)?.last_opened)
    }

    /// `path` was opened at `now` (Unix seconds). Returns `false` (and
    /// changes nothing) when `path` has no [`document_key`].
    pub fn record_open(&mut self, path: &str, now: u64) -> bool {
        let Some(record) = self.touch(path, now) else {
            return false;
        };
        record.last_opened = now.min(MAX_TIMESTAMP);
        true
    }

    /// The reader is at `position` in `path` at `now`. A record is created
    /// when there is none. Returns whether anything changed.
    pub fn record_position(&mut self, path: &str, position: ReadingPosition, now: u64) -> bool {
        let now = now.min(MAX_TIMESTAMP);
        // Already the most recent record, at the same position.
        let unchanged = document_key(path).is_some_and(|key| {
            self.documents
                .first()
                .is_some_and(|first| first.key == key && first.position.as_ref() == Some(&position))
        });
        if unchanged {
            return false;
        }
        let Some(record) = self.touch(path, now) else {
            return false;
        };
        record.position = Some(position);
        record.last_read = now;
        true
    }

    /// Removes the record of `path`. Returns whether there was one.
    pub fn forget(&mut self, path: &str) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        let before = self.documents.len();
        self.documents.retain(|record| record.key != key);
        before != self.documents.len()
    }

    /// A document was renamed or moved from `from` to `to` (EDIT-9): its
    /// record and its saved session tab follow it. A record of `to` that
    /// already exists wins over the moved one. Returns whether anything
    /// changed.
    pub fn move_document(&mut self, from: &str, to: &str) -> bool {
        let (Some(old), Some(new)) = (document_key(from), document_key(to)) else {
            return false;
        };
        let mut changed = false;
        if old != new && self.documents.iter().any(|record| record.key == new) {
            let before = self.documents.len();
            self.documents.retain(|record| record.key != old);
            changed |= before != self.documents.len();
        } else {
            for record in self.documents.iter_mut().filter(|record| record.key == old) {
                changed |= record.path != to;
                to.clone_into(&mut record.path);
                record.key.clone_from(&new);
            }
        }
        let tabs: Vec<SessionTab> = self
            .session
            .tabs
            .iter()
            .map(|tab| {
                if document_key(&tab.path).as_deref() == Some(old.as_str()) {
                    SessionTab {
                        path: to.to_owned(),
                        position: tab.position.clone(),
                    }
                } else {
                    tab.clone()
                }
            })
            .collect();
        let session = Session::new(tabs, self.session.active);
        if session != self.session {
            self.session = session;
            changed = true;
        }
        changed
    }

    /// A document was deleted (EDIT-9): its record and its saved session
    /// tab go. Returns whether anything changed.
    pub fn forget_document(&mut self, path: &str) -> bool {
        let Some(key) = document_key(path) else {
            return false;
        };
        let mut changed = self.forget(path);
        let active_key = self
            .session
            .active_tab()
            .and_then(|tab| document_key(&tab.path));
        let tabs: Vec<SessionTab> = self
            .session
            .tabs
            .iter()
            .filter(|tab| document_key(&tab.path).as_deref() != Some(key.as_str()))
            .cloned()
            .collect();
        if tabs.len() != self.session.tabs.len() {
            let active = active_key.and_then(|active| {
                tabs.iter()
                    .position(|tab| document_key(&tab.path).as_deref() == Some(active.as_str()))
            });
            self.session = Session::new(tabs, active);
            changed = true;
        }
        changed
    }

    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Replaces the saved session. Returns whether it changed.
    pub fn set_session(&mut self, session: Session) -> bool {
        if self.session == session {
            return false;
        }
        self.session = session;
        true
    }

    /// "Restore open tabs at start" (default on).
    #[must_use]
    pub fn restore_tabs(&self) -> bool {
        self.restore_tabs
    }

    /// Returns whether the choice changed.
    pub fn set_restore_tabs(&mut self, restore: bool) -> bool {
        let changed = self.restore_tabs != restore;
        self.restore_tabs = restore;
        changed
    }

    /// Moves the record of `path` to the front (creating it with
    /// `last_opened` = `now` when it is new) and applies the cap.
    fn touch(&mut self, path: &str, now: u64) -> Option<&mut DocumentRecord> {
        let key = document_key(path)?;
        let record = match self.documents.iter().position(|record| record.key == key) {
            Some(index) => {
                let mut record = self.documents.remove(index);
                path.clone_into(&mut record.path);
                record
            }
            None => DocumentRecord {
                path: path.to_owned(),
                key,
                position: None,
                last_opened: now.min(MAX_TIMESTAMP),
                last_read: 0,
            },
        };
        self.documents.insert(0, record);
        self.documents.truncate(MAX_DOCUMENTS);
        self.documents.first_mut()
    }

    /// The JSON document, at most [`MAX_STATE_BYTES`] long. When the full
    /// state is larger, the least recently used documents are left out
    /// (then the last session tabs), until it fits.
    #[must_use]
    pub fn to_json(&self) -> Vec<u8> {
        let mut documents = self.documents.len();
        let mut tabs = self.session.tabs.len();
        loop {
            let bytes = self.serialize(documents, tabs);
            if bytes.len() <= MAX_STATE_BYTES || (documents == 0 && tabs == 0) {
                return bytes;
            }
            if documents > 0 {
                documents = documents * 3 / 4;
            } else {
                tabs /= 2;
            }
        }
    }

    fn serialize(&self, documents: usize, tabs: usize) -> Vec<u8> {
        let session_tabs = &self.session.tabs[..tabs];
        let stored = StoredState {
            version: Some(FORMAT_VERSION),
            restore_tabs: Some(self.restore_tabs),
            session: StoredSession {
                active: self.session.active.filter(|active| *active < tabs),
                tabs: session_tabs
                    .iter()
                    .map(|tab| StoredTab {
                        path: tab.path.clone(),
                        position: tab.position.as_ref().map(StoredPosition::from),
                    })
                    .collect(),
                split: self.session.split.as_ref().map(|split| StoredSplit {
                    path: split.path.clone(),
                    position: split.position.as_ref().map(StoredPosition::from),
                    ratio: Some(split.ratio),
                    sync_scroll: Some(split.sync_scroll),
                    right_focused: Some(split.right_focused),
                }),
            },
            documents: self.documents[..documents]
                .iter()
                .map(|record| StoredDocument {
                    path: record.path.clone(),
                    last_opened: record.last_opened,
                    last_read: record.last_read,
                    position: record.position.as_ref().map(StoredPosition::from),
                })
                .collect(),
        };
        // Serializing plain strings and integers cannot fail.
        serde_json::to_vec(&stored).unwrap_or_default()
    }

    /// Reads a stored document. Records with an invalid path are dropped,
    /// a second record of the same document is dropped (the first wins),
    /// and the caps apply.
    ///
    /// # Errors
    ///
    /// [`ReadingStateError`] when the document cannot be used at all.
    pub fn parse(bytes: &[u8]) -> Result<Self, ReadingStateError> {
        if bytes.len() > MAX_STATE_BYTES {
            return Err(ReadingStateError::TooLarge);
        }
        let stored: StoredState =
            serde_json::from_slice(bytes).map_err(|_| ReadingStateError::Malformed)?;
        match stored.version {
            Some(FORMAT_VERSION) => {}
            Some(version) if version > FORMAT_VERSION => {
                return Err(ReadingStateError::NewerVersion(version));
            }
            _ => return Err(ReadingStateError::Malformed),
        }
        let mut documents: Vec<DocumentRecord> = Vec::new();
        for document in stored.documents {
            if documents.len() == MAX_DOCUMENTS {
                break;
            }
            let Some(key) = document_key(&document.path) else {
                continue;
            };
            if documents.iter().any(|record| record.key == key) {
                continue;
            }
            documents.push(DocumentRecord {
                path: document.path,
                key,
                position: document.position.map(ReadingPosition::from),
                last_opened: document.last_opened.min(MAX_TIMESTAMP),
                last_read: document.last_read.min(MAX_TIMESTAMP),
            });
        }
        let tabs = stored
            .session
            .tabs
            .into_iter()
            .filter_map(|tab| SessionTab::new(&tab.path, tab.position.map(ReadingPosition::from)))
            .collect();
        // A layout with an unusable path is dropped; the tabs still load.
        let split = stored.session.split.and_then(|split| {
            SplitSession::new(
                &split.path,
                split.position.map(ReadingPosition::from),
                split.ratio.unwrap_or(SPLIT_RATIO_DEFAULT),
                split.sync_scroll.unwrap_or(false),
                split.right_focused.unwrap_or(false),
            )
        });
        Ok(Self {
            documents,
            session: Session::new(tabs, stored.session.active).with_split(split),
            restore_tabs: stored.restore_tabs.unwrap_or(true),
        })
    }
}

// The stored shape. Unknown properties are ignored (no
// `deny_unknown_fields`) so a later version can add some.

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredState {
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    restore_tabs: Option<bool>,
    #[serde(default)]
    session: StoredSession,
    #[serde(default)]
    documents: Vec<StoredDocument>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSession {
    #[serde(default)]
    active: Option<usize>,
    #[serde(default)]
    tabs: Vec<StoredTab>,
    /// Absent in files of earlier builds and for a single-pane window. A
    /// malformed layout is dropped without losing the rest of the file.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_split"
    )]
    split: Option<StoredSplit>,
}

/// The stored layout, or `None` when it does not have the expected shape.
fn lenient_split<'de, D>(deserializer: D) -> Result<Option<StoredSplit>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSplit {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    position: Option<StoredPosition>,
    #[serde(default)]
    ratio: Option<u16>,
    #[serde(default)]
    sync_scroll: Option<bool>,
    #[serde(default)]
    right_focused: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredTab {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    position: Option<StoredPosition>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredDocument {
    path: String,
    #[serde(default)]
    last_opened: u64,
    #[serde(default)]
    last_read: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    position: Option<StoredPosition>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredPosition {
    #[serde(default)]
    top: u32,
    #[serde(default)]
    max_top: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<String>,
    #[serde(default)]
    anchor_part: u32,
}

impl From<&ReadingPosition> for StoredPosition {
    fn from(position: &ReadingPosition) -> Self {
        Self {
            top: position.top,
            max_top: position.max_top,
            anchor: position.anchor.clone(),
            anchor_part: position.anchor_part,
        }
    }
}

impl From<StoredPosition> for ReadingPosition {
    fn from(stored: StoredPosition) -> Self {
        Self::new(
            stored.top,
            stored.max_top,
            stored.anchor.as_deref(),
            stored.anchor_part,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(top: u32, max_top: u32) -> ReadingPosition {
        ReadingPosition::new(top, max_top, None, 0)
    }

    #[test]
    fn a_moved_document_keeps_its_progress_and_session_tab() {
        let mut state = ReadingState::new();
        state.record_position("C:\\Docs\\a.md", at(50, 100), 1);
        state.record_open("C:\\Docs\\b.md", 2);
        let tabs = vec![
            SessionTab::new("C:\\Docs\\b.md", None).unwrap(),
            SessionTab::new("C:\\Docs\\a.md", Some(at(50, 100))).unwrap(),
        ];
        state.set_session(Session::new(tabs, Some(1)));
        assert!(state.move_document("c:/docs/a.md", "C:\\Docs\\c.md"));
        assert_eq!(state.progress("C:\\Docs\\c.md"), Some(50));
        assert!(state.document("C:\\Docs\\a.md").is_none());
        assert_eq!(
            state.session().active_tab().map(SessionTab::path),
            Some("C:\\Docs\\c.md")
        );
        // Onto a document with its own record: that record wins.
        assert!(state.move_document("C:\\Docs\\c.md", "C:\\Docs\\b.md"));
        assert_eq!(state.documents().len(), 1);
        assert_eq!(state.progress("C:\\Docs\\b.md"), None);
        // The two session tabs now name one document: one stays.
        assert_eq!(state.session().tabs().len(), 1);
        assert!(!state.move_document("C:\\none.md", "C:\\x.md"));
    }

    #[test]
    fn a_deleted_document_leaves_the_reading_state() {
        let mut state = ReadingState::new();
        state.record_position("C:\\Docs\\a.md", at(10, 100), 1);
        state.record_open("C:\\Docs\\b.md", 2);
        let tabs = vec![
            SessionTab::new("C:\\Docs\\a.md", None).unwrap(),
            SessionTab::new("C:\\Docs\\b.md", None).unwrap(),
        ];
        state.set_session(Session::new(tabs, Some(1)));
        assert!(state.forget_document("c:/docs/a.md"));
        assert!(state.document("C:\\Docs\\a.md").is_none());
        assert_eq!(state.session().tabs().len(), 1);
        assert_eq!(
            state.session().active_tab().map(SessionTab::path),
            Some("C:\\Docs\\b.md")
        );
        assert!(!state.forget_document("c:/docs/a.md"));
    }

    #[test]
    fn keys_are_lexical_canonical_paths() {
        assert_eq!(
            document_key("C:/Docs/./Guide/../Read Me.md").as_deref(),
            Some("c:\\docs\\read me.md")
        );
        assert_eq!(
            document_key("c:\\docs\\\\read me.md"),
            document_key("C:\\DOCS\\Read Me.md")
        );
        assert_eq!(
            document_key("\\\\Server\\Share\\a\\B.md").as_deref(),
            Some("\\\\server\\share\\a\\b.md")
        );
        assert_eq!(
            document_key("//server/share/a.md"),
            document_key("\\\\SERVER\\share\\a.md")
        );
        // Non-ASCII letters are not folded (KELVIN SIGN and k stay apart).
        assert_ne!(document_key("C:\\\u{212A}.md"), document_key("C:\\k.md"));
        assert_eq!(document_key("C:\\..\\a.md"), None);
        assert_eq!(document_key("docs\\a.md"), None);
        assert_eq!(document_key("\\\\?\\C:\\a.md"), None);
        assert_eq!(document_key(""), None);
        assert_eq!(document_key("C:\\").as_deref(), Some("c:"));
    }

    #[test]
    fn percent_and_ratio_follow_the_status_bar_rule() {
        assert_eq!(at(0, 0).percent(), 100);
        assert_eq!(at(0, 1000).percent(), 0);
        assert_eq!(at(500, 1000).percent(), 50);
        assert_eq!(at(5000, 1000).percent(), 100);
        assert_eq!(at(250, 1000).ratio(), 2_500);
        assert_eq!(at(0, 0).ratio(), 0);
        assert_eq!(at(u32::MAX, u32::MAX).ratio(), ANCHOR_PART_SCALE);
    }

    #[test]
    fn positions_drop_invalid_anchors_and_clamp_the_part() {
        let position = ReadingPosition::new(10, 20, Some("intro"), 50_000);
        assert_eq!(position.anchor(), Some("intro"));
        assert_eq!(position.anchor_part(), ANCHOR_PART_SCALE);
        let position = ReadingPosition::new(10, 20, Some("a\u{0}b"), 5);
        assert_eq!(position.anchor(), None);
        assert_eq!(position.anchor_part(), 0);
        let long = "x".repeat(MAX_ANCHOR_BYTES + 1);
        assert_eq!(ReadingPosition::new(1, 2, Some(&long), 1).anchor(), None);
        assert_eq!(ReadingPosition::new(1, 2, Some(""), 1).anchor(), None);
    }

    #[test]
    fn records_are_least_recently_used_and_capped() {
        let mut state = ReadingState::new();
        for index in 0..(MAX_DOCUMENTS + 10) {
            assert!(state.record_open(&format!("C:\\d\\{index}.md"), index as u64));
        }
        assert_eq!(state.documents().len(), MAX_DOCUMENTS);
        assert_eq!(state.documents()[0].path(), "C:\\d\\509.md");
        assert!(state.document("C:\\d\\9.md").is_none());
        assert!(state.document("C:\\d\\10.md").is_some());
        // Reading an old document moves it to the front.
        assert!(state.record_position("c:/D/10.md", at(5, 10), 900));
        assert_eq!(state.documents()[0].key(), "c:\\d\\10.md");
        assert_eq!(state.documents()[0].path(), "c:/D/10.md");
        assert_eq!(state.progress("C:\\d\\10.md"), Some(50));
        assert_eq!(state.last_opened("C:\\d\\10.md"), Some(10));
        assert_eq!(state.document("C:\\d\\10.md").unwrap().last_read(), 900);
        // Unchanged position at the front: nothing to save.
        assert!(!state.record_position("C:\\d\\10.md", at(5, 10), 901));
        assert!(!state.record_open("relative.md", 1));
        assert!(state.forget("C:\\D\\10.MD"));
        assert!(!state.forget("C:\\D\\10.MD"));
    }

    #[test]
    fn recent_documents_sort_by_last_opened() {
        let mut state = ReadingState::new();
        state.record_open("C:\\a.md", 30);
        state.record_open("C:\\b.md", 10);
        state.record_position("C:\\a.md", at(1, 2), 40);
        state.record_open("C:\\c.md", 20);
        let recent: Vec<&str> = state
            .recent_documents(2)
            .into_iter()
            .map(DocumentRecord::path)
            .collect();
        assert_eq!(recent, ["C:\\a.md", "C:\\c.md"]);
    }

    #[test]
    fn sessions_drop_duplicates_and_follow_the_active_tab() {
        let tab = |path: &str| SessionTab::new(path, None).unwrap();
        let session = Session::new(
            vec![tab("C:\\a.md"), tab("c:/A.md"), tab("C:\\b.md")],
            Some(2),
        );
        assert_eq!(session.tabs().len(), 2);
        assert_eq!(session.active(), Some(1));
        assert_eq!(session.active_tab().unwrap().path(), "C:\\b.md");
        assert_eq!(Session::new(vec![tab("C:\\a.md")], Some(5)).active(), None);
        assert!(SessionTab::new("a.md", None).is_none());
        let many: Vec<SessionTab> = (0..100).map(|i| tab(&format!("C:\\{i}.md"))).collect();
        assert_eq!(Session::new(many, Some(99)).tabs().len(), MAX_SESSION_TABS);
    }

    #[test]
    fn round_trips_through_json() {
        let mut state = ReadingState::new();
        state.record_open("C:\\docs\\a.md", 100);
        state.record_position(
            "C:\\docs\\a.md",
            ReadingPosition::new(300, 900, Some("setup"), 2_500),
            120,
        );
        state.record_open("\\\\server\\share\\b.md", 130);
        state.set_restore_tabs(false);
        state.set_session(Session::new(
            vec![
                SessionTab::new("C:\\docs\\a.md", Some(at(300, 900))).unwrap(),
                SessionTab::new("\\\\server\\share\\b.md", None).unwrap(),
            ],
            Some(1),
        ));
        let json = state.to_json();
        assert_eq!(ReadingState::parse(&json), Ok(state));
    }

    #[test]
    fn hostile_documents_fail_closed() {
        assert_eq!(
            ReadingState::parse(b"not json"),
            Err(ReadingStateError::Malformed)
        );
        assert_eq!(
            ReadingState::parse(b"{}"),
            Err(ReadingStateError::Malformed)
        );
        assert_eq!(
            ReadingState::parse(br#"{"version": 0}"#),
            Err(ReadingStateError::Malformed)
        );
        assert_eq!(
            ReadingState::parse(br#"{"version": 2}"#),
            Err(ReadingStateError::NewerVersion(2))
        );
        assert_eq!(
            ReadingState::parse(
                br#"{"version": 1, "documents": [{"path": "C:\\a.md", "position": {"top": -1}}]}"#
            ),
            Err(ReadingStateError::Malformed)
        );
        assert_eq!(
            ReadingState::parse(&vec![b' '; MAX_STATE_BYTES + 1]),
            Err(ReadingStateError::TooLarge)
        );
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert_eq!(
            ReadingState::parse(deep.as_bytes()),
            Err(ReadingStateError::Malformed)
        );
    }

    #[test]
    fn invalid_records_are_dropped_one_by_one() {
        let state = ReadingState::parse(
            br#"{"version": 1, "future": {"x": 1}, "restoreTabs": false,
                "session": {"active": 1, "tabs": [{"path": "relative.md"}, {"path": "C:\\b.md"}]},
                "documents": [
                  {"path": "C:\\a.md", "lastOpened": 99999999999999, "position": {"top": 5, "maxTop": 10, "anchor": "a\u0001", "anchorPart": 70000}},
                  {"path": "c:/A.md", "lastOpened": 1},
                  {"path": "\\\\?\\C:\\x.md"},
                  {"path": "C:\\c.md"}
                ]}"#,
        )
        .unwrap();
        assert!(!state.restore_tabs());
        let paths: Vec<&str> = state.documents().iter().map(DocumentRecord::path).collect();
        assert_eq!(paths, ["C:\\a.md", "C:\\c.md"]);
        let first = &state.documents()[0];
        assert_eq!(first.last_opened(), MAX_TIMESTAMP);
        assert_eq!(first.position().unwrap().anchor(), None);
        assert_eq!(first.position().unwrap().anchor_part(), 0);
        // The invalid first tab is dropped, so the active index (1) no
        // longer names a tab: no active tab.
        assert_eq!(state.session().tabs().len(), 1);
        assert_eq!(state.session().active(), None);
    }

    #[test]
    fn output_never_exceeds_the_size_cap() {
        let mut state = ReadingState::new();
        let long = "a".repeat(20_000);
        for index in 0..MAX_DOCUMENTS {
            state.record_open(&format!("C:\\{long}\\{index}.md"), index as u64);
        }
        let json = state.to_json();
        assert!(json.len() <= MAX_STATE_BYTES);
        let parsed = ReadingState::parse(&json).unwrap();
        assert!(!parsed.documents().is_empty());
        assert!(parsed.documents().len() < MAX_DOCUMENTS);
        // The most recently used documents are the ones kept.
        assert_eq!(parsed.documents()[0], state.documents()[0]);
    }
}
