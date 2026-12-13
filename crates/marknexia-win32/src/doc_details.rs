//! Document details: the facts the status bar and the Document details
//! dialog show about the active document. Portable: no HWND, no COM, no
//! locale calls. The statistics come from `marknexia_markdown::stats`;
//! the rules (what counts as a word, how links are grouped) are in
//! `compat/decisions/document-statistics-and-details.md`.
//!
//! Dates are not formatted here. The window layer turns the file's
//! last-modified time into text for the user's locale and passes that text
//! in, so these functions stay pure and testable.

use std::{path::Path, time::SystemTime};

use marknexia_markdown::stats::{DocumentStats, WORDS_PER_MINUTE};

/// The separator between facts in the status bar: space, no dot (UI-32).
pub const STATUS_SEPARATOR: &str = "   ";

/// What is known about one rendered document file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentDetails {
    pub file_name: String,
    pub folder: String,
    pub size_bytes: u64,
    pub modified: Option<SystemTime>,
    pub stats: DocumentStats,
}

impl DocumentDetails {
    #[must_use]
    pub fn new(
        path: &Path,
        size_bytes: u64,
        modified: Option<SystemTime>,
        stats: DocumentStats,
    ) -> Self {
        Self {
            file_name: path.file_name().map_or_else(
                || path.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            folder: path
                .parent()
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default(),
            size_bytes,
            modified,
            stats,
        }
    }
}

/// How far the page is scrolled: the offset and the largest offset, both in
/// CSS pixels (the page bridge's `scrollChanged` and `viewportChanged`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadProgress {
    pub top: u32,
    pub max_top: u32,
}

impl ReadProgress {
    /// Whole percent scrolled, rounded down, 0 to 100. A page that fits in
    /// the window (no scroll range) is fully shown: 100.
    #[must_use]
    pub fn percent(self) -> u8 {
        if self.max_top == 0 {
            return 100;
        }
        let top = u64::from(self.top.min(self.max_top));
        u8::try_from(top * 100 / u64::from(self.max_top)).unwrap_or(100)
    }
}

/// `1234567` as `1,234,567`.
#[must_use]
pub fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// `1 word`, `2 words`.
#[must_use]
pub fn words_text(words: u64) -> String {
    let unit = if words == 1 { "word" } else { "words" };
    format!("{} {unit}", format_count(words))
}

/// Reading time: `6 min`, `1 h`, `1 h 5 min`.
#[must_use]
pub fn reading_time_text(minutes: u64) -> String {
    let (hours, rest) = (minutes / 60, minutes % 60);
    match (hours, rest) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{} h", format_count(hours)),
        (hours, minutes) => format!("{} h {minutes} min", format_count(hours)),
    }
}

/// A file size: `512 bytes`, `1 byte`, `12.3 KB (12,595 bytes)`.
#[must_use]
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        let unit = if bytes == 1 { "byte" } else { "bytes" };
        return format!("{bytes} {unit}");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {} ({} bytes)", UNITS[unit], format_count(bytes))
}

/// The status bar facts for a document, in this order: words, reading time,
/// percent read (when the page has reported its scroll range) and the
/// last-modified date (when known and formatted by the caller). This is the
/// status control's text and so its accessible name; the bar paints
/// [`status_visible_text`] and draws the percent next to its meter (UI-32).
#[must_use]
pub fn status_text(
    details: &DocumentDetails,
    progress: Option<ReadProgress>,
    modified: Option<&str>,
) -> String {
    let mut facts = vec![
        words_text(details.stats.words),
        format!(
            "{} read",
            reading_time_text(details.stats.reading_minutes())
        ),
    ];
    if let Some(progress) = progress {
        facts.push(format!("{}% read", progress.percent()));
    }
    if let Some(modified) = modified.filter(|text| !text.is_empty()) {
        facts.push(format!("Modified {modified}"));
    }
    facts.join(STATUS_SEPARATOR)
}

/// The status facts the bar paints (UI-32): [`status_text`] without the
/// percent read, which the bar draws as a label next to its meter
/// ("2,101 words   10 min read   Modified 12 Dec 2026").
#[must_use]
pub fn status_visible_text(details: &DocumentDetails, modified: Option<&str>) -> String {
    status_text(details, None, modified)
}

/// The label next to the status bar meter: `18%` (UI-32).
#[must_use]
pub fn meter_label(percent: u8) -> String {
    format!("{}%", percent.min(100))
}

/// The lines of the Document details dialog: one fact per line, each line
/// readable on its own (a screen reader reads a line without its heading).
/// An empty string is a gap between groups. `modified` is the caller's
/// date and time text.
#[must_use]
pub fn detail_lines(
    details: &DocumentDetails,
    progress: Option<ReadProgress>,
    modified: Option<&str>,
) -> Vec<String> {
    let stats = &details.stats;
    let mut lines = vec![
        format!("File name: {}", details.file_name),
        format!("Folder: {}", details.folder),
        format!("Size: {}", size_text(details.size_bytes)),
        format!(
            "Last modified: {}",
            modified
                .filter(|text| !text.is_empty())
                .unwrap_or("not available")
        ),
        String::new(),
        format!("Words: {}", format_count(stats.words)),
        format!(
            "Reading time: about {} at {WORDS_PER_MINUTE} words per minute",
            reading_time_text(stats.reading_minutes())
        ),
    ];
    if let Some(progress) = progress {
        lines.push(format!("Read so far: {}%", progress.percent()));
    }
    lines.extend([
        format!("Headings: {}", format_count(stats.headings)),
        String::new(),
        format!(
            "Links to other documents: {}",
            format_count(stats.document_links)
        ),
        format!("Web links: {}", format_count(stats.web_links)),
        format!(
            "Links within this document: {}",
            format_count(stats.anchor_links)
        ),
        format!("Other links: {}", format_count(stats.other_links)),
        format!("Local images: {}", format_count(stats.local_images)),
        format!("Remote images: {}", format_count(stats.remote_images)),
        format!("Embedded images: {}", format_count(stats.embedded_images)),
        String::new(),
    ]);
    match &stats.front_matter {
        None => lines.push("Front matter: none".to_owned()),
        Some(front_matter) => {
            lines.push("Front matter:".to_owned());
            for field in front_matter.display_fields() {
                lines.push(format!("{} (front matter): {}", field.key, field.value));
            }
        }
    }
    lines
}

/// [`detail_lines`] as one text for a read-only edit control (CR LF line
/// ends).
#[must_use]
pub fn detail_text(
    details: &DocumentDetails,
    progress: Option<ReadProgress>,
    modified: Option<&str>,
) -> String {
    detail_lines(details, progress, modified).join("\r\n")
}
