//! Document statistics for the status bar and the details dialog: word
//! count, reading time, heading, link and image counts, and the front
//! matter fields.
//!
//! The numbers come from one pass over the pulldown-cmark event stream of
//! the document body (the source without its front matter). The pass is
//! linear in the source size, holds no per-element data (only counters),
//! and can be cancelled. The rules are in
//! `compat/decisions/document-statistics-and-details.md`.
//!
//! What counts as a word:
//!
//! * Prose counts: paragraphs, headings, list items, table cells, quotes,
//!   footnotes, link text and inline code.
//! * Fenced and indented code blocks (Mermaid and text diagrams too), raw
//!   HTML, math, image alt text and the front matter do not count.
//! * A word is a run of characters between white space that holds at least
//!   one letter or digit. Each Han, Hiragana or Katakana character counts as
//!   one word, because those scripts have no spaces between words.
//!
//! Links and images are read from the Markdown syntax. Bare URLs in text and
//! raw HTML (`<a>`, `<img>`) are not counted.

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::front_matter::{self, FrontMatter};

/// Reading speed used for the estimate, in words per minute.
pub const WORDS_PER_MINUTE: u64 = 220;

/// How many parser events pass between two checks of the cancel callback.
const CANCEL_INTERVAL: u32 = 4096;

/// What a link destination points at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkKind {
    /// A relative or absolute path to another file, with or without a
    /// fragment.
    Document,
    /// An `http:` or `https:` address, or one that starts with `//`.
    Web,
    /// A fragment of the same document (`#section`).
    Anchor,
    /// Anything else: `mailto:`, `tel:`, `file:`, other schemes, and an
    /// empty destination.
    Other,
}

/// Where an image comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageKind {
    /// A path or a `file:` address.
    Local,
    /// A network address: `http:`, `https:`, `//` or another scheme.
    Remote,
    /// A `data:` address, inside the document.
    Embedded,
}

/// The statistics of one document.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DocumentStats {
    pub words: u64,
    pub headings: u64,
    pub document_links: u64,
    pub web_links: u64,
    pub anchor_links: u64,
    pub other_links: u64,
    pub local_images: u64,
    pub remote_images: u64,
    pub embedded_images: u64,
    pub front_matter: Option<FrontMatter>,
}

impl DocumentStats {
    /// Estimated reading time in whole minutes (see [`reading_minutes`]).
    #[must_use]
    pub fn reading_minutes(&self) -> u64 {
        reading_minutes(self.words)
    }

    /// All links counted.
    #[must_use]
    pub fn links(&self) -> u64 {
        self.document_links
            .saturating_add(self.web_links)
            .saturating_add(self.anchor_links)
            .saturating_add(self.other_links)
    }

    /// All images counted.
    #[must_use]
    pub fn images(&self) -> u64 {
        self.local_images
            .saturating_add(self.remote_images)
            .saturating_add(self.embedded_images)
    }
}

/// The reading time for `words`: words divided by [`WORDS_PER_MINUTE`],
/// rounded to the nearest minute, and never less than one minute (an empty
/// document also reads 1).
#[must_use]
pub fn reading_minutes(words: u64) -> u64 {
    (words.saturating_add(WORDS_PER_MINUTE / 2) / WORDS_PER_MINUTE).max(1)
}

/// Classifies a link destination as written in the Markdown source.
#[must_use]
pub fn classify_link(destination: &str) -> LinkKind {
    let destination = destination.trim();
    if destination.is_empty() {
        return LinkKind::Other;
    }
    if destination.starts_with('#') {
        return LinkKind::Anchor;
    }
    if destination.starts_with("//") {
        return LinkKind::Web;
    }
    match scheme(destination) {
        Some(scheme) if is_web_scheme(scheme) => LinkKind::Web,
        Some(_) => LinkKind::Other,
        None => LinkKind::Document,
    }
}

/// Classifies an image source as written in the Markdown source.
#[must_use]
pub fn classify_image(source: &str) -> ImageKind {
    let source = source.trim();
    if source.starts_with("//") {
        return ImageKind::Remote;
    }
    match scheme(source) {
        Some(scheme) if scheme.eq_ignore_ascii_case("data") => ImageKind::Embedded,
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => ImageKind::Local,
        Some(_) => ImageKind::Remote,
        None => ImageKind::Local,
    }
}

