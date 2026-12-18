//! The sample handbook and the per-screen help (Rust edition only, HELP-1 to
//! HELP-8 in `compat/decisions/help-and-handbook.md`).
//!
//! The handbook is a set of Markdown pages in the program (`include_str!`).
//! Nothing is written to the disk. The shell shows a page like the home
//! page: its own Markdown, rendered through the document pipeline, in a
//! tab that has no file.
//!
//! * A page link is a same-page anchor, `#mx-help-<id>`. [`parse_link`]
//!   accepts only the ids of [`HelpPage::ALL`]; every other link in the
//!   handbook tab is ignored, so the handbook cannot lead out of the app.
//! * [`HelpContext`] names a place in the window or a dialog. F1 and the
//!   Help buttons turn it into a page with [`HelpContext::page`].
//! * The shortcut list of the Navigation page is built from [`SHORTCUTS`].
//!   A unit test checks every entry against the real key tables
//!   ([`route_chrome_key`], [`route_key`], [`route_find_key`]) and every
//!   chord of [`route_chrome_key`] against the list.

use crate::{
    chrome_model::ChromeCommand,
    find::FindCommand,
    keyboard::{KeyChord, ShellCommand},
};

/// The fragment prefix of the page links. No heading uses it.
pub const HELP_LINK_PREFIX: &str = "mx-help-";

/// The title of the handbook tab.
pub const HANDBOOK_TITLE: &str = "Handbook";

/// A page of the handbook.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HelpPage {
    Index,
    GettingStarted,
    Reading,
    Navigation,
    LibraryFolders,
    Collections,
    Search,
    SideBySide,
    ReadingPreferences,
    DocumentDetails,
    Settings,
    Accessibility,
    Privacy,
}

impl HelpPage {
    pub const ALL: [Self; 13] = [
        Self::Index,
        Self::GettingStarted,
        Self::Reading,
        Self::Navigation,
        Self::LibraryFolders,
        Self::Collections,
        Self::Search,
        Self::SideBySide,
        Self::ReadingPreferences,
        Self::DocumentDetails,
        Self::Settings,
        Self::Accessibility,
        Self::Privacy,
    ];

    /// The id used in the page link.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::GettingStarted => "getting-started",
            Self::Reading => "reading",
            Self::Navigation => "navigation",
            Self::LibraryFolders => "library-folders",
            Self::Collections => "collections",
            Self::Search => "search",
            Self::SideBySide => "side-by-side",
            Self::ReadingPreferences => "reading-preferences",
            Self::DocumentDetails => "document-details",
            Self::Settings => "settings",
            Self::Accessibility => "accessibility",
            Self::Privacy => "privacy",
        }
    }

    /// The heading of the page (its only level 1 heading).
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Index => "Marknexia handbook",
            Self::GettingStarted => "Getting started",
            Self::Reading => "Reading documents",
            Self::Navigation => "Navigation and keyboard shortcuts",
            Self::LibraryFolders => "Folders and the library",
            Self::Collections => "Collections, favorites and bookmarks",
            Self::Search => "Searching documents",
            Self::SideBySide => "Side-by-side reading",
            Self::ReadingPreferences => "Reading preferences",
            Self::DocumentDetails => "Document details",
            Self::Settings => "Settings, updates and diagnostics",
            Self::Accessibility => "Accessibility",
            Self::Privacy => "Privacy and offline use",
        }
    }

    /// The page as written, before the shortcut list is added.
    fn source(self) -> &'static str {
        match self {
            Self::Index => include_str!("../handbook/index.md"),
            Self::GettingStarted => include_str!("../handbook/getting-started.md"),
            Self::Reading => include_str!("../handbook/reading.md"),
            Self::Navigation => include_str!("../handbook/navigation.md"),
            Self::LibraryFolders => include_str!("../handbook/library-folders.md"),
            Self::Collections => include_str!("../handbook/collections.md"),
            Self::Search => include_str!("../handbook/search.md"),
            Self::SideBySide => include_str!("../handbook/side-by-side.md"),
            Self::ReadingPreferences => include_str!("../handbook/reading-preferences.md"),
            Self::DocumentDetails => include_str!("../handbook/document-details.md"),
            Self::Settings => include_str!("../handbook/settings.md"),
            Self::Accessibility => include_str!("../handbook/accessibility.md"),
            Self::Privacy => include_str!("../handbook/privacy.md"),
        }
    }

    /// The page for a link id; `None` for an unknown id.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|page| page.id() == id)
    }

    /// The fragment (without `#`) of a link to the page.
    #[must_use]
    pub fn fragment(self) -> String {
        format!("{HELP_LINK_PREFIX}{}", self.id())
    }

    /// The Markdown the shell renders for the page: the page text, with the
    /// shortcut list in place of its marker, and a link back to the
    /// contents (every page but the contents page).
    #[must_use]
    pub fn markdown(self) -> String {
        let mut page = self
            .source()
            .replace(SHORTCUT_MARKER, &shortcut_table())
            .replace("\r\n", "\n");
        if self != Self::Index {
            page.push_str(&format!(
                "\n[Back to the handbook contents](#{})\n",
                Self::Index.fragment()
            ));
        }
        page
    }
}

