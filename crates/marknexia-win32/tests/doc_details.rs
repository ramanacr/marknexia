//! The facts of a document for the status bar and the Document details
//! dialog: text formats, the percent read, the dialog lines, and the facts
//! the render worker attaches to a rendered file.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, UNIX_EPOCH},
};

use marknexia_core::contracts::AppTheme;
use marknexia_markdown::stats::analyze;
use marknexia_rendering::PageIdentity;
use marknexia_win32::{
    chrome_model::{ChromeCommand, route_chrome_key},
    doc_details::{
        DocumentDetails, ReadProgress, detail_lines, detail_text, format_count, meter_label,
        reading_time_text, size_text, status_text, status_visible_text, words_text,
    },
    documents::{RenderJob, build_document_full, read_source_with_facts},
};

const VK_I: u16 = 0x49;

fn details_for(source: &str) -> DocumentDetails {
    DocumentDetails::new(
        Path::new(r"C:\notes\plan.md"),
        source.len() as u64,
        Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        analyze(source),
    )
}

#[test]
fn counts_have_thousands_separators() {
    for (value, text) in [
        (0, "0"),
        (7, "7"),
        (999, "999"),
        (1_000, "1,000"),
        (12_345, "12,345"),
        (1_234_567, "1,234,567"),
        (u64::MAX, "18,446,744,073,709,551,615"),
    ] {
        assert_eq!(format_count(value), text);
    }
    assert_eq!(words_text(1), "1 word");
    assert_eq!(words_text(0), "0 words");
    assert_eq!(words_text(12_345), "12,345 words");
}

#[test]
fn reading_time_reads_as_minutes_then_hours() {
    assert_eq!(reading_time_text(1), "1 min");
    assert_eq!(reading_time_text(59), "59 min");
    assert_eq!(reading_time_text(60), "1 h");
    assert_eq!(reading_time_text(65), "1 h 5 min");
    assert_eq!(reading_time_text(1_500), "25 h");
}

#[test]
fn sizes_read_in_bytes_then_binary_units() {
    assert_eq!(size_text(0), "0 bytes");
    assert_eq!(size_text(1), "1 byte");
    assert_eq!(size_text(1023), "1023 bytes");
    assert_eq!(size_text(1024), "1.0 KB (1,024 bytes)");
    assert_eq!(size_text(12_595), "12.3 KB (12,595 bytes)");
    assert_eq!(size_text(5 * 1024 * 1024), "5.0 MB (5,242,880 bytes)");
    assert!(size_text(u64::MAX).contains("TB"));
}

#[test]
fn percent_read_follows_the_scroll_range() {
    let at = |top, max_top| ReadProgress { top, max_top }.percent();
    assert_eq!(at(0, 1000), 0);
    assert_eq!(at(1, 1000), 0);
    assert_eq!(at(500, 1000), 50);
    assert_eq!(at(999, 1000), 99);
    assert_eq!(at(1000, 1000), 100);
    // A page that fits in the window is fully shown.
    assert_eq!(at(0, 0), 100);
    // Overscroll and a range that shrank clamp.
    assert_eq!(at(1500, 1000), 100);
    assert_eq!(at(u32::MAX, u32::MAX), 100);
    assert_eq!(at(u32::MAX - 1, u32::MAX), 99);
}

#[test]
fn the_status_text_lists_the_facts_in_order() {
    // UI-32: the facts are parted by spacing, not by a middle dot.
    // 330 words: 330 / 220 = 1.5, which rounds to 2 minutes.
    let source = "word ".repeat(330);
    let details = details_for(&source);
    assert_eq!(status_text(&details, None, None), "330 words   2 min read");
    let progress = Some(ReadProgress {
        top: 250,
        max_top: 1000,
    });
    // The control's text (its accessible name) keeps the percent read.
    assert_eq!(
        status_text(&details, progress, Some("12 Dec 2026")),
        "330 words   2 min read   25% read   Modified 12 Dec 2026"
    );
    // The painted text leaves it out: the bar draws it next to the meter.
    assert_eq!(
        status_visible_text(&details, Some("12 Dec 2026")),
        "330 words   2 min read   Modified 12 Dec 2026"
    );
    assert!(!status_visible_text(&details, None).contains('\u{b7}'));
    // An empty date text is left out; one short document reads 1 minute.
    assert_eq!(
        status_text(&details_for("hello"), None, Some("")),
        "1 word   1 min read"
    );
}

/// UI-32: thousands separators in the word count, and the meter label.
#[test]
fn the_word_count_is_grouped_and_the_meter_label_is_a_percent() {
    let details = details_for(&"word ".repeat(2101));
    assert!(status_visible_text(&details, None).starts_with("2,101 words   10 min read"));
    assert_eq!(meter_label(18), "18%");
    assert_eq!(meter_label(0), "0%");
    assert_eq!(meter_label(250), "100%");
}

