//! Display-only front matter: a small, bounded reader for the YAML-style
//! block that some Markdown files start with.
//!
//! ```text
//! ---
//! title: A document
//! tags: [one, two]
//! ---
//! ```
//!
//! This module only reads. It never changes how a document renders (the
//! block still appears in the page body, as in the .NET edition; see
//! `compat/decisions/document-statistics-and-details.md`). It is not a YAML
//! parser: it reads simple `key: value` lines, one level of `- item` lists,
//! flow lists (`[a, b]`) and folded or literal block text, and it skips
//! everything else. It never fails: malformed input gives fewer fields or
//! none.
//!
//! The work is bounded. Only the first [`MAX_BLOCK_BYTES`] bytes and
//! [`MAX_BLOCK_LINES`] lines are looked at, a block without a closing line
//! inside that window is not front matter, and the result holds at most
//! [`MAX_FIELDS`] fields of at most [`MAX_KEY_CHARS`] and
//! [`MAX_VALUE_CHARS`] characters.

/// The block, with its two fence lines, must end inside this many bytes.
pub const MAX_BLOCK_BYTES: usize = 64 * 1024;
/// The block, with its two fence lines, must end inside this many lines.
pub const MAX_BLOCK_LINES: usize = 1_000;
/// Fields kept; later fields are dropped.
pub const MAX_FIELDS: usize = 64;
/// Longest key, in characters; a longer key makes its line invalid.
pub const MAX_KEY_CHARS: usize = 64;
/// Longest value, in characters; a longer value is cut and ends in `…`.
pub const MAX_VALUE_CHARS: usize = 512;

/// The keys the details dialog shows first, in this order. Matching ignores
/// ASCII case.
pub const KNOWN_KEYS: [&str; 6] = ["title", "author", "authors", "tags", "status", "date"];

/// One `key: value` pair. `key` is as written; `value` is plain text with
/// control and bidirectional-formatting characters replaced by spaces.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Field {
    pub key: String,
    pub value: String,
}

/// The fields of a front matter block, in file order, keys unique when
/// compared without ASCII case (the first occurrence wins). Never empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrontMatter {
    fields: Vec<Field>,
}

impl FrontMatter {
    /// The fields in file order.
    #[must_use]
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// The value for `key`, ignoring ASCII case.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(key))
            .map(|field| field.value.as_str())
    }

    /// The fields to show: the [`KNOWN_KEYS`] first, in that order, then the
    /// rest in file order.
    #[must_use]
    pub fn display_fields(&self) -> Vec<&Field> {
        let known = |field: &Field| {
            KNOWN_KEYS
                .iter()
                .position(|key| field.key.eq_ignore_ascii_case(key))
        };
        let mut shown: Vec<&Field> = KNOWN_KEYS
            .iter()
            .filter_map(|key| {
                self.fields
                    .iter()
                    .find(|field| field.key.eq_ignore_ascii_case(key))
            })
            .collect();
        shown.extend(self.fields.iter().filter(|field| known(field).is_none()));
        shown
    }
}

/// The result of [`split`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Split<'a> {
    /// The fields, when the source starts with a valid block that has at
    /// least one field.
    pub front_matter: Option<FrontMatter>,
    /// The source after the block's closing line (a leading byte order mark
    /// is dropped); the whole source when there is no front matter.
    pub body: &'a str,
}

/// Reads the front matter at the start of `source`, if there is one.
///
/// A front matter block starts on the first line (after an optional byte
/// order mark) with `---` and ends at the next line that is `---` or `...`.
/// Trailing spaces and tabs on a fence line are ignored. A block that holds
/// no valid `key: value` line is not front matter (it may be a thematic
/// break and a paragraph), and then the whole source is the body.
#[must_use]
pub fn split(source: &str) -> Split<'_> {
    let none = Split {
        front_matter: None,
        body: source,
    };
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let window_end = floor_char_boundary(text, MAX_BLOCK_BYTES.min(text.len()));
    let window = &text[..window_end];
    // A line cut by the window is not complete, unless the window is the
    // whole text.
    let reaches_end = window_end == text.len();

    let mut lines = window.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return none;
    };
    if !first.ends_with('\n') || !is_fence(first, "---") {
        return none;
    }
    let mut offset = first.len();
    let mut block: Vec<&str> = Vec::new();
    for (count, line) in lines.enumerate() {
        if count + 2 > MAX_BLOCK_LINES {
            return none;
        }
        let complete = line.ends_with('\n') || reaches_end;
        if complete && (is_fence(line, "---") || is_fence(line, "...")) {
            let fields = parse_block(&block);
            if fields.is_empty() {
                return none;
            }
            return Split {
                front_matter: Some(FrontMatter { fields }),
                body: &text[offset + line.len()..],
            };
        }
        if !line.ends_with('\n') {
            // The window ends inside this line and no fence followed.
            return none;
        }
        offset += line.len();
        block.push(trim_eol(line));
    }
    none
}

