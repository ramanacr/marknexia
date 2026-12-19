//! Optional editing (Rust edition only, EDIT-1 to EDIT-12 in
//! `compat/decisions/optional-editing.md`): the text rules that do not touch
//! the file system.
//!
//! * [`decode_document`] reads the bytes of a Markdown file and records its
//!   encoding (UTF-8 with or without a byte order mark, UTF-16 LE or BE with
//!   a byte order mark) and its line ending. Other bytes are refused, so a
//!   save never changes the encoding of a file.
//! * [`editor_text`] gives the text for a Win32 edit control (CR LF line
//!   breaks); [`encode_document`] turns the edit control text back into
//!   bytes with the recorded encoding and line ending.
//! * [`check_file_name`], [`new_document_name`] and [`renamed_file_name`]
//!   validate the names that the user types.

use std::fmt;

/// The largest document the editor opens, in bytes. A larger file stays
/// read-only.
pub const MAX_EDIT_BYTES: usize = 4 * 1024 * 1024;
/// The longest file name, in UTF-16 code units (the NTFS limit).
pub const MAX_NAME_UNITS: usize = 255;
/// The extension that a new document gets.
pub const NEW_DOCUMENT_EXTENSION: &str = ".md";

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: [u8; 2] = [0xFF, 0xFE];
const UTF16_BE_BOM: [u8; 2] = [0xFE, 0xFF];

/// How the bytes of a document are encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16LeBom,
    Utf16BeBom,
}

impl TextEncoding {
    /// A short name for the user.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16LeBom => "UTF-16 LE",
            Self::Utf16BeBom => "UTF-16 BE",
        }
    }
}

/// The line break of a document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineEnding {
    CrLf,
    Lf,
    Cr,
}

impl LineEnding {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrLf => "\r\n",
            Self::Lf => "\n",
            Self::Cr => "\r",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::CrLf => "CRLF",
            Self::Lf => "LF",
            Self::Cr => "CR",
        }
    }
}

/// Why a document cannot be edited.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// Larger than [`MAX_EDIT_BYTES`].
    TooLarge { bytes: usize },
    /// Not UTF-8, and not UTF-16 with a byte order mark.
    NotUnicode,
    /// The text holds a NUL character, which a Win32 edit control cannot
    /// keep.
    HasNul,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { bytes } => write!(
                formatter,
                "the file is too large to edit here ({bytes} bytes; the limit is {MAX_EDIT_BYTES} bytes)"
            ),
            Self::NotUnicode => formatter.write_str(
                "the file is not UTF-8 or UTF-16 text, so a save could change its encoding",
            ),
            Self::HasNul => formatter.write_str("the file holds a NUL character"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A decoded document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedDocument {
    /// The text as stored (its own line breaks, no byte order mark).
    pub text: String,
    pub encoding: TextEncoding,
    pub line_ending: LineEnding,
}

/// Decodes the bytes of a document and records how they are encoded.
///
/// # Errors
///
/// [`DecodeError`] when the document is too large, is not Unicode text, or
/// holds a NUL character.
pub fn decode_document(bytes: &[u8]) -> Result<DecodedDocument, DecodeError> {
    if bytes.len() > MAX_EDIT_BYTES {
        return Err(DecodeError::TooLarge { bytes: bytes.len() });
    }
    let (text, encoding) = if let Some(body) = bytes.strip_prefix(&UTF8_BOM) {
        (utf8(body)?, TextEncoding::Utf8Bom)
    } else if let Some(body) = bytes.strip_prefix(&UTF16_LE_BOM) {
        (utf16(body, u16::from_le_bytes)?, TextEncoding::Utf16LeBom)
    } else if let Some(body) = bytes.strip_prefix(&UTF16_BE_BOM) {
        (utf16(body, u16::from_be_bytes)?, TextEncoding::Utf16BeBom)
    } else {
        (utf8(bytes)?, TextEncoding::Utf8)
    };
    if text.contains('\0') {
        return Err(DecodeError::HasNul);
    }
    let line_ending = detect_line_ending(&text);
    Ok(DecodedDocument {
        text,
        encoding,
        line_ending,
    })
}

fn utf8(bytes: &[u8]) -> Result<String, DecodeError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| DecodeError::NotUnicode)
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String, DecodeError> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(DecodeError::NotUnicode);
    }
    let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
    String::from_utf16(&units).map_err(|_| DecodeError::NotUnicode)
}

