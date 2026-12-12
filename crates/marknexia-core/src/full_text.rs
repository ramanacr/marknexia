//! Full-text search across Markdown documents (Rust edition only, FTS-1 to
//! FTS-12 in `compat/decisions/full-text-search.md`).
//!
//! This module is pure: no file-system access. It holds
//!
//! * the tokenizer ([`tokenize`]) and the character folding that both the
//!   index and the matcher use ([`fold_char`]);
//! * the line model of one document ([`parse_document`]): which lines are
//!   headings, which heading each line belongs to, and the heading anchors
//!   that the renderer gives those headings ([`generate_heading_slug`]);
//! * the query and its options ([`Query`], [`SearchOptions`]) and the
//!   matcher ([`find_in_line`]) with snippets ([`snippet`]);
//! * the bounded in-memory index ([`FullTextIndex`]) with its caps
//!   ([`IndexLimits`]).
//!
//! `marknexia_files::full_text_walk` walks the folders and feeds the index;
//! the shell runs both on a worker thread, never on the UI thread.
//!
//! Every text here comes from untrusted files. It is only ever shown in
//! native controls; it never reaches the web view. The only value that the
//! shell passes to the web view is a heading anchor from
//! [`generate_heading_slug`], which holds letters, digits, `-` and `_` only,
//! and the scroll script JSON-encodes it anyway.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::slug::{SlugSet, generate_heading_slug};

/// The longest query, in characters. Longer input is cut.
pub const MAX_QUERY_CHARS: usize = 200;
/// Tokens longer than this many characters are not put in the token index;
/// a document that holds one is always checked in full.
pub const MAX_TOKEN_CHARS: usize = 64;
/// The most results that one search returns.
pub const MAX_RESULTS: usize = 500;
/// The most results that one document contributes.
pub const MAX_HITS_PER_DOCUMENT: usize = 20;
/// The longest snippet, in characters, without the ellipses.
pub const SNIPPET_CHARS: usize = 120;
/// The longest heading text kept for display, in characters.
pub const MAX_HEADING_CHARS: usize = 200;
/// The estimated memory of one line of the line table, in bytes.
pub const LINE_COST: usize = std::mem::size_of::<LineInfo>();
/// The estimated fixed memory of one heading (the record, two string
/// allocations and its anchor in the parser's set), in bytes. The heading
/// text and the anchor are added.
pub const HEADING_COST: usize = std::mem::size_of::<Heading>() + 64;
/// The estimated fixed memory of one distinct token of a document (its id
/// in the document, its posting and a vocabulary entry), in bytes. The
/// token text is added.
pub const TOKEN_COST: usize = 48;

/// A character that belongs to a word: a letter, a digit or `_`.
#[must_use]
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The case-insensitive form of one character: its lowercase form when that
/// is one character, else the character itself. Folding never changes the
/// number of characters, so positions map back to the original text.
#[must_use]
pub fn fold_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// `text` with every character folded ([`fold_char`]).
#[must_use]
pub fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

/// The folded words of `text`, in order: runs of word characters
/// ([`is_word_char`]). Repeats are kept.
pub fn tokenize(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !is_word_char(c))
        .filter(|word| !word.is_empty())
        .map(fold)
}

// ---------------------------------------------------------------------------
// The line model.
// ---------------------------------------------------------------------------

/// One heading of a document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heading {
    /// 1 to 6.
    pub level: u8,
    /// The heading text for display: inline link and code markers removed.
    pub text: String,
    /// The anchor that the renderer gives the heading (`id`), unique in the
    /// document; empty for a heading without text.
    pub slug: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineKind {
    /// Searchable paragraph text.
    Body,
    /// Searchable text that cannot become a heading: front matter and
    /// fenced code.
    Literal,
    /// A heading line: its searchable text is the heading text.
    Heading(u32),
    /// Not searched: a setext underline.
    Skip,
}

#[derive(Clone, Copy, Debug)]
struct LineInfo {
    start: u32,
    end: u32,
    kind: LineKind,
    /// The heading this line is under, if any.
    section: Option<u32>,
}

/// One document split into lines, with its headings.
#[derive(Clone, Debug)]
pub struct DocumentText {
    text: String,
    lines: Vec<LineInfo>,
    headings: Vec<Heading>,
}

impl DocumentText {
    /// The headings, in document order.
    #[must_use]
    pub fn headings(&self) -> &[Heading] {
        &self.headings
    }

    /// The number of lines.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The bytes of text kept.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        self.text.len()
    }

    /// The estimated memory of the document: its text, its line table and
    /// its headings ([`LINE_COST`], [`HEADING_COST`]).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        let headings: usize = self
            .headings
            .iter()
            .map(|heading| HEADING_COST + heading.text.len() + heading.slug.len())
            .sum();
        self.text.len() + self.lines.len() * LINE_COST + headings
    }

    /// The searchable text of each line, as the matcher sees it: the
    /// heading text for a heading line, nothing for a setext underline.
    fn searchable_lines(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter(|line| line.kind != LineKind::Skip)
            .map(|line| self.line_text(line))
    }

    fn line_text(&self, line: &LineInfo) -> &str {
        match line.kind {
            LineKind::Heading(index) => self
                .headings
                .get(index as usize)
                .map_or("", |heading| heading.text.as_str()),
            _ => self
                .text
                .get(line.start as usize..line.end as usize)
                .unwrap_or(""),
        }
    }
}