/// The largest index `<= index` that is a character boundary of `text`.
fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn trim_eol(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn is_fence(line: &str, fence: &str) -> bool {
    trim_eol(line).trim_end_matches([' ', '\t']) == fence
}

fn parse_block(lines: &[&str]) -> Vec<Field> {
    let mut fields: Vec<Field> = Vec::new();
    let mut index = 0;
    while index < lines.len() && fields.len() < MAX_FIELDS {
        let line = lines[index];
        index += 1;
        let trimmed = line.trim();
        // Blank lines, comments, and lines that continue something this
        // reader does not follow (indented text, stray list items).
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || line.starts_with([' ', '\t'])
            || line.starts_with("- ")
            || line == "-"
        {
            continue;
        }
        let Some(colon) = key_colon(line) else {
            continue;
        };
        let key = unquote_key(line[..colon].trim());
        let rest = line[colon + 1..].trim();
        if key.is_empty()
            || key.chars().count() > MAX_KEY_CHARS
            || key.chars().any(|c| c.is_control())
        {
            continue;
        }
        let value = if rest.is_empty() || is_block_indicator(rest) {
            let literal = !rest.is_empty();
            let (value, used) = collect_children(&lines[index..], literal);
            index += used;
            value
        } else {
            scalar(rest)
        };
        let value = clean(&value);
        if value.is_empty()
            || fields
                .iter()
                .any(|field| field.key.eq_ignore_ascii_case(&key))
        {
            continue;
        }
        fields.push(Field { key, value });
    }
    fields
}

/// The index of the colon that ends the key: the first `:` followed by a
/// space, a tab or the end of the line. `http://x` has none.
fn key_colon(line: &str) -> Option<usize> {
    // A quoted key may contain colons.
    let search_from = match line.chars().next() {
        Some(quote @ ('"' | '\'')) => line[1..].find(quote).map_or(0, |end| end + 2),
        _ => 0,
    };
    let bytes = line.as_bytes();
    (search_from..bytes.len()).find(|&at| {
        bytes[at] == b':'
            && bytes
                .get(at + 1)
                .is_none_or(|next| matches!(next, b' ' | b'\t'))
    })
}

fn unquote_key(key: &str) -> String {
    for quote in ['"', '\''] {
        if let Some(inner) = key
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner.to_owned();
        }
    }
    key.to_owned()
}

fn is_block_indicator(text: &str) -> bool {
    matches!(text, "|" | ">" | "|-" | ">-" | "|+" | ">+")
}

/// The lines after a `key:` with no inline value: `- item` lines (indented
/// or not) become a comma-separated list; other indented lines become text
/// joined by spaces. Returns the value and the lines used.
fn collect_children(lines: &[&str], literal: bool) -> (String, usize) {
    let mut items: Vec<String> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut used = 0;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            used += 1;
            continue;
        }
        let indented = line.starts_with([' ', '\t']);
        let item = trimmed
            .strip_prefix("- ")
            .or_else(|| (trimmed == "-").then_some(""));
        if let Some(item) = item
            && !literal
        {
            let item = scalar(item.trim());
            if !item.is_empty() {
                items.push(item);
            }
        } else if indented {
            texts.push(trimmed.to_owned());
        } else {
            break;
        }
        used += 1;
        // Enough has been read; the rest of the block is skipped line by
        // line by the caller, so this cannot grow without bound either.
        if items.len() + texts.len() > MAX_VALUE_CHARS {
            break;
        }
    }
    let value = if items.is_empty() {
        texts.join(" ")
    } else {
        items.join(", ")
    };
    (value, used)
}

/// A scalar or flow-list value on the key's own line.
fn scalar(text: &str) -> String {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('"') {
        return double_quoted(rest);
    }
    if let Some(rest) = text.strip_prefix('\'') {
        return single_quoted(rest);
    }
    let text = strip_comment(text);
    if let Some(inner) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return inner
            .split(',')
            .map(|item| scalar(item.trim()))
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    }
    text.to_owned()
}

/// An unquoted value ends at ` #` (a YAML comment).
fn strip_comment(text: &str) -> &str {
    let mut previous_blank = false;
    for (at, character) in text.char_indices() {
        if character == '#' && previous_blank {
            return text[..at].trim_end();
        }
        previous_blank = character == ' ' || character == '\t';
    }
    text
}