/// The most common line break of `text`. A tie goes to CR LF, then LF; a
/// text without a line break gets LF.
#[must_use]
pub fn detect_line_ending(text: &str) -> LineEnding {
    let (mut crlf, mut lf, mut cr) = (0_usize, 0_usize, 0_usize);
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' if characters.peek() == Some(&'\n') => {
                characters.next();
                crlf += 1;
            }
            '\r' => cr += 1,
            '\n' => lf += 1,
            _ => {}
        }
    }
    if crlf == 0 && lf == 0 && cr == 0 {
        LineEnding::Lf
    } else if crlf >= lf && crlf >= cr {
        LineEnding::CrLf
    } else if lf >= cr {
        LineEnding::Lf
    } else {
        LineEnding::Cr
    }
}

/// Every line break of `text` (CR LF, LF or CR) becomes `ending`.
#[must_use]
pub fn normalize_line_endings(text: &str, ending: LineEnding) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                out.push_str(ending.as_str());
            }
            '\n' => out.push_str(ending.as_str()),
            other => out.push(other),
        }
    }
    out
}

/// The text for a multiline Win32 edit control: CR LF line breaks.
#[must_use]
pub fn editor_text(text: &str) -> String {
    normalize_line_endings(text, LineEnding::CrLf)
}

/// The bytes to store for the edit control text `text`: its line breaks
/// become `ending`, then `encoding` (with its byte order mark) applies.
#[must_use]
pub fn encode_document(text: &str, encoding: TextEncoding, ending: LineEnding) -> Vec<u8> {
    let text = normalize_line_endings(text, ending);
    match encoding {
        TextEncoding::Utf8 => text.into_bytes(),
        TextEncoding::Utf8Bom => {
            let mut bytes = UTF8_BOM.to_vec();
            bytes.extend_from_slice(text.as_bytes());
            bytes
        }
        TextEncoding::Utf16LeBom => {
            let mut bytes = UTF16_LE_BOM.to_vec();
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            bytes
        }
        TextEncoding::Utf16BeBom => {
            let mut bytes = UTF16_BE_BOM.to_vec();
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_be_bytes());
            }
            bytes
        }
    }
}

/// The first text of a new document: a level 1 heading with its name.
#[must_use]
pub fn new_document_text(file_name: &str) -> String {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
        .trim();
    let title = if stem.is_empty() { "Untitled" } else { stem };
    format!("# {title}\n")
}

/// Why a file name is refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NameError {
    Empty,
    /// Longer than [`MAX_NAME_UNITS`] UTF-16 units.
    TooLong,
    /// Holds `\`, `/` or another character that Windows does not allow in a
    /// name (`<>:"|?*`, control characters).
    BadCharacter(char),
    /// Ends with a space or a dot (Windows would drop them).
    BadEnd,
    /// `.` or `..`.
    DotName,
    /// A reserved device name (`CON`, `NUL`, `COM1`, ...), with or without an
    /// extension.
    Reserved(String),
}

impl fmt::Display for NameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("type a name"),
            Self::TooLong => write!(
                formatter,
                "the name is longer than {MAX_NAME_UNITS} characters"
            ),
            Self::BadCharacter(character) if *character == '\\' || *character == '/' => {
                formatter.write_str("a name cannot hold a folder separator (\\ or /)")
            }
            Self::BadCharacter(character) if character.is_control() => {
                formatter.write_str("a name cannot hold a control character")
            }
            Self::BadCharacter(character) => {
                write!(formatter, "a name cannot hold the character {character}")
            }
            Self::BadEnd => formatter.write_str("a name cannot end with a space or a dot"),
            Self::DotName => formatter.write_str("a name cannot be . or .."),
            Self::Reserved(name) => write!(formatter, "{name} is a name that Windows reserves"),
        }
    }
}