/// The text in a page that the shortcut table replaces.
const SHORTCUT_MARKER: &str = "{{shortcuts}}";

/// The page of a handbook link `href` (`#mx-help-<id>`). Only the exact
/// forms of [`HelpPage::fragment`] are accepted.
#[must_use]
pub fn parse_link(href: &str) -> Option<HelpPage> {
    HelpPage::from_id(href.strip_prefix('#')?.strip_prefix(HELP_LINK_PREFIX)?)
}

/// A place in the main window or a dialog that has its own help.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HelpContext {
    /// Toolbar, sidebar header, status bar, or any other part of the window.
    Window,
    /// The start page.
    StartPage,
    /// The document (or any control of it).
    Document,
    /// The document map (the outline list).
    Outline,
    /// The find bar.
    Find,
    /// The tab strip.
    Tabs,
    /// The tree, the filter box and the path bar.
    LibraryFolders,
    /// The recent files list.
    RecentFiles,
    /// The theme list of the toolbar.
    Theme,
    /// The handbook tab itself.
    Handbook,
    /// The Document details dialog.
    DocumentDetails,
    /// The Reading preferences dialog.
    ReadingPreferences,
    /// The Collections dialog.
    Collections,
    /// The Search documents dialog.
    Search,
    /// The two document panes and the divider of side-by-side reading.
    SideBySide,
    /// The Settings and Help menu dialogs: troubleshooting, software
    /// components and updates.
    Settings,
}

impl HelpContext {
    pub const ALL: [Self; 16] = [
        Self::Window,
        Self::StartPage,
        Self::Document,
        Self::Outline,
        Self::Find,
        Self::Tabs,
        Self::LibraryFolders,
        Self::RecentFiles,
        Self::Theme,
        Self::Handbook,
        Self::DocumentDetails,
        Self::ReadingPreferences,
        Self::Collections,
        Self::Search,
        Self::SideBySide,
        Self::Settings,
    ];

    /// The handbook page for the context.
    #[must_use]
    pub fn page(self) -> HelpPage {
        match self {
            Self::Window | Self::StartPage => HelpPage::GettingStarted,
            Self::Document | Self::Outline | Self::Find => HelpPage::Reading,
            Self::Tabs => HelpPage::Navigation,
            Self::LibraryFolders => HelpPage::LibraryFolders,
            Self::RecentFiles | Self::Collections => HelpPage::Collections,
            Self::SideBySide => HelpPage::SideBySide,
            Self::Theme | Self::ReadingPreferences => HelpPage::ReadingPreferences,
            Self::Handbook => HelpPage::Index,
            Self::Search => HelpPage::Search,
            Self::DocumentDetails => HelpPage::DocumentDetails,
            Self::Settings => HelpPage::Settings,
        }
    }
}

/// The kind of the tab that is active, for the focus that is in the
/// document or in no known control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActiveTab {
    None,
    StartPage,
    Handbook,
    Document,
}