fn is_web_scheme(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// The URI scheme of `text`, when it starts with one: two or more letters,
/// digits, `+`, `-` or `.`, the first a letter, then `:`. A single letter
/// is a drive (`C:\docs\a.md`), not a scheme.
fn scheme(text: &str) -> Option<&str> {
    let end = text.find(':')?;
    let scheme = &text[..end];
    let mut characters = scheme.chars();
    let valid = scheme.len() >= 2
        && characters.next().is_some_and(|c| c.is_ascii_alphabetic())
        && characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some(scheme)
}

/// Statistics for `source`, a whole Markdown file.
#[must_use]
pub fn analyze(source: &str) -> DocumentStats {
    analyze_cancellable(source, &|| false).unwrap_or_default()
}

/// [`analyze`], polling `cancelled` between batches of parser events.
/// Returns `None` once it answers `true`.
#[must_use]
pub fn analyze_cancellable(source: &str, cancelled: &dyn Fn() -> bool) -> Option<DocumentStats> {
    let split = front_matter::split(source);
    let mut stats = DocumentStats {
        front_matter: split.front_matter,
        ..DocumentStats::default()
    };
    // The same extensions as the renderer, so the same structure is seen.
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_MATH
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT;
    let mut words = WordCounter::default();
    let mut in_code_block = false;
    let mut image_depth = 0_u32;
    let mut since_check = 0_u32;
    for event in Parser::new_ext(split.body, options) {
        since_check += 1;
        if since_check >= CANCEL_INTERVAL {
            since_check = 0;
            if cancelled() {
                return None;
            }
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::CodeBlock(_) => {
                    in_code_block = true;
                    words.boundary();
                }
                Tag::Image { dest_url, .. } => {
                    match classify_image(&dest_url) {
                        ImageKind::Local => stats.local_images += 1,
                        ImageKind::Remote => stats.remote_images += 1,
                        ImageKind::Embedded => stats.embedded_images += 1,
                    }
                    image_depth += 1;
                }
                Tag::Link {
                    link_type,
                    dest_url,
                    ..
                } => {
                    // The destination of an e-mail autolink has no scheme.
                    let kind = if link_type == LinkType::Email {
                        LinkKind::Other
                    } else {
                        classify_link(&dest_url)
                    };
                    match kind {
                        LinkKind::Document => stats.document_links += 1,
                        LinkKind::Web => stats.web_links += 1,
                        LinkKind::Anchor => stats.anchor_links += 1,
                        LinkKind::Other => stats.other_links += 1,
                    }
                }
                Tag::Heading { .. } => {
                    stats.headings += 1;
                    words.boundary();
                }
                // Inline containers do not end a word: `foo*bar*` is one.
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Superscript
                | Tag::Subscript => {}
                _ => words.boundary(),
            },
            Event::End(tag) => match tag {
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    words.boundary();
                }
                TagEnd::Image => image_depth = image_depth.saturating_sub(1),
                TagEnd::Link
                | TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript => {}
                _ => words.boundary(),
            },
            Event::Text(text) | Event::Code(text) => {
                if !in_code_block && image_depth == 0 {
                    words.push(&text);
                }
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::TaskListMarker(_) => words.boundary(),
        }
    }
    stats.words = words.words;
    Some(stats)
}

/// Counts words across the text pieces of one block. `in_word` carries over
/// from one piece to the next, so text split by an escape or an entity
/// (`don\'t`) stays one word.
#[derive(Default)]
struct WordCounter {
    words: u64,
    in_word: bool,
}

impl WordCounter {
    fn boundary(&mut self) {
        self.in_word = false;
    }

    fn push(&mut self, text: &str) {
        for character in text.chars() {
            if is_ideograph_or_kana(character) {
                self.words = self.words.saturating_add(1);
                self.in_word = false;
            } else if character.is_alphanumeric() {
                if !self.in_word {
                    self.words = self.words.saturating_add(1);
                    self.in_word = true;
                }
            } else if character.is_whitespace() {
                self.in_word = false;
            }
            // Other characters (punctuation, symbols) neither start nor end
            // a word: `don't` and `well-known` are one word each, and a
            // lone `--` or `*` is none.
        }
    }
}