#[test]
fn the_dialog_lists_every_fact_on_its_own_line() {
    let source = "---\ntitle: Plan\nauthor: A. Writer\ntags: [a, b]\nstatus: draft\ndate: 2026-12-01\nowner: team\n---\n# Heading\n\nSee [other](other.md), [site](https://example.com) and [top](#top).\n\n![local](a.png) ![remote](https://example.com/b.png)\n";
    let details = details_for(source);
    let lines = detail_lines(
        &details,
        Some(ReadProgress { top: 1, max_top: 4 }),
        Some("12/1/2026 3:20 PM"),
    );
    for expected in [
        "File name: plan.md",
        r"Folder: C:\notes",
        "Last modified: 12/1/2026 3:20 PM",
        "Reading time: about 1 min at 220 words per minute",
        "Read so far: 25%",
        "Headings: 1",
        "Links to other documents: 1",
        "Web links: 1",
        "Links within this document: 1",
        "Other links: 0",
        "Local images: 1",
        "Remote images: 1",
        "Embedded images: 0",
        "Front matter:",
        "title (front matter): Plan",
        "author (front matter): A. Writer",
        "tags (front matter): a, b",
        "status (front matter): draft",
        "date (front matter): 2026-12-01",
        "owner (front matter): team",
    ] {
        assert!(
            lines.iter().any(|line| line == expected),
            "{expected:?} in {lines:#?}"
        );
    }
    // The known fields come first, in the documented order.
    let position = |wanted: &str| {
        lines
            .iter()
            .position(|line| line.starts_with(wanted))
            .unwrap()
    };
    assert!(position("title (") < position("author ("));
    assert!(position("author (") < position("tags ("));
    assert!(position("tags (") < position("status ("));
    assert!(position("status (") < position("date ("));
    assert!(position("date (") < position("owner ("));
    // The text uses CR LF, as an edit control needs.
    let text = detail_text(&details, None, None);
    assert!(text.contains("\r\nWords: "));
    assert!(!text.replace("\r\n", "").contains('\n'));
    assert!(text.contains("Last modified: not available"));
    assert!(!text.contains("Read so far"));
}

#[test]
fn a_document_without_front_matter_says_so() {
    let lines = detail_lines(&details_for("# Only a heading\n"), None, None);
    assert!(lines.iter().any(|line| line == "Front matter: none"));
    assert!(!lines.iter().any(|line| line.contains("(front matter)")));
}

#[test]
fn ctrl_i_opens_the_details() {
    assert_eq!(
        route_chrome_key(VK_I, true, false, false),
        Some(ChromeCommand::ShowDetails)
    );
    for (ctrl, shift, alt) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        assert_eq!(route_chrome_key(VK_I, ctrl, shift, alt), None);
    }
}

fn fixed_identity() -> Result<PageIdentity, String> {
    PageIdentity::new([7; 16], [8; 16]).map_err(|error| error.to_string())
}

fn job_for(path: PathBuf, builtin: Option<String>) -> RenderJob {
    RenderJob {
        tab_id: 1,
        ticket: 1,
        title: "plan.md".to_owned(),
        path,
        theme: AppTheme::System,
        allow_remote_assets: false,
        render_text_diagrams: false,
        reading: marknexia_core::reading::ReadingPreferences::default(),
        builtin,
        edited: None,
        page: marknexia_rendering::PageKind::Document,
        asset_root_hint: None,
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

fn temp_file(name: &str, contents: &str) -> PathBuf {
    let path = std::path::absolute(std::env::temp_dir().join(format!(
        "marknexia-details-{}-{:?}-{name}",
        std::process::id(),
        std::thread::current().id()
    )))
    .unwrap();
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn a_rendered_file_carries_its_facts() {
    let source = "---\ntitle: Plan\n---\n# Heading\n\ntwo words [a link](other.md)\n\n```\nnot counted\n```\n";
    let path = temp_file("facts.md", source);
    let built = build_document_full(&job_for(path.clone(), None), fixed_identity).unwrap();
    std::fs::remove_file(&path).ok();

    let details = built.details.expect("a file has details");
    assert!(details.file_name.ends_with("facts.md"));
    assert_eq!(Path::new(&details.folder), path.parent().unwrap());
    assert_eq!(details.size_bytes, source.len() as u64);
    assert!(details.modified.is_some());
    // The heading, two words and the two-word link text; not the code block
    // or the front matter.
    assert_eq!(details.stats.words, 5);
    assert_eq!(details.stats.headings, 1);
    assert_eq!(details.stats.document_links, 1);
    assert_eq!(
        details
            .stats
            .front_matter
            .as_ref()
            .and_then(|f| f.get("title")),
        Some("Plan")
    );
    // The page and its outline are unchanged by the extra work: the block
    // still renders in the body (a rule and a heading) as in .NET.
    assert_eq!(built.outline.len(), 2);
}

#[test]
fn a_page_the_shell_writes_has_no_details() {
    let built = build_document_full(
        &job_for(PathBuf::new(), Some("# Welcome\n".to_owned())),
        fixed_identity,
    )
    .unwrap();
    assert!(built.details.is_none());
}

#[test]
fn reading_a_source_reports_the_files_size_and_time() {
    let path = temp_file("facts-read.md", "abc");
    let (text, facts) = read_source_with_facts(&path, |_| Ok(()), 1024).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(text, "abc");
    assert_eq!(facts.size_bytes, 3);
    assert!(facts.modified.is_some());
}

#[test]
fn a_cancelled_job_has_no_details() {
    let path = temp_file("cancelled.md", "some words here\n");
    let job = job_for(path.clone(), None);
    job.cancelled
        .store(true, std::sync::atomic::Ordering::Release);
    // The render itself stops at its first poll.
    assert!(build_document_full(&job, fixed_identity).is_err());
    std::fs::remove_file(&path).ok();
}