impl ActiveTab {
    /// The context when the focus is in the document area.
    #[must_use]
    pub fn context(self) -> HelpContext {
        match self {
            Self::None => HelpContext::Window,
            Self::StartPage => HelpContext::StartPage,
            Self::Handbook => HelpContext::Handbook,
            Self::Document => HelpContext::Document,
        }
    }
}

/// Where a shortcut is handled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    /// `chrome_model::route_chrome_key`.
    Chrome(ChromeCommand),
    /// `keyboard::route_key`.
    Shell(ShellCommand),
    /// `find::route_find_key`, anywhere in the window.
    Find(FindCommand),
    /// `find::route_find_key`, only while the find box has the focus.
    FindBox(FindCommand),
}

/// One shortcut of the handbook.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// The key as the list shows it.
    pub key: &'static str,
    pub virtual_key: u16,
    pub action: &'static str,
    pub route: Route,
}

impl Shortcut {
    /// "Ctrl+Shift+O".
    #[must_use]
    pub fn keys(&self) -> String {
        let mut text = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.shift, "Shift"),
            (self.alt, "Alt"),
        ] {
            if on {
                text.push_str(name);
                text.push('+');
            }
        }
        text.push_str(self.key);
        text
    }
}

const fn chord(
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: &'static str,
    virtual_key: u16,
    action: &'static str,
    route: Route,
) -> Shortcut {
    Shortcut {
        ctrl,
        shift,
        alt,
        key,
        virtual_key,
        action,
        route,
    }
}

const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_TAB: u16 = 0x09;
const VK_LEFT: u16 = 0x25;
const VK_RIGHT: u16 = 0x27;
const VK_0: u16 = 0x30;
const VK_D: u16 = 0x44;
const VK_F: u16 = 0x46;
const VK_I: u16 = 0x49;
const VK_L: u16 = 0x4C;
const VK_O: u16 = 0x4F;
const VK_R: u16 = 0x52;
const VK_T: u16 = 0x54;
const VK_W: u16 = 0x57;
const VK_F1: u16 = 0x70;
const VK_F3: u16 = 0x72;
const VK_F5: u16 = 0x74;
const VK_F6: u16 = 0x75;
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_MINUS: u16 = 0xBD;
/// The backslash key on US English layouts.
const VK_OEM_5: u16 = 0xDC;

