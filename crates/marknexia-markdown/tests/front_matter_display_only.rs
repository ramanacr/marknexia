//! Front matter is read for display only. The parser does not remove it from
//! the document, as in the .NET edition (Markdig without a YAML front matter
//! extension): the block still renders as a thematic break and a heading.
//! See `compat/decisions/document-statistics-and-details.md`.

use marknexia_markdown::{
    MarkdownEngine, MarkdownOptions, PulldownAdapter, front_matter, stats::analyze,
};

const SOURCE: &str = "---\ntitle: Notes\ntags: [a, b]\n---\n\n# Body\n";

#[test]
fn reading_the_front_matter_does_not_change_the_rendered_body() {
    let parsed = PulldownAdapter
        .parse(SOURCE, &MarkdownOptions::default())
        .expect("parse");
    // The block is part of the body today: a rule, then a setext heading.
    assert!(
        parsed.rendered_body_html.starts_with("<hr"),
        "{}",
        parsed.rendered_body_html
    );
    assert!(parsed.rendered_body_html.contains("title: Notes"));
    assert_eq!(parsed.headings.len(), 2);

    // The same source gives its fields to the details view.
    let split = front_matter::split(SOURCE);
    let fields = split.front_matter.expect("front matter");
    assert_eq!(fields.get("title"), Some("Notes"));
    assert_eq!(fields.get("tags"), Some("a, b"));
    // The statistics skip the block: one heading, and the words of the body.
    let stats = analyze(SOURCE);
    assert_eq!(stats.headings, 1);
    assert_eq!(stats.words, 1);
}