/// The text of a double-quoted scalar after its opening quote. A missing
/// closing quote ends the value at the end of the line.
fn double_quoted(rest: &str) -> String {
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(character) = chars.next() {
        match character {
            '"' => break,
            '\\' => match chars.next() {
                Some('n' | 't' | 'r') => out.push(' '),
                Some(other) => out.push(other),
                None => {}
            },
            other => out.push(other),
        }
        if out.len() > MAX_VALUE_CHARS * 4 {
            break;
        }
    }
    out
}

/// The text of a single-quoted scalar after its opening quote (`''` is one
/// quote).
fn single_quoted(rest: &str) -> String {
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                break;
            }
        } else {
            out.push(character);
        }
        if out.len() > MAX_VALUE_CHARS * 4 {
            break;
        }
    }
    out
}

/// Plain display text: control and bidirectional-formatting characters
/// become spaces, runs of spaces collapse, and the length is capped.
fn clean(value: &str) -> String {
    let mut out = String::new();
    let mut characters = 0;
    let mut previous_space = true;
    for character in value.chars() {
        let character = if character.is_control() || is_bidi_format(character) {
            ' '
        } else {
            character
        };
        if character == ' ' {
            if previous_space {
                continue;
            }
            previous_space = true;
        } else {
            previous_space = false;
        }
        if characters == MAX_VALUE_CHARS {
            out.truncate(out.trim_end().len());
            out.push('\u{2026}');
            return out;
        }
        out.push(character);
        characters += 1;
    }
    out.truncate(out.trim_end().len());
    out
}