impl std::error::Error for NameError {}

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn is_reserved(base: &str) -> bool {
    let upper = base.trim_end_matches(' ').to_ascii_uppercase();
    if RESERVED.contains(&upper.as_str()) {
        return true;
    }
    // COM0 to COM9 and LPT0 to LPT9, and the superscript digits ¹ ² ³.
    let Some(digit) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut characters = digit.chars();
    matches!(
        (characters.next(), characters.next()),
        (Some('0'..='9' | '\u{B9}' | '\u{B2}' | '\u{B3}'), None)
    )
}

/// Checks one file name (no folder part).
///
/// # Errors
///
/// [`NameError`] for the first rule the name breaks.
pub fn check_file_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.encode_utf16().count() > MAX_NAME_UNITS {
        return Err(NameError::TooLong);
    }
    if let Some(bad) = name.chars().find(|character| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    }) {
        return Err(NameError::BadCharacter(bad));
    }
    if name == "." || name == ".." {
        return Err(NameError::DotName);
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(NameError::BadEnd);
    }
    let base = name.split('.').next().unwrap_or(name);
    if is_reserved(base) {
        return Err(NameError::Reserved(base.to_owned()));
    }
    Ok(())
}

fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text.is_char_boundary(text.len() - suffix.len())
        && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The file name for a new document from the text the user typed: leading
/// and trailing white space go, and `.md` is added unless the name already
/// ends with `.md` or `.markdown`.
///
/// # Errors
///
/// [`NameError`] when the result is not a valid name.
pub fn new_document_name(typed: &str) -> Result<String, NameError> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(NameError::Empty);
    }
    let name = if ends_with_ignore_case(typed, ".md") || ends_with_ignore_case(typed, ".markdown") {
        typed.to_owned()
    } else {
        format!("{typed}{NEW_DOCUMENT_EXTENSION}")
    };
    check_file_name(&name)?;
    Ok(name)
}

/// The extension of `name` with its dot (`".md"`), or `""`.
#[must_use]
pub fn extension_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(0) | None => "",
        Some(position) => &name[position..],
    }
}

/// The name without its extension, for the rename prompt.
#[must_use]
pub fn stem_of(name: &str) -> &str {
    &name[..name.len() - extension_of(name).len()]
}

/// The new name for a renamed file: the extension of `current` always
/// stays. A typed name that already ends with it is kept as typed; else the
/// extension is added.
///
/// # Errors
///
/// [`NameError`] when the result is not a valid name.
pub fn renamed_file_name(current: &str, typed: &str) -> Result<String, NameError> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(NameError::Empty);
    }
    let extension = extension_of(current);
    let name = if extension.is_empty() || ends_with_ignore_case(typed, extension) {
        typed.to_owned()
    } else {
        format!("{typed}{extension}")
    };
    check_file_name(&name)?;
    if !extension.is_empty() && name.len() == extension.len() {
        return Err(NameError::Empty);
    }
    Ok(name)
}

/// What a save does with the text in the editor (EDIT-3, EDIT-4).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SavePlan {
    /// The text and the file on disk are what the editor read or last
    /// saved: nothing is written.
    Unchanged,
    /// Write these bytes.
    Write(Vec<u8>),
    /// The file changed on disk after the editor read it: ask the user,
    /// then write these bytes only when they agree.
    AskOverwrite(Vec<u8>),
    /// The encoded text is larger than [`MAX_EDIT_BYTES`]: nothing is
    /// written.
    TooLarge,
}

/// What closing the editor (its tab, the window, or the Edit toggle) needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseCheck {
    /// No unsaved change: close at once.
    Close,
    /// Unsaved changes: ask Save, Don't save or Cancel.
    AskUnsaved,
}

/// The save state machine of one open editor: the encoding and line ending
/// of the file, the text as last read or saved (in edit control form), and
/// whether the text in the control differs from it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditSession {
    encoding: TextEncoding,
    line_ending: LineEnding,
    saved_text: String,
    dirty: bool,
}

impl EditSession {
    /// A session for a decoded file. The text for the control is
    /// [`EditSession::editor_text`].
    #[must_use]
    pub fn new(decoded: &DecodedDocument) -> Self {
        Self {
            encoding: decoded.encoding,
            line_ending: decoded.line_ending,
            saved_text: editor_text(&decoded.text),
            dirty: false,
        }
    }

