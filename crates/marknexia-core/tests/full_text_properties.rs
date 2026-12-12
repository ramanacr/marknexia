//! Property tests for full-text search (FTS-1 to FTS-10): the token index
//! never loses a match that a plain scan finds, matches honor the options,
//! snippets stay bounded, and the history stays bounded and unique.
//!
//! A small deterministic generator (SplitMix64) drives the cases, so the
//! tests need no extra dependency and every failure reproduces from its
//! case number.

use std::collections::BTreeMap;
use std::path::PathBuf;

use marknexia_core::full_text::{
    FileStamp, FullTextIndex, IndexLimits, MAX_HITS_PER_DOCUMENT, Query, SNIPPET_CHARS,
    SearchOptions, find_in_line, fold, is_word_char, parse_document, search_document, snippet,
    tokenize,
};
use marknexia_core::search_history::{MAX_HISTORY_ENTRIES, SearchHistory};

const CASES: u64 = 120;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> usize {
        usize::try_from(self.next() % bound).unwrap()
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64)]
    }

    /// A word from a small vocabulary, so queries hit often.
    fn word(&mut self) -> String {
        self.pick(&[
            "alpha",
            "Alpha",
            "ALPHA",
            "beta",
            "alphabet",
            "gamma_ray",
            "ÜBER",
            "über",
            "x",
            "ab",
            "ba",
            "aba",
            "日本",
            "Straße",
            "İ",
            "café",
        ])
        .to_owned()
    }

    fn separator(&mut self) -> &'static str {
        self.pick(&[" ", " ", "-", ", ", "\t", ".", "`", "**", "_"])
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        match self.below(8) {
            0 => line.push_str(self.pick(&["# ", "## ", "### "])),
            1 => line.push_str("- "),
            2 => {
                return self
                    .pick(&["```", "~~~", "---", "===", "", "    # code"])
                    .to_owned();
            }
            _ => {}
        }
        for _ in 0..=self.below(6) {
            line.push_str(&self.word());
            line.push_str(self.separator());
        }
        line
    }

    fn document(&mut self) -> String {
        let mut text = String::new();
        for _ in 0..=self.below(12) {
            text.push_str(&self.line());
            text.push_str(if self.below(5) == 0 { "\r\n" } else { "\n" });
        }
        text
    }

    fn options(&mut self) -> SearchOptions {
        SearchOptions {
            headings_only: self.below(4) == 0,
            whole_words: self.below(2) == 0,
            match_case: self.below(3) == 0,
        }
    }

    fn query(&mut self) -> String {
        let mut text = self.word();
        if self.below(3) == 0 {
            text.push_str(self.separator());
            text.push_str(&self.word());
        }
        if self.below(3) == 0 {
            // A part of a word.
            let chars: Vec<char> = text.chars().collect();
            let start = self.below(chars.len() as u64);
            let end = start + 1 + self.below((chars.len() - start) as u64);
            text = chars[start..end].iter().collect();
        }
        text
    }
}

#[test]
fn the_token_index_finds_what_a_plain_scan_finds() {
    for case in 0..CASES {
        let mut rng = Rng(case);
        let mut index = FullTextIndex::new(IndexLimits::default());
        let mut truth: BTreeMap<String, String> = BTreeMap::new();
        for _ in 0..=rng.below(40) {
            let name = format!(r"C:\docs\{}.md", rng.below(12));
            if rng.below(6) == 0 {
                index.remove(&PathBuf::from(&name));
                truth.remove(&name);
            } else {
                let text = rng.document();
                index
                    .upsert(&PathBuf::from(&name), FileStamp::default(), &text)
                    .unwrap();
                truth.insert(name, text);
            }
        }
        assert_eq!(index.len(), truth.len(), "case {case}");
        for _ in 0..8 {
            let Some(query) = Query::new(&rng.query(), rng.options()) else {
                continue;
            };
            let outcome = index.search(&query, |_| true, &|| false);
            let mut documents = 0;
            let mut total = 0;
            for text in truth.values() {
                let (_, matches) =
                    search_document(&parse_document(text), &query, MAX_HITS_PER_DOCUMENT);
                if matches > 0 {
                    documents += 1;
                    total += matches;
                }
            }
            assert_eq!(
                (outcome.documents, outcome.total_matches),
                (documents, total),
                "case {case}, query {query:?}"
            );
        }
    }
}

#[test]
fn matches_honor_the_options() {
    for case in 0..CASES * 4 {
        let mut rng = Rng(case);
        let line = rng.line();
        let options = rng.options();
        let Some(query) = Query::new(&rng.query(), options) else {
            continue;
        };
        let mut previous_end = 0;
        for (start, end) in find_in_line(&line, &query) {
            assert!(start >= previous_end && start < end, "case {case}");
            previous_end = end;
            let found = &line[start..end];
            if options.match_case {
                assert_eq!(found, query.text(), "case {case}");
            } else {
                assert_eq!(fold(found), fold(query.text()), "case {case}");
            }
            if options.whole_words {
                let before = line[..start].chars().next_back();
                let after = line[end..].chars().next();
                if query.text().chars().next().is_some_and(is_word_char) {
                    assert!(!before.is_some_and(is_word_char), "case {case} {line:?}");
                }
                if query.text().chars().next_back().is_some_and(is_word_char) {
                    assert!(!after.is_some_and(is_word_char), "case {case} {line:?}");
                }
            }
            let text = snippet(&line, start, end);
            assert!(text.chars().count() <= SNIPPET_CHARS + 2, "case {case}");
            assert!(!text.chars().any(char::is_control), "case {case}");
        }
    }
}

#[test]
fn tokens_are_folded_words() {
    for case in 0..CASES {
        let mut rng = Rng(case);
        let text = rng.document();
        for token in tokenize(&text) {
            assert!(!token.is_empty());
            assert!(token.chars().all(is_word_char), "case {case}: {token:?}");
            assert_eq!(fold(&token), token, "case {case}");
        }
    }
}

#[test]
fn headings_are_unique_anchors() {
    for case in 0..CASES {
        let mut rng = Rng(case);
        let document = parse_document(&rng.document());
        let mut slugs: Vec<&str> = document
            .headings()
            .iter()
            .map(|heading| heading.slug.as_str())
            .filter(|slug| !slug.is_empty())
            .collect();
        for slug in &slugs {
            assert!(
                slug.chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_'),
                "case {case}: {slug:?}"
            );
        }
        let count = slugs.len();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), count, "case {case}");
    }
}

#[test]
fn the_history_stays_bounded_unique_and_round_trips() {
    for case in 0..CASES {
        let mut rng = Rng(case);
        let mut history = SearchHistory::new();
        for _ in 0..rng.below(120) {
            history.record(&rng.query());
        }
        let queries = history.queries();
        assert!(queries.len() <= MAX_HISTORY_ENTRIES);
        for (position, query) in queries.iter().enumerate() {
            assert!(!queries[..position].contains(query), "case {case}");
        }
        assert_eq!(
            SearchHistory::parse(&history.to_json()).unwrap(),
            history,
            "case {case}"
        );
    }
}