/// Characters that reorder or isolate text: the embedding and override
/// controls, the isolates, the marks, and the Arabic letter mark.
fn is_bidi_format(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(source: &str) -> Vec<(String, String)> {
        split(source)
            .front_matter
            .map(|front| {
                front
                    .fields()
                    .iter()
                    .map(|field| (field.key.clone(), field.value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn pair(key: &str, value: &str) -> (String, String) {
        (key.to_owned(), value.to_owned())
    }

    #[test]
    fn reads_the_common_fields_and_returns_the_body() {
        let source = "---\ntitle: Release notes\nauthor: A. Writer\ntags: [one, \"two\", 'three']\nstatus: draft\ndate: 2026-12-01\n---\n# Heading\n";
        let split = split(source);
        let front = split.front_matter.expect("front matter");
        assert_eq!(front.get("title"), Some("Release notes"));
        assert_eq!(front.get("AUTHOR"), Some("A. Writer"));
        assert_eq!(front.get("tags"), Some("one, two, three"));
        assert_eq!(front.get("status"), Some("draft"));
        assert_eq!(front.get("date"), Some("2026-12-01"));
        assert_eq!(split.body, "# Heading\n");
    }

    #[test]
    fn keeps_other_simple_keys_in_file_order() {
        let source = "---\nlayout: post\ntitle: T\nweight: 3\n---\n";
        let front = split(source).front_matter.unwrap();
        let shown: Vec<&str> = front
            .display_fields()
            .iter()
            .map(|field| field.key.as_str())
            .collect();
        // Known keys first, then the others as written.
        assert_eq!(shown, ["title", "layout", "weight"]);
    }

    #[test]
    fn reads_block_lists_with_or_without_indent() {
        let source = "---\ntags:\n  - alpha\n  - beta\ncategories:\n- x\n- y\ntitle: T\n---\n";
        assert_eq!(
            fields(source),
            [
                pair("tags", "alpha, beta"),
                pair("categories", "x, y"),
                pair("title", "T")
            ]
        );
    }

    #[test]
    fn folds_block_scalars_and_nested_text() {
        let source =
            "---\nsummary: >\n  one\n  two\nauthor:\n  name: N\n  email: n@example.com\n---\n";
        assert_eq!(
            fields(source),
            [
                pair("summary", "one two"),
                pair("author", "name: N email: n@example.com")
            ]
        );
    }

    #[test]
    fn handles_quotes_comments_and_colons_in_values() {
        let source = "---\ntitle: \"Say \\\"hi\\\": now\"\nname: 'it''s'\nurl: http://example.com/a:b\nnote: plain # comment\nhash: a#b\n---\n";
        assert_eq!(
            fields(source),
            [
                pair("title", "Say \"hi\": now"),
                pair("name", "it's"),
                pair("url", "http://example.com/a:b"),
                pair("note", "plain"),
                pair("hash", "a#b"),
            ]
        );
    }

    #[test]
    fn accepts_crlf_bom_dots_and_trailing_blanks_on_fences() {
        let source = "\u{feff}---  \r\ntitle: A\r\n...\t\r\nBody";
        let split = split(source);
        assert_eq!(split.front_matter.unwrap().get("title"), Some("A"));
        assert_eq!(split.body, "Body");
    }

    #[test]
    fn a_closing_fence_at_the_end_of_the_file_needs_no_newline() {
        let split = split("---\ntitle: A\n---");
        assert!(split.front_matter.is_some());
        assert_eq!(split.body, "");
    }

    #[test]
    fn first_duplicate_wins_and_empty_values_are_skipped() {
        let source = "---\ntitle: One\nTitle: Two\nstatus:\ndraft: \"\"\n---\n";
        assert_eq!(fields(source), [pair("title", "One")]);
    }

    #[test]
    fn not_front_matter() {
        for source in [
            "",
            "---",
            "---\n",
            "text\n---\ntitle: A\n---\n",
            " ---\ntitle: A\n---\n",
            "----\ntitle: A\n---\n",
            // No closing fence.
            "---\ntitle: A\n",
            // A thematic break around a paragraph holds no field.
            "---\n\nSome words here.\n\n---\n",
            "---\n---\n",
            // Lines that are not fields.
            "---\n# only a comment\n  indented\n- item\n---\n",
        ] {
            let split = split(source);
            assert!(split.front_matter.is_none(), "{source:?}");
            assert_eq!(split.body, source, "{source:?}");
        }
    }

    #[test]
    fn malformed_lines_are_skipped_and_the_rest_is_kept() {
        let source =
            "---\n: no key\nnot a field\n\u{1}ctl: x\nok: yes\nhttp://x.example\n---\nbody";
        assert_eq!(fields(source), [pair("ok", "yes")]);
        assert_eq!(split(source).body, "body");
    }

    #[test]
    fn values_lose_control_and_bidi_characters_and_are_capped() {
        let long = "w".repeat(MAX_VALUE_CHARS + 50);
        let source = format!("---\nspoof: a\u{202E}b\u{7}c\u{2066}d\nlong: {long}\n---\n");
        let parsed = fields(&source);
        assert_eq!(parsed[0], pair("spoof", "a b c d"));
        assert_eq!(parsed[1].1.chars().count(), MAX_VALUE_CHARS + 1);
        assert!(parsed[1].1.ends_with('\u{2026}'));
    }

    #[test]
    fn a_long_key_makes_its_line_invalid() {
        let key = "k".repeat(MAX_KEY_CHARS + 1);
        let source = format!("---\n{key}: v\nok: v\n---\n");
        assert_eq!(fields(&source), [pair("ok", "v")]);
    }

    #[test]
    fn keeps_at_most_max_fields() {
        let mut source = String::from("---\n");
        for index in 0..(MAX_FIELDS + 20) {
            source.push_str(&format!("k{index}: v\n"));
        }
        source.push_str("---\n");
        assert_eq!(fields(&source).len(), MAX_FIELDS);
    }

    #[test]
    fn an_unterminated_huge_block_is_rejected_after_bounded_work() {
        // Far larger than the window; the closing fence is beyond it.
        let mut source = String::from("---\n");
        source.push_str(&"key: value\n".repeat(MAX_BLOCK_BYTES));
        source.push_str("---\nbody\n");
        let split = split(&source);
        assert!(split.front_matter.is_none());
        assert_eq!(split.body.len(), source.len());
    }

    #[test]
    fn a_block_with_too_many_lines_is_rejected() {
        let mut source = String::from("---\n");
        source.push_str(&"a: b\n".repeat(MAX_BLOCK_LINES));
        source.push_str("---\n");
        assert!(split(&source).front_matter.is_none());
        let mut within = String::from("---\n");
        // Opening fence on line 1, the field on line 999, closing on line 1000.
        within.push_str(&"\n".repeat(MAX_BLOCK_LINES - 3));
        within.push_str("a: b\n---\n");
        assert!(split(&within).front_matter.is_some());
    }

    #[test]
    fn one_enormous_line_is_not_scanned_past_the_window() {
        let mut source = String::from("---\nkey: ");
        source.push_str(&"x".repeat(8 * 1024 * 1024));
        source.push_str("\n---\n");
        assert!(split(&source).front_matter.is_none());
    }

    #[test]
    fn a_window_cut_inside_a_multibyte_character_is_safe() {
        let mut source = String::from("---\n");
        while source.len() < MAX_BLOCK_BYTES - 1 {
            source.push('\u{e9}');
        }
        source.push_str("\n---\n");
        assert!(split(&source).front_matter.is_none());
    }

    #[test]
    fn a_truncated_fence_at_the_window_edge_is_not_a_close() {
        // The window ends after `---` of a longer line `----...`.
        let mut source = String::from("---\na: b\n");
        let pad = MAX_BLOCK_BYTES - source.len() - 3;
        source.push_str(&"#".repeat(pad - 1));
        source.push('\n');
        source.push_str("-----more\n---\n");
        assert!(split(&source).front_matter.is_none());
    }
}