    /// The text to put in the edit control.
    #[must_use]
    pub fn editor_text(&self) -> &str {
        &self.saved_text
    }

    #[must_use]
    pub fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    #[must_use]
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The control's text changed. Returns whether the dirty state changed.
    pub fn edited(&mut self, current: &str) -> bool {
        let dirty = current != self.saved_text;
        let changed = dirty != self.dirty;
        self.dirty = dirty;
        changed
    }

    /// The bytes for `current`, with the file's encoding and line ending.
    #[must_use]
    pub fn encode(&self, current: &str) -> Vec<u8> {
        encode_document(current, self.encoding, self.line_ending)
    }

    /// What Save does for `current`, given whether the file on disk changed
    /// since the editor read or last saved it.
    #[must_use]
    pub fn plan_save(&self, current: &str, changed_on_disk: bool) -> SavePlan {
        if current == self.saved_text && !changed_on_disk {
            return SavePlan::Unchanged;
        }
        let bytes = self.encode(current);
        if bytes.len() > MAX_EDIT_BYTES {
            SavePlan::TooLarge
        } else if changed_on_disk {
            SavePlan::AskOverwrite(bytes)
        } else {
            SavePlan::Write(bytes)
        }
    }

    /// `current` was written: it is the new saved text.
    pub fn saved(&mut self, current: &str) {
        current.clone_into(&mut self.saved_text);
        self.dirty = false;
    }