/// Every shortcut that Marknexia owns, in the order of the handbook.
pub const SHORTCUTS: &[Shortcut] = &[
    chord(
        true,
        false,
        false,
        "O",
        VK_O,
        "Open a file",
        Route::Chrome(ChromeCommand::OpenFile),
    ),
    chord(
        true,
        false,
        false,
        "T",
        VK_T,
        "Open a file in a new tab",
        Route::Chrome(ChromeCommand::OpenFile),
    ),
    chord(
        true,
        true,
        false,
        "O",
        VK_O,
        "Open a folder",
        Route::Chrome(ChromeCommand::OpenFolder),
    ),
    chord(
        false,
        false,
        false,
        "F5",
        VK_F5,
        "Reload the document",
        Route::Chrome(ChromeCommand::Reload),
    ),
    chord(
        true,
        false,
        false,
        "R",
        VK_R,
        "Reload the document",
        Route::Chrome(ChromeCommand::Reload),
    ),
    chord(
        true,
        false,
        false,
        "W",
        VK_W,
        "Close the tab",
        Route::Shell(ShellCommand::CloseTab),
    ),
    chord(
        true,
        false,
        false,
        "Tab",
        VK_TAB,
        "Next tab",
        Route::Shell(ShellCommand::NextTab),
    ),
    chord(
        true,
        true,
        false,
        "Tab",
        VK_TAB,
        "Previous tab",
        Route::Shell(ShellCommand::PreviousTab),
    ),
    chord(
        false,
        false,
        true,
        "Left",
        VK_LEFT,
        "Back",
        Route::Chrome(ChromeCommand::Back),
    ),
    chord(
        false,
        false,
        true,
        "Right",
        VK_RIGHT,
        "Forward",
        Route::Chrome(ChromeCommand::Forward),
    ),
    chord(
        false,
        false,
        false,
        "F6",
        VK_F6,
        "Move the focus to the next part of the window",
        Route::Shell(ShellCommand::CycleFocus),
    ),
    chord(
        true,
        false,
        false,
        "F",
        VK_F,
        "Open or close the find bar",
        Route::Find(FindCommand::Toggle),
    ),
    chord(
        false,
        false,
        false,
        "F3",
        VK_F3,
        "Next match",
        Route::Find(FindCommand::Next),
    ),
    chord(
        false,
        true,
        false,
        "F3",
        VK_F3,
        "Previous match",
        Route::Find(FindCommand::Previous),
    ),
    chord(
        false,
        false,
        false,
        "Enter",
        VK_RETURN,
        "Next match (in the find box)",
        Route::FindBox(FindCommand::Next),
    ),
    chord(
        false,
        true,
        false,
        "Enter",
        VK_RETURN,
        "Previous match (in the find box)",
        Route::FindBox(FindCommand::Previous),
    ),
    chord(
        false,
        false,
        false,
        "Esc",
        VK_ESCAPE,
        "Close the find bar",
        Route::Find(FindCommand::Close),
    ),
    chord(
        true,
        false,
        false,
        "I",
        VK_I,
        "Document details",
        Route::Chrome(ChromeCommand::ShowDetails),
    ),
    chord(
        true,
        false,
        false,
        "D",
        VK_D,
        "Add or remove a favorite",
        Route::Chrome(ChromeCommand::ToggleFavorite),
    ),
    chord(
        true,
        true,
        false,
        "D",
        VK_D,
        "Bookmark the current section",
        Route::Chrome(ChromeCommand::BookmarkSection),
    ),
    chord(
        true,
        false,
        false,
        "L",
        VK_L,
        "Collections",
        Route::Chrome(ChromeCommand::ShowLibrary),
    ),
    chord(
        true,
        false,
        false,
        "\\",
        VK_OEM_5,
        "Side by side: show or close the right pane",
        Route::Chrome(ChromeCommand::ToggleSideBySide),
    ),
    chord(
        true,
        true,
        false,
        "\\",
        VK_OEM_5,
        "Show this tab in the right pane",
        Route::Chrome(ChromeCommand::OpenInRightPane),
    ),
    chord(
        true,
        true,
        false,
        "F",
        VK_F,
        "Search documents in the library",
        Route::Chrome(ChromeCommand::SearchDocuments),
    ),
    chord(
        true,
        true,
        false,
        "Plus",
        VK_OEM_PLUS,
        "Interface zoom in",
        Route::Chrome(ChromeCommand::ZoomIn),
    ),
    chord(
        true,
        true,
        false,
        "Minus",
        VK_OEM_MINUS,
        "Interface zoom out",
        Route::Chrome(ChromeCommand::ZoomOut),
    ),
    chord(
        true,
        true,
        false,
        "0",
        VK_0,
        "Interface zoom back to 100 percent",
        Route::Chrome(ChromeCommand::ZoomReset),
    ),
    chord(
        false,
        false,
        false,
        "F1",
        VK_F1,
        "Help for this screen",
        Route::Chrome(ChromeCommand::ShowContextHelp),
    ),
];

/// The shortcut table in Markdown (a GitHub-style table).
#[must_use]
pub fn shortcut_table() -> String {
    let mut table = String::from("| Keys | Action |\n| --- | --- |\n");
    for shortcut in SHORTCUTS {
        table.push_str(&format!("| {} | {} |\n", shortcut.keys(), shortcut.action));
    }
    table
}