/// Leading spaces of `line`, when there are at most three (a deeper indent
/// is an indented code block, not a heading or a fence).
fn block_indent(line: &str) -> Option<usize> {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    (spaces <= 3).then_some(spaces)
}

/// The fence marker (` ``` ` or `~~~`, with its length) that opens or closes
/// a fenced code block on `line`.
fn fence(line: &str) -> Option<(char, usize)> {
    let rest = &line[block_indent(line)?..];
    let marker = rest.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let count = rest.chars().take_while(|c| *c == marker).count();
    (count >= 3).then_some((marker, count))
}

/// The level and raw text of an ATX heading line (`## Text ##`).
fn atx_heading(line: &str) -> Option<(u8, &str)> {
    let rest = &line[block_indent(line)?..];
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = after.trim();
    // An optional closing sequence of `#` after a space.
    let trimmed = text.trim_end_matches('#');
    if trimmed.is_empty() {
        text = "";
    } else if trimmed.len() != text.len() && trimmed.ends_with([' ', '\t']) {
        text = trimmed.trim_end();
    }
    Some((hashes as u8, text))
}

/// The level of a setext underline (`===` is 1, `---` is 2).
fn setext_underline(line: &str) -> Option<u8> {
    let rest = line[block_indent(line)?..].trim_end();
    let marker = rest.chars().next()?;
    if (marker != '=' && marker != '-') || !rest.chars().all(|c| c == marker) {
        return None;
    }
    Some(if marker == '=' { 1 } else { 2 })
}

/// True when `line` can be the text of a setext heading: a paragraph line,
/// not a list item, a quote, a table row or an HTML block start.
fn setext_text_candidate(line: &str) -> bool {
    let Some(indent) = block_indent(line) else {
        return false;
    };
    let rest = line[indent..].trim_end();
    if rest.is_empty() || rest.starts_with(['>', '<', '|']) {
        return false;
    }
    let list_marker = |text: &str| {
        let mut chars = text.chars();
        match chars.next() {
            Some('-' | '*' | '+') => matches!(chars.next(), None | Some(' ' | '\t')),
            Some(c) if c.is_ascii_digit() => {
                let digits = text.chars().take_while(char::is_ascii_digit).count();
                let after = &text[digits..];
                (after.starts_with(". ") || after.starts_with(") ")) && digits <= 9
            }
            _ => false,
        }
    };
    !list_marker(rest)
}

/// The line that a setext underline after `lines` makes a heading: the last
/// line, when it is a one-line paragraph (a body line after a blank line,
/// a heading, code, front matter or the start). A longer paragraph above an underline stays body text
/// here (rare in practice).
fn setext_target(lines: &[LineInfo], text: &str) -> Option<usize> {
    let line_text = |line: &LineInfo| &text[line.start as usize..line.end as usize];
    let target = lines.len().checked_sub(1)?;
    let previous = &lines[target];
    let alone = target.checked_sub(1).is_none_or(|before| {
        lines[before].kind != LineKind::Body || line_text(&lines[before]).trim().is_empty()
    });
    (previous.kind == LineKind::Body && setext_text_candidate(line_text(previous)) && alone)
        .then_some(target)
}

/// The heading text as the renderer sees it: `[text](url)` and
/// `![alt](src)` become `text` and `alt`, and code backticks go. Emphasis
/// markers and tags stay; the slug function drops them.
fn clean_heading_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        let image = c == '!' && chars.get(index + 1) == Some(&'[');
        if c == '[' || image {
            let open = if image { index + 1 } else { index };
            if let Some(close) = chars[open + 1..].iter().position(|c| *c == ']') {
                let close = open + 1 + close;
                if chars.get(close + 1) == Some(&'(')
                    && let Some(end) = chars[close + 2..].iter().position(|c| *c == ')')
                {
                    out.extend(&chars[open + 1..close]);
                    index = close + 2 + end + 1;
                    continue;
                }
            }
        }
        if c != '`' {
            out.push(c);
        }
        index += 1;
    }
    out.trim().to_owned()
}

fn cut_chars(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((byte, _)) => text[..byte].to_owned(),
        None => text.to_owned(),
    }
}

/// Splits `source` into lines and finds its headings: ATX headings
/// (`# Text`) and setext headings (a text line over `===` or `---`),
/// outside fenced code blocks and outside YAML front matter. The anchors
/// follow the renderer's rule ([`generate_heading_slug`], duplicates get
/// `-1`, `-2`, ...).
#[must_use]
pub fn parse_document(source: &str) -> DocumentText {
    parse_document_bounded(source, usize::MAX, usize::MAX)
        .unwrap_or_else(|| unreachable!("no line or heading cap"))
}