    /// What closing needs now.
    #[must_use]
    pub fn close_check(&self) -> CloseCheck {
        if self.dirty {
            CloseCheck::AskUnsaved
        } else {
            CloseCheck::Close
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_save_state_machine_tracks_dirty_text_and_conflicts() {
        let decoded = decode_document(b"# A\nb\n").unwrap();
        let mut session = EditSession::new(&decoded);
        assert_eq!(session.editor_text(), "# A\r\nb\r\n");
        assert!(!session.is_dirty());
        assert_eq!(session.close_check(), CloseCheck::Close);
        let original = session.editor_text().to_owned();
        assert_eq!(session.plan_save(&original, false), SavePlan::Unchanged);
        // A change makes the session dirty; typing it back makes it clean.
        assert!(session.edited("# A\r\nbc\r\n"));
        assert!(session.is_dirty());
        assert_eq!(session.close_check(), CloseCheck::AskUnsaved);
        assert!(!session.edited("# A\r\nbc\r\n"));
        assert!(session.edited(&original));
        assert!(!session.is_dirty());
        // A save writes the file's own line ending and encoding.
        assert_eq!(
            session.plan_save("# A\r\nbc\r\n", false),
            SavePlan::Write(b"# A\nbc\n".to_vec())
        );
        // An external change asks first, even when the text is unchanged.
        assert_eq!(
            session.plan_save("# A\r\nbc\r\n", true),
            SavePlan::AskOverwrite(b"# A\nbc\n".to_vec())
        );
        assert_eq!(
            session.plan_save(&original, true),
            SavePlan::AskOverwrite(b"# A\nb\n".to_vec())
        );
        session.edited("x");
        session.saved("x");
        assert!(!session.is_dirty());
        assert_eq!(session.plan_save("x", false), SavePlan::Unchanged);
        // Too large: nothing is written.
        let big = "a".repeat(MAX_EDIT_BYTES + 1);
        assert_eq!(session.plan_save(&big, false), SavePlan::TooLarge);
        // UTF-16 doubles the bytes: the limit counts the encoded bytes.
        let wide = decode_document(b"\xFF\xFEa\x00").unwrap();
        let wide = EditSession::new(&wide);
        assert_eq!(wide.encoding(), TextEncoding::Utf16LeBom);
        let half = "a".repeat(MAX_EDIT_BYTES / 2);
        assert_eq!(wide.plan_save(&half, false), SavePlan::TooLarge);
    }

    #[test]
    fn mixed_and_lone_line_endings_round_trip_through_the_editor() {
        for (bytes, ending) in [
            (&b"a\r\nb\r\n"[..], LineEnding::CrLf),
            (&b"a\nb\n"[..], LineEnding::Lf),
            (&b"a\rb\r"[..], LineEnding::Cr),
            (&b"\xEF\xBB\xBFa\rb"[..], LineEnding::Cr),
        ] {
            let decoded = decode_document(bytes).unwrap();
            assert_eq!(decoded.line_ending, ending);
            let session = EditSession::new(&decoded);
            assert_eq!(session.encode(session.editor_text()), bytes);
        }
    }

    #[test]
    fn encodings_are_detected_and_round_trip() {
        let cases: [(&[u8], TextEncoding); 4] = [
            (b"# A\r\nb\r\n", TextEncoding::Utf8),
            (b"\xEF\xBB\xBF# A\nb\n", TextEncoding::Utf8Bom),
            (b"\xFF\xFE#\x00 \x00A\x00\n\x00", TextEncoding::Utf16LeBom),
            (b"\xFE\xFF\x00#\x00 \x00A\x00\r", TextEncoding::Utf16BeBom),
        ];
        for (bytes, encoding) in cases {
            let decoded = decode_document(bytes).unwrap();
            assert_eq!(decoded.encoding, encoding);
            let edited = editor_text(&decoded.text);
            assert_eq!(
                encode_document(&edited, decoded.encoding, decoded.line_ending),
                bytes,
                "{encoding:?}"
            );
        }
    }

    #[test]
    fn other_bytes_are_refused() {
        assert_eq!(
            decode_document(b"caf\xE9"),
            Err(DecodeError::NotUnicode),
            "Windows-1252 text is not guessed"
        );
        assert_eq!(
            decode_document(b"\xFF\xFE\x41"),
            Err(DecodeError::NotUnicode)
        );
        // A lone high surrogate.
        assert_eq!(
            decode_document(b"\xFF\xFE\x00\xD8"),
            Err(DecodeError::NotUnicode)
        );
        assert_eq!(decode_document(b"a\0b"), Err(DecodeError::HasNul));
        let big = vec![b'a'; MAX_EDIT_BYTES + 1];
        assert!(matches!(
            decode_document(&big),
            Err(DecodeError::TooLarge { .. })
        ));
        assert_eq!(decode_document(b"").unwrap().text, "");
    }

    #[test]
    fn line_endings_are_detected_and_kept() {
        assert_eq!(detect_line_ending("a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(detect_line_ending("a\nb\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending("a\rb\r"), LineEnding::Cr);
        assert_eq!(detect_line_ending("one line"), LineEnding::Lf);
        // Mixed: the most common wins; a tie goes to CR LF.
        assert_eq!(detect_line_ending("a\nb\nc\r\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending("a\nb\r\n"), LineEnding::CrLf);
        // The edit control always works with CR LF; the save restores LF.
        let decoded = decode_document(b"# T\n\nText\n").unwrap();
        let shown = editor_text(&decoded.text);
        assert_eq!(shown, "# T\r\n\r\nText\r\n");
        let typed = format!("{shown}More\r\n");
        assert_eq!(
            encode_document(&typed, decoded.encoding, decoded.line_ending),
            b"# T\n\nText\nMore\n"
        );
        // A stray LF or CR from a paste follows the file's ending too.
        assert_eq!(
            encode_document("a\nb\rc\r\n", TextEncoding::Utf8, LineEnding::CrLf),
            b"a\r\nb\r\nc\r\n"
        );
        // No final line break is added or removed.
        assert_eq!(
            encode_document("x", TextEncoding::Utf8, LineEnding::CrLf),
            b"x"
        );
    }

    #[test]
    fn utf16_keeps_characters_outside_the_basic_plane() {
        let text = "\u{1F600} ok\r\n";
        for encoding in [TextEncoding::Utf16LeBom, TextEncoding::Utf16BeBom] {
            let bytes = encode_document(text, encoding, LineEnding::CrLf);
            let decoded = decode_document(&bytes).unwrap();
            assert_eq!(decoded.text, text);
            assert_eq!(decoded.encoding, encoding);
        }
    }

    #[test]
    fn file_names_follow_the_windows_rules() {
        assert_eq!(check_file_name("notes.md"), Ok(()));
        assert_eq!(check_file_name("Ünïcode name.md"), Ok(()));
        assert_eq!(check_file_name(""), Err(NameError::Empty));
        assert_eq!(
            check_file_name(r"a\b.md"),
            Err(NameError::BadCharacter('\\'))
        );
        assert_eq!(check_file_name("a/b.md"), Err(NameError::BadCharacter('/')));
        assert_eq!(
            check_file_name("..\\x.md"),
            Err(NameError::BadCharacter('\\'))
        );
        for bad in ['<', '>', ':', '"', '|', '?', '*', '\u{1}', '\t'] {
            assert_eq!(
                check_file_name(&format!("a{bad}.md")),
                Err(NameError::BadCharacter(bad)),
                "{bad:?}"
            );
        }
        assert_eq!(check_file_name("."), Err(NameError::DotName));
        assert_eq!(check_file_name(".."), Err(NameError::DotName));
        assert_eq!(check_file_name("a.md "), Err(NameError::BadEnd));
        assert_eq!(check_file_name("a.md."), Err(NameError::BadEnd));
        for reserved in [
            "CON",
            "con.md",
            "Nul",
            "aux.txt.md",
            "COM1.md",
            "lpt9",
            "COM\u{B9}.md",
            "PRN ",
        ] {
            assert!(
                matches!(
                    check_file_name(reserved),
                    Err(NameError::Reserved(_) | NameError::BadEnd)
                ),
                "{reserved}"
            );
        }
        assert_eq!(check_file_name("CONSOLE.md"), Ok(()));
        assert_eq!(check_file_name("COM10.md"), Ok(()));
        assert_eq!(check_file_name(".hidden.md"), Ok(()));
        let long = "a".repeat(MAX_NAME_UNITS - 2);
        assert_eq!(check_file_name(&format!("{long}.m")), Ok(()));
        assert_eq!(
            check_file_name(&format!("{long}.md")),
            Err(NameError::TooLong)
        );
    }

    #[test]
    fn new_documents_get_the_markdown_extension() {
        assert_eq!(new_document_name(" Plan ").unwrap(), "Plan.md");
        assert_eq!(new_document_name("Plan.md").unwrap(), "Plan.md");
        assert_eq!(new_document_name("Plan.MD").unwrap(), "Plan.MD");
        assert_eq!(new_document_name("Plan.markdown").unwrap(), "Plan.markdown");
        assert_eq!(new_document_name("Plan.txt").unwrap(), "Plan.txt.md");
        assert_eq!(new_document_name("   "), Err(NameError::Empty));
        assert_eq!(
            new_document_name("con"),
            Err(NameError::Reserved("con".into()))
        );
        assert!(new_document_name("sub\\Plan").is_err());
        assert_eq!(new_document_text("Plan.md"), "# Plan\n");
        assert_eq!(new_document_text(".md"), "# Untitled\n");
    }

    #[test]
    fn a_rename_keeps_the_extension() {
        assert_eq!(renamed_file_name("a.md", "b").unwrap(), "b.md");
        assert_eq!(renamed_file_name("a.md", "b.md").unwrap(), "b.md");
        assert_eq!(renamed_file_name("a.md", "b.MD").unwrap(), "b.MD");
        assert_eq!(renamed_file_name("a.md", "b.txt").unwrap(), "b.txt.md");
        assert_eq!(
            renamed_file_name("a.markdown", "b.md").unwrap(),
            "b.md.markdown"
        );
        assert_eq!(renamed_file_name("a.md", "A").unwrap(), "A.md");
        assert_eq!(renamed_file_name("README", "INFO").unwrap(), "INFO");
        assert_eq!(renamed_file_name("a.md", ".md"), Err(NameError::Empty));
        assert_eq!(renamed_file_name("a.md", ""), Err(NameError::Empty));
        assert!(matches!(
            renamed_file_name("a.md", "x/y"),
            Err(NameError::BadCharacter('/'))
        ));
        assert!(matches!(
            renamed_file_name("a.md", "nul"),
            Err(NameError::Reserved(_))
        ));
        assert_eq!(stem_of("a.b.md"), "a.b");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(stem_of(".gitignore"), ".gitignore");
    }
}