/// Han, Hiragana and Katakana characters, which are not separated by spaces.
fn is_ideograph_or_kana(character: char) -> bool {
    matches!(
        u32::from(character),
        0x3040..=0x30FF   // Hiragana, Katakana
        | 0x31F0..=0x31FF // Katakana phonetic extensions
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK unified ideographs
        | 0xF900..=0xFAFF // CJK compatibility ideographs
        | 0x20000..=0x2FA1F // CJK extensions B to F, compatibility supplement
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(source: &str) -> u64 {
        analyze(source).words
    }

    #[test]
    fn counts_prose_words() {
        assert_eq!(words(""), 0);
        assert_eq!(words("one two  three\nfour"), 4);
        assert_eq!(words("# Title here\n\nBody **bold** text."), 5);
        assert_eq!(words("don't well-known 3.14 a_b"), 4);
    }

    #[test]
    fn punctuation_alone_is_not_a_word() {
        assert_eq!(words("a -- b * c \u{2014} d"), 4);
        assert_eq!(words("---\n\n***\n"), 0);
    }

    #[test]
    fn inline_markup_does_not_split_a_word_but_blocks_do() {
        assert_eq!(words("foo*bar*baz"), 1);
        assert_eq!(words("foo`bar`"), 1);
        assert_eq!(words("- a\n- b\n"), 2);
        assert_eq!(words("a\\'b"), 1);
        assert_eq!(words("line one  \nline two"), 4);
    }

    #[test]
    fn list_quote_table_and_footnote_text_counts() {
        let source = "- item one\n- [ ] task two\n\n> quoted words\n\n| h1 | h2 |\n|----|----|\n| c1 | c2 |\n\nref[^1]\n\n[^1]: note text\n";
        // item one (2) task two (2) quoted words (2) h1 h2 c1 c2 (4) ref (1)
        // note text (2)
        assert_eq!(words(source), 13);
    }

    #[test]
    fn code_blocks_html_math_and_image_alt_do_not_count() {
        assert_eq!(
            words("before\n\n```rust\nfn main() { let x = 1; }\n```\n\nafter"),
            2
        );
        assert_eq!(words("before\n\n    indented code here\n\nafter"), 2);
        assert_eq!(words("```mermaid\ngraph TD\nA-->B\n```\n"), 0);
        assert_eq!(words("<div>raw html words</div>\n\ntext"), 1);
        assert_eq!(words("alpha $x + y$ beta"), 2);
        assert_eq!(words("![a long alt text](pic.png) after"), 1);
        // Inline code is prose.
        assert_eq!(words("call `do_it now` please"), 4);
    }

    #[test]
    fn link_text_counts_but_not_the_destination() {
        assert_eq!(words("[read the guide](docs/guide.md)"), 3);
    }

    #[test]
    fn front_matter_is_not_counted() {
        let source = "---\ntitle: A long title of words\ntags: [a, b]\n---\nbody text\n";
        let stats = analyze(source);
        assert_eq!(stats.words, 2);
        assert_eq!(
            stats.front_matter.unwrap().get("title"),
            Some("A long title of words")
        );
        // A block that is not front matter stays in the body.
        assert_eq!(words("---\n\nSome words here.\n\n---\n"), 3);
    }

    #[test]
    fn cjk_characters_count_one_each() {
        assert_eq!(words("\u{4f60}\u{597d}\u{4e16}\u{754c}"), 4);
        assert_eq!(words("hello \u{4f60}\u{597d} world"), 4);
        assert_eq!(words("\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}"), 5);
    }

    #[test]
    fn reading_time_rounds_and_has_a_minimum_of_one_minute() {
        assert_eq!(reading_minutes(0), 1);
        assert_eq!(reading_minutes(1), 1);
        assert_eq!(reading_minutes(109), 1);
        assert_eq!(reading_minutes(329), 1);
        // 330 / 220 = 1.5 rounds up.
        assert_eq!(reading_minutes(330), 2);
        assert_eq!(reading_minutes(440), 2);
        assert_eq!(reading_minutes(2200), 10);
        assert_eq!(reading_minutes(u64::MAX), u64::MAX / WORDS_PER_MINUTE);
    }

    #[test]
    fn counts_headings() {
        assert_eq!(analyze("# a\n\n## b\n\nSetext\n---\n\ntext").headings, 3);
        // The thematic break form is not a heading.
        assert_eq!(analyze("text\n\n---\n\ntext").headings, 0);
        // Headings in code blocks are not headings.
        assert_eq!(analyze("```\n# not a heading\n```\n").headings, 0);
    }

    #[test]
    fn classifies_link_destinations() {
        use LinkKind::{Anchor, Document, Other, Web};
        for (destination, kind) in [
            ("https://example.com/a", Web),
            ("HTTP://EXAMPLE.COM", Web),
            ("//cdn.example.com/x", Web),
            ("#section", Anchor),
            ("other.md", Document),
            ("./docs/other.md#part", Document),
            ("../up/other.md", Document),
            ("/rooted/other.md", Document),
            (r"docs\other.md", Document),
            ("C:\\docs\\a.md", Document),
            ("a:b", Document),
            ("mailto:me@example.com", Other),
            ("tel:+15550100", Other),
            ("ftp://example.com/f", Other),
            ("file:///C:/docs/a.md", Other),
            ("javascript:alert(1)", Other),
            ("", Other),
            ("  ", Other),
            ("  https://padded.example  ", Web),
            ("with space.md", Document),
            ("1http://x", Document),
        ] {
            assert_eq!(classify_link(destination), kind, "{destination:?}");
        }
    }

    #[test]
    fn classifies_image_sources() {
        use ImageKind::{Embedded, Local, Remote};
        for (source, kind) in [
            ("pic.png", Local),
            ("./img/pic.png", Local),
            ("C:\\img\\pic.png", Local),
            ("file:///C:/img/pic.png", Local),
            ("https://example.com/pic.png", Remote),
            ("http://example.com/pic.png", Remote),
            ("//cdn.example.com/pic.png", Remote),
            ("ftp://example.com/pic.png", Remote),
            ("data:image/png;base64,AAAA", Embedded),
            ("DATA:image/png;base64,AAAA", Embedded),
        ] {
            assert_eq!(classify_image(source), kind, "{source:?}");
        }
    }

    #[test]
    fn counts_links_and_images_from_markdown_syntax() {
        let source = "\
[doc](other.md) [doc2](sub/other.md#x) [web](https://example.com) [anchor](#top)
[mail](mailto:a@example.com) <https://auto.example> <me@example.com>
[ref link][r] [unresolved][nope]

![local](a.png) ![remote](https://example.com/b.png) ![inline](data:image/png;base64,AAAA)

[![badge](https://img.example/badge.svg)](https://example.com/build)

[r]: docs/ref.md
";
        let stats = analyze(source);
        // doc, doc2, ref link -> 3 document links.
        assert_eq!(stats.document_links, 3);
        // web, autolink, and the badge link -> 3 web links.
        assert_eq!(stats.web_links, 3);
        assert_eq!(stats.anchor_links, 1);
        // mail and the email autolink.
        assert_eq!(stats.other_links, 2);
        assert_eq!(stats.links(), 9);
        assert_eq!(stats.local_images, 1);
        // remote and the badge image.
        assert_eq!(stats.remote_images, 2);
        assert_eq!(stats.embedded_images, 1);
        assert_eq!(stats.images(), 4);
    }

    #[test]
    fn links_and_images_in_code_and_raw_html_are_not_counted() {
        let source = "```\n[a](b.md) ![i](c.png)\n```\n\n`[a](b.md)`\n\n<a href=\"x.md\">x</a> <img src=\"y.png\">\n";
        let stats = analyze(source);
        assert_eq!(stats.links(), 0);
        assert_eq!(stats.images(), 0);
    }

    #[test]
    fn a_large_document_is_counted_in_one_pass() {
        let paragraph = "word another-word [link](other.md) ![img](p.png)\n\n";
        let source = paragraph.repeat(50_000);
        let stats = analyze(&source);
        // "word", "another-word" and the link text "link" per paragraph.
        assert_eq!(stats.words, 150_000);
        assert_eq!(stats.document_links, 50_000);
        assert_eq!(stats.local_images, 50_000);
        assert_eq!(stats.reading_minutes(), (150_000 + 110) / 220);
    }

    #[test]
    fn hostile_nesting_does_not_overflow_or_hang() {
        let quotes = ">".repeat(100_000);
        let _ = analyze(&format!("{quotes} text\n"));
        let brackets = "[".repeat(50_000);
        let _ = analyze(&format!("{brackets}x{}\n", "](a)".repeat(50_000)));
        let emphasis = "*a ".repeat(50_000);
        let _ = analyze(&emphasis);
    }

    #[test]
    fn can_be_cancelled() {
        let source = "word\n\n".repeat(100_000);
        assert!(analyze_cancellable(&source, &|| true).is_none());
        // A small document never reaches a check.
        assert!(analyze_cancellable("tiny", &|| true).is_some());
    }
}