/// [`parse_document`], or `None` as soon as the document has more than
/// `max_lines` lines or `max_headings` headings. The parse stops there, so
/// a hostile file (millions of empty lines or `#` lines) never builds a
/// large line table or anchor set.
#[must_use]
pub fn parse_document_bounded(
    source: &str,
    max_lines: usize,
    max_headings: usize,
) -> Option<DocumentText> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    // Positions are kept as u32: cut a (capped, never reached) larger text.
    let text = if text.len() > u32::MAX as usize {
        let mut end = u32::MAX as usize;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    } else {
        text
    };
    let mut lines: Vec<LineInfo> = Vec::new();
    let mut headings: Vec<Heading> = Vec::new();
    let mut slugs = SlugSet::default();
    let mut section: Option<u32> = None;
    let mut in_fence: Option<(char, usize)> = None;
    let mut front_matter = false;
    let mut offset = 0_usize;
    for (number, raw_line) in text.split_inclusive('\n').enumerate() {
        if number >= max_lines || headings.len() > max_headings {
            return None;
        }
        let start = offset;
        offset += raw_line.len();
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let end = start + line.len();
        let mut kind = LineKind::Body;
        if number == 0 && line.trim_end() == "---" {
            front_matter = true;
            kind = LineKind::Literal;
        } else if front_matter {
            kind = LineKind::Literal;
            if matches!(line.trim_end(), "---" | "...") {
                front_matter = false;
            }
        } else if let Some((marker, count)) = in_fence {
            kind = LineKind::Literal;
            if let Some((closing, closing_count)) = fence(line)
                && closing == marker
                && closing_count >= count
                && line.trim().chars().all(|c| c == marker)
            {
                in_fence = None;
            }
        } else if let Some(opening) = fence(line) {
            in_fence = Some(opening);
            kind = LineKind::Literal;
        } else if let Some((level, raw)) = atx_heading(line) {
            let clean = clean_heading_text(raw);
            let slug = generate_heading_slug(&clean, &mut slugs);
            let index = headings.len() as u32;
            headings.push(Heading {
                level,
                text: cut_chars(&clean, MAX_HEADING_CHARS),
                slug,
            });
            section = Some(index);
            kind = LineKind::Heading(index);
        } else if let Some(level) = setext_underline(line)
            && let Some(target) = setext_target(&lines, text)
        {
            let previous = &mut lines[target];
            let raw = text[previous.start as usize..previous.end as usize].trim();
            let clean = clean_heading_text(raw);
            let slug = generate_heading_slug(&clean, &mut slugs);
            let index = headings.len() as u32;
            headings.push(Heading {
                level,
                text: cut_chars(&clean, MAX_HEADING_CHARS),
                slug,
            });
            previous.kind = LineKind::Heading(index);
            previous.section = Some(index);
            section = Some(index);
            kind = LineKind::Skip;
        }
        lines.push(LineInfo {
            start: start as u32,
            end: end as u32,
            kind,
            section,
        });
    }
    if headings.len() > max_headings {
        return None;
    }
    Some(DocumentText {
        text: text.to_owned(),
        lines,
        headings,
    })
}

// ---------------------------------------------------------------------------
// Queries and matching.
// ---------------------------------------------------------------------------

/// The search options.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct SearchOptions {
    /// Search heading text only.
    pub headings_only: bool,
    /// A match must start and end at a word boundary.
    pub whole_words: bool,
    /// Upper and lower case differ.
    pub match_case: bool,
}

/// A prepared query: the literal text to find, with its options.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Query {
    text: String,
    needle: String,
    options: SearchOptions,
    starts_with_word: bool,
    ends_with_word: bool,
    tokens: Vec<String>,
}

impl Query {
    /// The query for `text` (trimmed, cut to [`MAX_QUERY_CHARS`]); `None`
    /// when nothing is left. Control characters become spaces.
    #[must_use]
    pub fn new(text: &str, options: SearchOptions) -> Option<Self> {
        let cleaned: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let text = cut_chars(cleaned.trim(), MAX_QUERY_CHARS);
        let text = text.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let needle = if options.match_case {
            text.clone()
        } else {
            fold(&text)
        };
        let mut tokens: Vec<String> = tokenize(&text).collect();
        tokens.sort_unstable();
        tokens.dedup();
        Some(Self {
            starts_with_word: text.chars().next().is_some_and(is_word_char),
            ends_with_word: text.chars().next_back().is_some_and(is_word_char),
            needle,
            text,
            options,
            tokens,
        })
    }

    /// The query text as searched (trimmed and cut).
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn options(&self) -> SearchOptions {
        self.options
    }
}

/// The byte ranges of the matches of `query` in `line`, in order, not
/// overlapping.
#[must_use]
pub fn find_in_line(line: &str, query: &Query) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    if query.options.match_case {
        scan(line, &query.needle, query, |start, end| {
            found.push((start, end));
        });
        return found;
    }
    // Folding keeps one character per character: map folded byte offsets
    // back through the character index.
    let original: Vec<usize> = line
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(line.len()))
        .collect();
    let mut folded = String::with_capacity(line.len());
    let mut folded_offsets = Vec::with_capacity(original.len());
    for c in line.chars() {
        folded_offsets.push(folded.len());
        folded.push(fold_char(c));
    }
    folded_offsets.push(folded.len());
    scan(&folded, &query.needle, query, |start, end| {
        let (Ok(first), Ok(last)) = (
            folded_offsets.binary_search(&start),
            folded_offsets.binary_search(&end),
        ) else {
            return;
        };
        found.push((original[first], original[last]));
    });
    found
}

/// Calls `hit` for each match of `needle` in `haystack` that passes the
/// whole-word rule.
fn scan(haystack: &str, needle: &str, query: &Query, mut hit: impl FnMut(usize, usize)) {
    if needle.is_empty() {
        return;
    }
    let mut from = 0;
    while from <= haystack.len() {
        let Some(position) = haystack[from..].find(needle) else {
            return;
        };
        let start = from + position;
        let end = start + needle.len();
        let bounded = !query.options.whole_words
            || ((!query.starts_with_word
                || !haystack[..start]
                    .chars()
                    .next_back()
                    .is_some_and(is_word_char))
                && (!query.ends_with_word
                    || !haystack[end..].chars().next().is_some_and(is_word_char)));
        if bounded {
            hit(start, end);
            from = end;
        } else {
            let step = haystack[start..].chars().next().map_or(1, char::len_utf8);
            from = start + step;
        }
    }
}

