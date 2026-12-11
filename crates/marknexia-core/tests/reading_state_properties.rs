//! Property tests for the reading-state store (RS-1 to RS-9).
//!
//! A small deterministic generator (SplitMix64) drives the cases, so the
//! tests need no extra dependency and every failure reproduces from its
//! case number.

use marknexia_core::reading_state::{
    ANCHOR_PART_SCALE, MAX_DOCUMENTS, MAX_SESSION_TABS, MAX_STATE_BYTES, ReadingPosition,
    ReadingState, Session, SessionTab, document_key,
};

const CASES: u64 = 150;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[usize::try_from(self.below(items.len() as u64)).unwrap()]
    }

    fn path(&mut self) -> String {
        const NAMES: &[&str] = &["a", "B", "café", "日本語", "x y", ".", "..", "read.md"];
        let base = match self.below(8) {
            0 => "\\\\Server\\Share".to_owned(),
            1 => "relative".to_owned(),
            2 => "\\\\?\\C:".to_owned(),
            _ => self.pick(&["C:", "c:", "D:"]).to_owned(),
        };
        let mut path = base;
        for _ in 0..=self.below(3) {
            path.push_str(self.pick(&["\\", "/"]));
            path.push_str(self.pick(NAMES));
        }
        // A small pool of documents, so updates hit existing records.
        path.push_str(&format!("\\{}.md", self.below(700)));
        path
    }

    fn position(&mut self) -> ReadingPosition {
        let anchor = match self.below(4) {
            0 => None,
            1 => Some("intro".to_owned()),
            2 => Some(format!("h-{}", self.below(50))),
            _ => Some("bad\u{7}".to_owned()),
        };
        ReadingPosition::new(
            u32::try_from(self.below(u64::from(u32::MAX))).unwrap(),
            u32::try_from(self.below(100_000)).unwrap(),
            anchor.as_deref(),
            u32::try_from(self.below(20_000)).unwrap(),
        )
    }
}

fn check_invariants(state: &ReadingState) {
    let documents = state.documents();
    assert!(documents.len() <= MAX_DOCUMENTS);
    for (index, record) in documents.iter().enumerate() {
        assert_eq!(document_key(record.path()).as_deref(), Some(record.key()));
        assert!(
            documents[..index]
                .iter()
                .all(|other| other.key() != record.key()),
            "duplicate key {}",
            record.key()
        );
        if let Some(position) = record.position() {
            assert!(position.percent() <= 100);
            assert!(position.ratio() <= ANCHOR_PART_SCALE);
            assert!(position.anchor_part() <= ANCHOR_PART_SCALE);
        }
    }
    assert!(state.session().tabs().len() <= MAX_SESSION_TABS);
    if let Some(active) = state.session().active() {
        assert!(active < state.session().tabs().len());
    }
}

#[test]
fn random_operations_keep_the_invariants_and_round_trip() {
    for case in 0..CASES {
        let mut rng = Rng(case);
        let mut state = ReadingState::new();
        let mut clock = 0_u64;
        for _ in 0..rng.below(1_500) {
            clock += rng.below(5);
            match rng.below(10) {
                0..=3 => {
                    let path = rng.path();
                    let accepted = state.record_open(&path, clock);
                    assert_eq!(accepted, document_key(&path).is_some(), "case {case}");
                    if accepted {
                        assert_eq!(state.last_opened(&path), Some(clock), "case {case}");
                        assert_eq!(
                            document_key(state.documents()[0].path()),
                            document_key(&path)
                        );
                    }
                }
                4..=7 => {
                    let path = rng.path();
                    let position = rng.position();
                    state.record_position(&path, position.clone(), clock);
                    if document_key(&path).is_some() {
                        assert_eq!(state.position(&path), Some(&position), "case {case}");
                        assert_eq!(state.progress(&path), Some(position.percent()));
                    }
                }
                8 => {
                    let path = rng.path();
                    state.forget(&path);
                    assert!(state.document(&path).is_none(), "case {case}");
                }
                _ => {
                    let tabs: Vec<SessionTab> = (0..rng.below(80))
                        .filter_map(|_| {
                            let position = rng.position();
                            SessionTab::new(&rng.path(), Some(position))
                        })
                        .collect();
                    let active = usize::try_from(rng.below(90)).ok();
                    state.set_session(Session::new(tabs, active));
                    state.set_restore_tabs(rng.below(2) == 0);
                }
            }
        }
        check_invariants(&state);
        let json = state.to_json();
        assert!(json.len() <= MAX_STATE_BYTES, "case {case}");
        let parsed = ReadingState::parse(&json).unwrap_or_else(|error| {
            panic!("case {case}: the written state does not parse: {error}")
        });
        assert_eq!(parsed, state, "case {case}");
        assert_eq!(parsed.to_json(), json, "case {case}: not stable");
    }
}

#[test]
fn mutated_documents_never_panic_and_stay_bounded() {
    let mut seed = ReadingState::new();
    for index in 0..40 {
        let path = format!("C:\\docs\\{index}.md");
        seed.record_open(&path, index);
        seed.record_position(
            &path,
            ReadingPosition::new(index as u32 * 10, 1_000, Some("intro"), 300),
            index + 1,
        );
    }
    seed.set_session(Session::new(
        vec![SessionTab::new("C:\\docs\\1.md", None).unwrap()],
        Some(0),
    ));
    let original = seed.to_json();
    for case in 0..2_000 {
        let mut rng = Rng(case);
        let mut bytes = original.clone();
        for _ in 0..=rng.below(8) {
            let index = usize::try_from(rng.below(bytes.len() as u64)).unwrap();
            match rng.below(3) {
                0 => bytes[index] = u8::try_from(rng.below(256)).unwrap(),
                1 => {
                    bytes.remove(index);
                }
                _ => bytes.insert(
                    index,
                    *b"{}[]\",:0-e"
                        .get(usize::try_from(rng.below(10)).unwrap())
                        .unwrap(),
                ),
            }
            if bytes.is_empty() {
                break;
            }
        }
        if let Ok(state) = ReadingState::parse(&bytes) {
            check_invariants(&state);
            assert!(state.to_json().len() <= MAX_STATE_BYTES);
        }
    }
}