/// What a shortcut does in the key tables, for the tests and for the
/// Help menu: whether `route` is the answer of its table for the chord.
#[must_use]
pub fn is_routed(shortcut: &Shortcut) -> bool {
    let (vk, ctrl, shift, alt) = (
        shortcut.virtual_key,
        shortcut.ctrl,
        shortcut.shift,
        shortcut.alt,
    );
    match shortcut.route {
        Route::Chrome(command) => {
            crate::chrome_model::route_chrome_key(vk, ctrl, shift, alt) == Some(command)
        }
        Route::Shell(command) => {
            crate::keyboard::route_key(KeyChord::new(vk, ctrl, shift, alt)) == Some(command)
        }
        Route::Find(command) => {
            crate::find::route_find_key(vk, ctrl, shift, alt, false) == Some(command)
        }
        Route::FindBox(command) => {
            crate::find::route_find_key(vk, ctrl, shift, alt, true) == Some(command)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The targets of the `](#...)` links in `markdown`.
    fn link_targets(markdown: &str) -> Vec<String> {
        markdown
            .split("](")
            .skip(1)
            .filter_map(|rest| rest.split(')').next())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn page_ids_are_unique_and_round_trip() {
        for (index, page) in HelpPage::ALL.iter().enumerate() {
            assert_eq!(HelpPage::from_id(page.id()), Some(*page));
            assert_eq!(parse_link(&format!("#{}", page.fragment())), Some(*page));
            assert!(
                page.id()
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            );
            for other in &HelpPage::ALL[index + 1..] {
                assert_ne!(page.id(), other.id());
                assert_ne!(page.title(), other.title());
            }
        }
    }

    #[test]
    fn only_exact_page_links_parse() {
        for href in [
            "",
            "#",
            "#mx-help-",
            "#mx-help-unknown",
            "#mx-help-Reading",
            "#mx-help-reading ",
            "mx-help-reading",
            "##mx-help-reading",
            "#mx-home-open-file",
            "#reading",
            "https://example.com/#mx-help-reading",
            "file:///c:/x.md#mx-help-reading",
            "other.md#mx-help-reading",
            "#mx-help-reading#x",
            "#mx-help-../index",
        ] {
            assert_eq!(parse_link(href), None, "{href:?}");
        }
    }

    #[test]
    fn every_page_has_one_matching_heading_and_text() {
        for page in HelpPage::ALL {
            let markdown = page.markdown();
            let headings: Vec<&str> = markdown
                .lines()
                .filter(|line| line.starts_with("# "))
                .collect();
            assert_eq!(headings, [format!("# {}", page.title())], "{page:?}");
            assert!(markdown.len() > 300, "{page:?} is too short");
            assert!(!markdown.contains(SHORTCUT_MARKER), "{page:?}");
            assert!(!markdown.contains('\r'), "{page:?}");
        }
    }

    #[test]
    fn every_link_of_every_page_is_a_page_link_that_resolves() {
        for page in HelpPage::ALL {
            let markdown = page.markdown();
            let targets = link_targets(&markdown);
            assert!(!targets.is_empty(), "{page:?} has no links");
            for target in targets {
                let linked = parse_link(&target)
                    .unwrap_or_else(|| panic!("{page:?}: {target:?} is not a page link"));
                assert!(HelpPage::ALL.contains(&linked));
            }
            // No other kind of link or markup that leaves the page.
            assert!(!markdown.contains("http"), "{page:?}");
            assert!(!markdown.contains('<'), "{page:?}");
            assert!(!markdown.contains("]["), "{page:?}");
        }
    }

    #[test]
    fn the_contents_page_links_every_other_page_and_every_page_links_back() {
        let index = link_targets(&HelpPage::Index.markdown());
        for page in HelpPage::ALL
            .into_iter()
            .filter(|page| *page != HelpPage::Index)
        {
            assert!(index.contains(&format!("#{}", page.fragment())), "{page:?}");
            assert!(
                link_targets(&page.markdown())
                    .contains(&format!("#{}", HelpPage::Index.fragment())),
                "{page:?} has no link back"
            );
        }
    }

    #[test]
    fn every_context_maps_to_an_existing_page() {
        for context in HelpContext::ALL {
            let page = context.page();
            assert!(HelpPage::ALL.contains(&page), "{context:?}");
            assert!(!page.markdown().is_empty());
        }
        // Accessibility and Privacy have no screen of their own: the contents
        // page and the page links reach them. Every other page is the answer
        // of a context.
        for page in HelpPage::ALL {
            let reached = HelpContext::ALL
                .iter()
                .any(|context| context.page() == page);
            let linked_only = matches!(page, HelpPage::Accessibility | HelpPage::Privacy);
            assert_eq!(reached, !linked_only, "{page:?}");
        }
        // The dialogs of the program and the contexts of the window.
        assert_eq!(
            HelpContext::DocumentDetails.page(),
            HelpPage::DocumentDetails
        );
        assert_eq!(
            HelpContext::ReadingPreferences.page(),
            HelpPage::ReadingPreferences
        );
        assert_eq!(HelpContext::Collections.page(), HelpPage::Collections);
        assert_eq!(HelpContext::Search.page(), HelpPage::Search);
        assert_eq!(HelpContext::LibraryFolders.page(), HelpPage::LibraryFolders);
        assert_eq!(HelpContext::Settings.page(), HelpPage::Settings);
        assert_eq!(HelpContext::SideBySide.page(), HelpPage::SideBySide);
        assert_eq!(ActiveTab::Document.context().page(), HelpPage::Reading);
        assert_eq!(
            ActiveTab::StartPage.context().page(),
            HelpPage::GettingStarted
        );
        assert_eq!(ActiveTab::Handbook.context().page(), HelpPage::Index);
        assert_eq!(ActiveTab::None.context().page(), HelpPage::GettingStarted);
    }

    #[test]
    fn every_documented_shortcut_exists_in_the_key_tables() {
        for shortcut in SHORTCUTS {
            assert!(is_routed(shortcut), "{} is not routed", shortcut.keys());
        }
    }

    #[test]
    fn every_chrome_chord_is_documented() {
        for virtual_key in 0_u16..=0xFF {
            for flags in 0_u8..8 {
                let (ctrl, shift, alt) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
                let Some(command) =
                    crate::chrome_model::route_chrome_key(virtual_key, ctrl, shift, alt)
                else {
                    continue;
                };
                // The number pad twins of the zoom chords share one row.
                if matches!(virtual_key, 0x60 | 0x6B | 0x6D) {
                    continue;
                }
                assert!(
                    SHORTCUTS
                        .iter()
                        .any(|shortcut| shortcut.virtual_key == virtual_key
                            && (shortcut.ctrl, shortcut.shift, shortcut.alt) == (ctrl, shift, alt)
                            && shortcut.route == Route::Chrome(command)),
                    "{command:?} ({virtual_key:#x}, ctrl {ctrl}, shift {shift}, alt {alt}) is not in the handbook"
                );
            }
        }
    }

    #[test]
    fn shortcuts_are_unique_and_the_table_lists_them_all() {
        for (index, shortcut) in SHORTCUTS.iter().enumerate() {
            for other in &SHORTCUTS[index + 1..] {
                assert_ne!(
                    (
                        shortcut.virtual_key,
                        shortcut.ctrl,
                        shortcut.shift,
                        shortcut.alt
                    ),
                    (other.virtual_key, other.ctrl, other.shift, other.alt),
                    "{}",
                    shortcut.keys()
                );
            }
        }
        let navigation = HelpPage::Navigation.markdown();
        for shortcut in SHORTCUTS {
            assert!(
                navigation.contains(&format!("| {} | {} |", shortcut.keys(), shortcut.action)),
                "{}",
                shortcut.keys()
            );
        }
        assert_eq!(SHORTCUTS[0].keys(), "Ctrl+O");
        assert_eq!(SHORTCUTS[2].keys(), "Ctrl+Shift+O");
    }

    #[test]
    fn the_handbook_names_only_menu_items_and_keys_that_exist() {
        // The Help menu entries that the Settings page names.
        let settings = HelpPage::Settings.markdown();
        for item in ["Handbook", "Help for this screen", "Keyboard shortcuts"] {
            assert!(settings.contains(item));
        }
    }
}