/// A one-line snippet of `line` around the byte range `start..end`: spaces
/// collapsed, control characters removed, at most [`SNIPPET_CHARS`]
/// characters, with `…` where text was cut.
#[must_use]
pub fn snippet(line: &str, start: usize, end: usize) -> String {
    let clean = |text: &str| -> Vec<char> {
        let mut out = Vec::new();
        for c in text.chars() {
            let c = if c.is_control() || c.is_whitespace() {
                ' '
            } else {
                c
            };
            if c == ' ' && out.last() == Some(&' ') {
                continue;
            }
            out.push(c);
        }
        out
    };
    let start = start.min(line.len());
    let end = end.clamp(start, line.len());
    let (Some(before), Some(matched), Some(after)) =
        (line.get(..start), line.get(start..end), line.get(end..))
    else {
        return String::new();
    };
    let before = clean(before.trim_start());
    let matched = clean(matched);
    let after = clean(after.trim_end());
    let budget = SNIPPET_CHARS.saturating_sub(matched.len());
    let lead = (budget / 3).min(before.len());
    let trail = budget.saturating_sub(lead).min(after.len());
    // Give the unused trail room back to the lead.
    let lead = (budget - trail).min(before.len());
    let mut out = String::new();
    if lead < before.len() {
        out.push('\u{2026}');
    }
    out.extend(&before[before.len() - lead..]);
    out.extend(matched.iter().take(SNIPPET_CHARS));
    out.extend(&after[..trail]);
    if trail < after.len() || matched.len() > SNIPPET_CHARS {
        out.push('\u{2026}');
    }
    out.trim().to_owned()
}

/// One match in one document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentHit {
    /// 1-based line number.
    pub line: u32,
    /// The heading the match is under (or is), when there is one.
    pub heading: Option<u32>,
    pub snippet: String,
}

/// The matches of `query` in `document`: at most `limit` hits, and the
/// total number of matching lines.
#[must_use]
pub fn search_document(
    document: &DocumentText,
    query: &Query,
    limit: usize,
) -> (Vec<DocumentHit>, usize) {
    let mut hits = Vec::new();
    let mut total = 0;
    for (number, line) in document.lines.iter().enumerate() {
        let is_heading = matches!(line.kind, LineKind::Heading(_));
        if line.kind == LineKind::Skip || (query.options.headings_only && !is_heading) {
            continue;
        }
        let text = document.line_text(line);
        let Some(&(start, end)) = find_in_line(text, query).first() else {
            continue;
        };
        total += 1;
        if hits.len() < limit {
            hits.push(DocumentHit {
                line: u32::try_from(number + 1).unwrap_or(u32::MAX),
                heading: line.section,
                snippet: snippet(text, start, end),
            });
        }
    }
    (hits, total)
}

// ---------------------------------------------------------------------------
// The index.
// ---------------------------------------------------------------------------

/// What identifies a file version: its modification time and size.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct FileStamp {
    /// Nanoseconds since the Unix epoch (0 when unknown).
    pub modified: u128,
    pub size: u64,
}

/// The caps that bound the index's memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndexLimits {
    /// The most documents kept.
    pub max_documents: usize,
    /// Larger files are not indexed (they are counted as skipped).
    pub max_file_bytes: u64,
    /// The most estimated memory for all documents together, in bytes:
    /// their text, line tables, headings and tokens
    /// ([`DocumentText::memory_bytes`], [`TOKEN_COST`]).
    pub max_total_bytes: usize,
    /// Documents with more lines are not indexed (counted as too large).
    pub max_lines: usize,
    /// Documents with more headings are not indexed (counted as too large).
    pub max_headings: usize,
}

impl Default for IndexLimits {
    fn default() -> Self {
        Self {
            max_documents: 20_000,
            max_file_bytes: 2 * 1024 * 1024,
            max_total_bytes: 96 * 1024 * 1024,
            max_lines: 200_000,
            max_headings: 10_000,
        }
    }
}

/// Why a document was not indexed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexRefusal {
    /// [`IndexLimits::max_file_bytes`], [`IndexLimits::max_lines`] or
    /// [`IndexLimits::max_headings`].
    TooLarge,
    /// [`IndexLimits::max_documents`] or [`IndexLimits::max_total_bytes`].
    Full,
}

struct IndexedDocument {
    path: PathBuf,
    key: String,
    stamp: FileStamp,
    text: DocumentText,
    /// Sorted, unique token ids.
    tokens: Vec<u32>,
    /// The document holds a token longer than [`MAX_TOKEN_CHARS`]: the token
    /// index cannot rule it out.
    long_tokens: bool,
    /// The memory charged against [`IndexLimits::max_total_bytes`].
    charged: usize,
}

/// One search result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchResult {
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u32,
    /// The heading the match is under: its text and anchor.
    pub heading: Option<Heading>,
    pub snippet: String,
}

/// The results of one search.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchOutcome {
    pub results: Vec<SearchResult>,
    /// Matching lines in all documents searched (also past the caps).
    pub total_matches: usize,
    /// Documents with at least one match.
    pub documents: usize,
    /// True when [`MAX_RESULTS`] or [`MAX_HITS_PER_DOCUMENT`] cut the list.
    pub truncated: bool,
    /// True when the search stopped early because it was cancelled.
    pub cancelled: bool,
}

/// The key that identifies a path in the index: `/` as `\` and case
/// folded, so the same file reached from two roots counts once.
#[must_use]
pub fn path_key(path: &Path) -> String {
    fold(&path.to_string_lossy().replace('/', "\\"))
}

/// An in-memory index of Markdown documents: the text of each document,
/// split into lines with its headings, and a token index that narrows a
/// search to the documents that can match.
///
/// Memory is bounded by [`IndexLimits`]. The token index keeps the token
/// ids of each document; posting lists may hold ids of removed or replaced
/// documents and are checked against the document at search time, and are
/// rebuilt when stale entries outnumber live ones.
pub struct FullTextIndex {
    limits: IndexLimits,
    documents: Vec<Option<IndexedDocument>>,
    free: Vec<u32>,
    by_key: BTreeMap<String, u32>,
    vocabulary: HashMap<Box<str>, u32>,
    postings: Vec<Vec<u32>>,
    live_postings: usize,
    stale_postings: usize,
    text_bytes: usize,
    memory_bytes: usize,
}

impl Default for FullTextIndex {
    fn default() -> Self {
        Self::new(IndexLimits::default())
    }
}

impl FullTextIndex {
    #[must_use]
    pub fn new(limits: IndexLimits) -> Self {
        Self {
            limits,
            documents: Vec::new(),
            free: Vec::new(),
            by_key: BTreeMap::new(),
            vocabulary: HashMap::new(),
            postings: Vec::new(),
            live_postings: 0,
            stale_postings: 0,
            text_bytes: 0,
            memory_bytes: 0,
        }
    }

    #[must_use]
    pub fn limits(&self) -> IndexLimits {
        self.limits
    }

    /// Documents in the index.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// The bytes of document text kept.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        self.text_bytes
    }

    /// The estimated memory charged for all documents
    /// ([`IndexLimits::max_total_bytes`]).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }

    /// The stamp of the indexed version of `path`.
    #[must_use]
    pub fn stamp(&self, path: &Path) -> Option<FileStamp> {
        self.document(&path_key(path))
            .map(|document| document.stamp)
    }

    fn document(&self, key: &str) -> Option<&IndexedDocument> {
        let id = *self.by_key.get(key)?;
        self.documents.get(id as usize)?.as_ref()
    }

    /// Adds `path` with `source`, or replaces its indexed version.
    ///
    /// # Errors
    ///
    /// [`IndexRefusal`] when a cap does not allow it; an older version of
    /// the document is removed then.
    pub fn upsert(
        &mut self,
        path: &Path,
        stamp: FileStamp,
        source: &str,
    ) -> Result<(), IndexRefusal> {
        let key = path_key(path);
        self.remove_key(&key);
        if stamp.size > self.limits.max_file_bytes
            || source.len() as u64 > self.limits.max_file_bytes
        {
            return Err(IndexRefusal::TooLarge);
        }
        if self.by_key.len() >= self.limits.max_documents
            || self.memory_bytes.saturating_add(source.len()) > self.limits.max_total_bytes
        {
            return Err(IndexRefusal::Full);
        }
        let Some(text) =
            parse_document_bounded(source, self.limits.max_lines, self.limits.max_headings)
        else {
            return Err(IndexRefusal::TooLarge);
        };
        // The tokens of the text the matcher searches (heading text without
        // link and code markers), so the index never rules out a match.
        let mut long_tokens = false;
        let mut words: HashSet<String> = HashSet::new();
        for line in text.searchable_lines() {
            for token in tokenize(line) {
                if token.chars().count() > MAX_TOKEN_CHARS {
                    long_tokens = true;
                } else {
                    words.insert(token);
                }
            }
        }
        let charged = text.memory_bytes()
            + words
                .iter()
                .map(|word| TOKEN_COST + word.len())
                .sum::<usize>();
        if self.memory_bytes.saturating_add(charged) > self.limits.max_total_bytes {
            return Err(IndexRefusal::Full);
        }
        let id = match self.free.pop() {
            Some(id) => id,
            None => {
                self.documents.push(None);
                u32::try_from(self.documents.len() - 1).map_err(|_| IndexRefusal::Full)?
            }
        };
        let mut tokens: Vec<u32> = words
            .into_iter()
            .map(|word| self.token_id(word, id))
            .collect();
        tokens.sort_unstable();
        self.live_postings += tokens.len();
        self.text_bytes += text.text_bytes();
        self.memory_bytes += charged;
        self.by_key.insert(key.clone(), id);
        self.documents[id as usize] = Some(IndexedDocument {
            path: path.to_path_buf(),
            key,
            stamp,
            text,
            tokens,
            long_tokens,
            charged,
        });
        Ok(())
    }

    fn token_id(&mut self, word: String, document: u32) -> u32 {
        if let Some(&token) = self.vocabulary.get(word.as_str()) {
            self.postings[token as usize].push(document);
            return token;
        }
        let token = u32::try_from(self.postings.len()).unwrap_or(u32::MAX);
        self.postings.push(vec![document]);
        self.vocabulary.insert(word.into_boxed_str(), token);
        token
    }

    /// Removes `path` from the index.
    pub fn remove(&mut self, path: &Path) {
        self.remove_key(&path_key(path));
    }

    fn remove_key(&mut self, key: &str) {
        let Some(id) = self.by_key.remove(key) else {
            return;
        };
        if let Some(document) = self.documents.get_mut(id as usize).and_then(Option::take) {
            self.text_bytes -= document.text.text_bytes();
            self.memory_bytes -= document.charged;
            self.live_postings -= document.tokens.len();
            self.stale_postings += document.tokens.len();
            self.free.push(id);
        }
        if self.stale_postings > self.live_postings.max(1024) {
            self.rebuild_postings();
        }
    }

    /// Keeps only the documents whose key `keep` accepts.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let gone: Vec<String> = self
            .by_key
            .keys()
            .filter(|key| !keep(key))
            .cloned()
            .collect();
        for key in gone {
            self.remove_key(&key);
        }
    }

    /// Rebuilds the vocabulary and the posting lists from the documents.
    fn rebuild_postings(&mut self) {
        let mut words: Vec<Option<Box<str>>> = vec![None; self.postings.len()];
        for (word, token) in self.vocabulary.drain() {
            if let Some(slot) = words.get_mut(token as usize) {
                *slot = Some(word);
            }
        }
        self.postings.clear();
        self.live_postings = 0;
        self.stale_postings = 0;
        let mut renumbered: HashMap<u32, u32> = HashMap::new();
        for (id, document) in self.documents.iter_mut().enumerate() {
            let Some(document) = document else {
                continue;
            };
            for token in &mut document.tokens {
                let next = match renumbered.get(token) {
                    Some(next) => *next,
                    None => {
                        let next = u32::try_from(self.postings.len()).unwrap_or(u32::MAX);
                        self.postings.push(Vec::new());
                        if let Some(Some(word)) = words.get(*token as usize) {
                            self.vocabulary.insert(word.clone(), next);
                        }
                        renumbered.insert(*token, next);
                        next
                    }
                };
                *token = next;
                self.postings[next as usize].push(id as u32);
            }
            document.tokens.sort_unstable();
            self.live_postings += document.tokens.len();
        }
    }

    /// The documents that can hold a match: those that hold, for every word
    /// of the query, a word that contains it (or equals it, with whole
    /// words). `None` means "every document".
    fn candidates(&self, query: &Query) -> Option<Vec<u32>> {
        if query.tokens.is_empty() {
            return None;
        }
        let mut result: Option<HashSet<u32>> = None;
        for word in &query.tokens {
            let mut holders: HashSet<u32> = HashSet::new();
            let mut add = |token: u32| {
                for &document in &self.postings[token as usize] {
                    if self
                        .documents
                        .get(document as usize)
                        .and_then(Option::as_ref)
                        .is_some_and(|candidate| candidate.tokens.binary_search(&token).is_ok())
                    {
                        holders.insert(document);
                    }
                }
            };
            if query.options.whole_words {
                if let Some(&token) = self.vocabulary.get(word.as_str()) {
                    add(token);
                }
            } else {
                for (text, &token) in &self.vocabulary {
                    if text.contains(word.as_str()) {
                        add(token);
                    }
                }
            }
            result = Some(match result {
                None => holders,
                Some(previous) => previous.intersection(&holders).copied().collect(),
            });
            if result.as_ref().is_some_and(HashSet::is_empty) {
                break;
            }
        }
        // Documents with very long words are always checked.
        let mut set = result.unwrap_or_default();
        for (id, document) in self.documents.iter().enumerate() {
            if document
                .as_ref()
                .is_some_and(|document| document.long_tokens)
            {
                set.insert(id as u32);
            }
        }
        Some(set.into_iter().collect())
    }

    /// Searches the documents whose path `in_scope` accepts. Results are in
    /// path order (case-folded), then line order. `cancelled` is polled
    /// between documents.
    #[must_use]
    pub fn search(
        &self,
        query: &Query,
        mut in_scope: impl FnMut(&Path) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> SearchOutcome {
        let mut ids: Vec<u32> = match self.candidates(query) {
            Some(ids) => ids,
            None => self.by_key.values().copied().collect(),
        };
        // Path order: sort by key.
        ids.sort_by(|a, b| {
            let key = |id: &u32| {
                self.documents
                    .get(*id as usize)
                    .and_then(Option::as_ref)
                    .map_or("", |document| document.key.as_str())
            };
            key(a).cmp(key(b))
        });
        let mut outcome = SearchOutcome::default();
        for id in ids {
            if cancelled() {
                outcome.cancelled = true;
                break;
            }
            let Some(document) = self.documents.get(id as usize).and_then(Option::as_ref) else {
                continue;
            };
            if !in_scope(&document.path) {
                continue;
            }
            let room = MAX_RESULTS
                .saturating_sub(outcome.results.len())
                .min(MAX_HITS_PER_DOCUMENT);
            let (hits, total) = search_document(&document.text, query, room);
            if total == 0 {
                continue;
            }
            outcome.documents += 1;
            outcome.total_matches += total;
            if hits.len() < total {
                outcome.truncated = true;
            }
            outcome.results.extend(hits.into_iter().map(|hit| {
                SearchResult {
                    path: document.path.clone(),
                    line: hit.line,
                    heading: hit
                        .heading
                        .and_then(|index| document.text.headings().get(index as usize).cloned()),
                    snippet: hit.snippet,
                }
            }));
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str) -> Query {
        Query::new(text, SearchOptions::default()).expect("query")
    }

    #[test]
    fn tokens_are_folded_word_runs() {
        let tokens: Vec<String> = tokenize("Hello, wörld_2! ÄB-cd").collect();
        assert_eq!(tokens, ["hello", "wörld_2", "äb", "cd"]);
        assert_eq!(tokenize("  ...  ").count(), 0);
    }

    #[test]
    fn folding_keeps_the_character_count() {
        for text in ["İstanbul", "Straße", "ǅ", "ΣΑΣ", "abc"] {
            assert_eq!(fold(text).chars().count(), text.chars().count(), "{text}");
        }
    }

    #[test]
    fn headings_follow_the_renderer_rules() {
        let document = parse_document(
            "---\ntitle: # not a heading\n---\n# Intro\ntext\n```\n# code\n```\nSetup Guide\n===\n\n## Intro ##\n    # indented code\n#NoSpace\n### [Link](x.md) and `code`\n- item\n---\n",
        );
        let headings: Vec<(u8, &str, &str)> = document
            .headings()
            .iter()
            .map(|h| (h.level, h.text.as_str(), h.slug.as_str()))
            .collect();
        assert_eq!(
            headings,
            [
                (1, "Intro", "intro"),
                (1, "Setup Guide", "setup-guide"),
                (2, "Intro", "intro-1"),
                (3, "Link and code", "link-and-code"),
            ]
        );
    }

    #[test]
    fn matches_respect_case_and_whole_words() {
        let plain = query("cat");
        assert_eq!(find_in_line("Cat concat CAT", &plain).len(), 3);
        let whole = Query::new(
            "cat",
            SearchOptions {
                whole_words: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            find_in_line("Cat concat CAT cat_x", &whole),
            [(0, 3), (11, 14)]
        );
        let case = Query::new(
            "Cat",
            SearchOptions {
                match_case: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(find_in_line("Cat cat CAT", &case), [(0, 3)]);
        // Non-ASCII folding maps back to the original bytes.
        let umlaut = query("über");
        assert_eq!(find_in_line("x ÜBER y", &umlaut), [(2, 7)]);
        // A whole-word miss does not hide a later overlapping match.
        let aa = Query::new(
            "aa",
            SearchOptions {
                whole_words: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(find_in_line("aaa aa", &aa), [(4, 6)]);
    }

    #[test]
    fn empty_and_control_queries_are_refused_or_cleaned() {
        assert!(Query::new("   ", SearchOptions::default()).is_none());
        assert_eq!(query("a\u{7}b").text(), "a b");
        assert_eq!(
            query(&"x".repeat(MAX_QUERY_CHARS + 10)).text().len(),
            MAX_QUERY_CHARS
        );
    }

    #[test]
    fn snippets_are_bounded_and_marked() {
        let line = format!("{} needle {}", "a ".repeat(200), "b ".repeat(200));
        let start = line.find("needle").unwrap();
        let text = snippet(&line, start, start + 6);
        assert!(text.contains("needle"));
        assert!(text.starts_with('\u{2026}') && text.ends_with('\u{2026}'));
        assert!(text.chars().count() <= SNIPPET_CHARS + 2);
        assert_eq!(snippet("  short\tline  ", 2, 7), "short line");
    }

    #[test]
    fn the_index_narrows_by_tokens_and_reports_headings() {
        let mut index = FullTextIndex::default();
        let stamp = FileStamp {
            modified: 1,
            size: 10,
        };
        index
            .upsert(
                Path::new(r"C:\docs\a.md"),
                stamp,
                "# Install\nRun the installer.\n## Usage\nUse it.\n",
            )
            .unwrap();
        index
            .upsert(Path::new(r"C:\docs\b.md"), stamp, "Nothing here.\n")
            .unwrap();
        let outcome = index.search(&query("install"), |_| true, &|| false);
        assert_eq!(outcome.documents, 1);
        assert_eq!(outcome.results.len(), 2);
        assert_eq!(outcome.results[1].line, 2);
        assert_eq!(outcome.results[1].heading.as_ref().unwrap().slug, "install");
        let headings_only = Query::new(
            "usa",
            SearchOptions {
                headings_only: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        let outcome = index.search(&headings_only, |_| true, &|| false);
        assert_eq!(outcome.results.len(), 1);
        assert_eq!(outcome.results[0].snippet, "Usage");
        // Scope filter.
        let outcome = index.search(&query("here"), |path| path.ends_with("a.md"), &|| false);
        assert_eq!(outcome.documents, 0);
    }

    #[test]
    fn the_index_caps_documents_bytes_and_file_size() {
        // Two one-line, one-token documents of 10 bytes fit; a third does
        // not.
        let one = 10 + LINE_COST + TOKEN_COST + 10;
        let mut index = FullTextIndex::new(IndexLimits {
            max_documents: 3,
            max_file_bytes: 20,
            max_total_bytes: 2 * one + 5,
            ..IndexLimits::default()
        });
        let stamp = FileStamp::default();
        assert_eq!(
            index.upsert(Path::new(r"C:\a.md"), stamp, &"x".repeat(21)),
            Err(IndexRefusal::TooLarge)
        );
        index
            .upsert(Path::new(r"C:\a.md"), stamp, "0123456789")
            .unwrap();
        index
            .upsert(Path::new(r"C:\b.md"), stamp, "0123456789")
            .unwrap();
        assert_eq!(
            index.upsert(Path::new(r"C:\c.md"), stamp, "x"),
            Err(IndexRefusal::Full)
        );
        // Replacing a document frees its bytes first.
        index.upsert(Path::new(r"C:\A.MD"), stamp, "short").unwrap();
        assert_eq!(index.len(), 2);
        assert_eq!(index.text_bytes(), 15);
        assert_eq!(index.memory_bytes(), one + 5 + LINE_COST + TOKEN_COST + 5);
        // The document cap.
        let mut index = FullTextIndex::new(IndexLimits {
            max_documents: 1,
            ..IndexLimits::default()
        });
        index.upsert(Path::new(r"C:\a.md"), stamp, "a").unwrap();
        assert_eq!(
            index.upsert(Path::new(r"C:\b.md"), stamp, "b"),
            Err(IndexRefusal::Full)
        );
    }

    #[test]
    fn hostile_line_and_heading_counts_are_bounded() {
        let stamp = FileStamp::default();
        let limits = IndexLimits::default();
        let mut index = FullTextIndex::default();
        // A 2 MiB file of empty lines or of `#` lines is refused: it would
        // hold millions of lines or headings.
        let newlines = "\n".repeat(2 * 1024 * 1024);
        assert_eq!(
            index.upsert(Path::new(r"C:\n.md"), stamp, &newlines),
            Err(IndexRefusal::TooLarge)
        );
        let hashes = "#\n".repeat(1024 * 1024);
        assert_eq!(
            index.upsert(Path::new(r"C:\h.md"), stamp, &hashes),
            Err(IndexRefusal::TooLarge)
        );
        let headings = "# a\n".repeat(limits.max_headings + 1);
        assert_eq!(
            index.upsert(Path::new(r"C:\g.md"), stamp, &headings),
            Err(IndexRefusal::TooLarge)
        );
        assert!(index.is_empty());
        assert_eq!(index.memory_bytes(), 0);
        assert!(parse_document_bounded(&newlines, limits.max_lines, limits.max_headings).is_none());
        // At the caps, the charge covers the line table and the headings,
        // so the total cap bounds the real memory.
        let at_cap = "# a\n".repeat(limits.max_headings);
        index
            .upsert(Path::new(r"C:\ok.md"), stamp, &at_cap)
            .unwrap();
        let text = parse_document(&at_cap);
        assert!(index.memory_bytes() >= text.memory_bytes());
        assert!(
            text.memory_bytes() >= at_cap.len() + limits.max_headings * (LINE_COST + HEADING_COST)
        );
        // Many documents of short lines fill the total cap long before their
        // text alone would.
        let mut index = FullTextIndex::new(IndexLimits {
            max_total_bytes: 4 * 1024 * 1024,
            ..IndexLimits::default()
        });
        let lines = "x\n".repeat(100_000);
        let mut kept = 0;
        for number in 0..100 {
            let path = PathBuf::from(format!(r"C:\l\{number}.md"));
            if index.upsert(&path, stamp, &lines).is_ok() {
                kept += 1;
            }
        }
        assert!(kept < 4, "{kept} documents of 100,000 lines were kept");
        assert!(index.memory_bytes() <= 4 * 1024 * 1024);
    }

    #[test]
    fn heading_code_and_links_are_indexed_as_matched() {
        let mut index = FullTextIndex::default();
        index
            .upsert(
                Path::new(r"C:\c.md"),
                FileStamp::default(),
                "# foo`bar` and [link](https://example.com/zzz)\n\nBody.\n",
            )
            .unwrap();
        let outcome = index.search(&query("foobar"), |_| true, &|| false);
        assert_eq!(outcome.documents, 1);
        let outcome = index.search(&query("link"), |_| true, &|| false);
        assert_eq!(outcome.documents, 1);
    }

    #[test]
    fn removals_and_rebuilds_keep_searches_exact() {
        let mut index = FullTextIndex::default();
        for round in 0..3000_u32 {
            let path = PathBuf::from(format!(r"C:\d\{}.md", round % 7));
            index
                .upsert(
                    &path,
                    FileStamp::default(),
                    &format!("word{round} common\n"),
                )
                .unwrap();
        }
        assert_eq!(index.len(), 7);
        let outcome = index.search(&query("common"), |_| true, &|| false);
        assert_eq!(outcome.documents, 7);
        let outcome = index.search(&query("word2999"), |_| true, &|| false);
        assert_eq!(outcome.documents, 1);
        let outcome = index.search(&query("word5"), |_| true, &|| false);
        assert_eq!(outcome.documents, 0);
        index.retain(|key| key.ends_with("1.md"));
        assert_eq!(index.len(), 1);
    }

    #[test]
    fn substring_queries_find_partial_words_and_long_tokens() {
        let mut index = FullTextIndex::default();
        let long = "y".repeat(MAX_TOKEN_CHARS + 5);
        index
            .upsert(Path::new(r"C:\a.md"), FileStamp::default(), "configuration")
            .unwrap();
        index
            .upsert(Path::new(r"C:\b.md"), FileStamp::default(), &long)
            .unwrap();
        assert_eq!(
            index.search(&query("figur"), |_| true, &|| false).documents,
            1
        );
        assert_eq!(
            index.search(&query("yyyy"), |_| true, &|| false).documents,
            1
        );
        assert_eq!(
            index
                .search(&query("ion yy"), |_| true, &|| false)
                .documents,
            0
        );
    }
}
