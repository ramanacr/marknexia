//! Portable shell-chrome decisions ported from the .NET `MainWindow`:
//! sidebar modes and width, the outline, the repository tree, per-tab anchor
//! history, command shortcuts, the diagnostics bar and dialog text. No HWND
//! or COM; the Win32 adapter lives in `window::chrome`.

use std::path::{Path, PathBuf};

use marknexia_core::{
    contracts::DiagnosticSeverity,
    settings::{DEFAULT_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH, MIN_SIDEBAR_WIDTH},
    text::eq_ignore_case,
};
use marknexia_files::repository::{RepositoryTree, RepositoryTreeNode};
use marknexia_navigation::history::{HistoryEntry, NavigationHistory};

use crate::theme::ThemePreference;

/// The sidebar views. `Outline` and `Repository` are the .NET
/// `SidebarModeSelector` tabs (persisted as `SidebarMode` 0 and 1). `Recent`
/// shows the .NET start page's recent files list in the sidebar (decision
/// CHROME-1); it is not persisted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SidebarMode {
    Outline,
    Repository,
    Recent,
}

impl SidebarMode {
    pub const ALL: [Self; 3] = [Self::Outline, Self::Repository, Self::Recent];

    /// .NET `Math.Clamp(SidebarMode, 0, 1)`.
    #[must_use]
    pub fn from_setting(value: i32) -> Self {
        if value >= 1 {
            Self::Repository
        } else {
            Self::Outline
        }
    }

    /// The `SidebarMode` value to save; `None` for the Rust-only view.
    #[must_use]
    pub fn setting_value(self) -> Option<i32> {
        match self {
            Self::Outline => Some(0),
            Self::Repository => Some(1),
            Self::Recent => None,
        }
    }

    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::Outline => 0,
            Self::Repository => 1,
            Self::Recent => 2,
        }
    }

    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// The selector tab text (.NET `TabViewItem.Header`).
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Outline => "Outline",
            Self::Repository => "Repository",
            Self::Recent => "Recent files",
        }
    }

    /// The selector label for a narrow pane: "Recent" for "Recent files"
    /// (the UIA name stays [`Self::label`]).
    #[must_use]
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            mode => mode.label(),
        }
    }

    /// The heading above the list (.NET `DocumentMapHeader` and
    /// `RepositoryHeader`).
    #[must_use]
    pub fn header(self) -> &'static str {
        match self {
            Self::Outline => "Document Map",
            Self::Repository => "Repository",
            Self::Recent => "Recent files",
        }
    }

    /// The list's accessible name (.NET `AutomationProperties.Name`).
    #[must_use]
    pub fn list_name(self) -> &'static str {
        match self {
            Self::Outline => "Document outline",
            Self::Repository => "Repository files",
            Self::Recent => "Recent Markdown files",
        }
    }
}

/// Keyboard steps for the sidebar splitter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SidebarResize {
    Narrower,
    Wider,
    Minimum,
    Maximum,
}

/// DIPs moved by one arrow key on the splitter.
pub const SIDEBAR_RESIZE_STEP: f64 = 16.0;

/// .NET `Math.Clamp(width, MinimumSidebarWidth, MaximumSidebarWidth)`; NaN
/// becomes the default width.
#[must_use]
pub fn clamp_sidebar_width(width: f64) -> f64 {
    if width.is_nan() {
        DEFAULT_SIDEBAR_WIDTH
    } else {
        width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
    }
}

#[must_use]
pub fn resize_sidebar(width: f64, step: SidebarResize) -> f64 {
    clamp_sidebar_width(match step {
        SidebarResize::Narrower => width - SIDEBAR_RESIZE_STEP,
        SidebarResize::Wider => width + SIDEBAR_RESIZE_STEP,
        SidebarResize::Minimum => MIN_SIDEBAR_WIDTH,
        SidebarResize::Maximum => MAX_SIDEBAR_WIDTH,
    })
}

/// The splitter key for a virtual key, if it resizes the sidebar.
#[must_use]
pub fn sidebar_resize_key(virtual_key: u16) -> Option<SidebarResize> {
    match virtual_key {
        0x25 => Some(SidebarResize::Narrower),
        0x27 => Some(SidebarResize::Wider),
        0x24 => Some(SidebarResize::Minimum),
        0x23 => Some(SidebarResize::Maximum),
        _ => None,
    }
}

/// Whole DIPs for layout; the stored width keeps its fraction.
#[must_use]
pub fn sidebar_width_dip(width: f64) -> u32 {
    // The clamp keeps the value in 220..=520, so the cast cannot truncate.
    clamp_sidebar_width(width).round() as u32
}

/// The pane state when the window crosses the 720-DIP breakpoint, from the
/// .NET visual states: `CompactWindow` sets `IsPaneOpen = False`,
/// `WideWindow` sets `IsPaneOpen = True`. Neither is saved. `previous` is
/// `None` before the first layout; a wide first layout keeps the saved
/// `IsSidebarOpen`. Returns the new visibility, or `None` for no change.
#[must_use]
pub fn compact_transition(previous: Option<bool>, compact: bool) -> Option<bool> {
    match (previous, compact) {
        (None | Some(false), true) => Some(false),
        (Some(true), false) => Some(true),
        (None, false) | (Some(true), true) | (Some(false), false) => None,
    }
}

/// One heading of the active document (.NET `OutlineItemViewModel`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutlineEntry {
    pub text: String,
    pub slug: String,
    pub level: u8,
}

impl OutlineEntry {
    /// .NET `Margin = (Level - 1) * 14` on the left.
    #[must_use]
    pub fn indent_dip(&self) -> u32 {
        u32::from(self.level.saturating_sub(1)) * 14
    }
}

/// Commands from the toolbar, the menu bar and the keyboard (.NET
/// `RegisterKeyboardAccelerators` and the `*_Click` handlers). Find and the
/// tab chords stay in `keyboard::route_key`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChromeCommand {
    OpenFile,
    OpenFolder,
    Reload,
    Back,
    Forward,
    CloseTab,
    /// File > Document details (Ctrl+I): statistics and file facts.
    ShowDetails,
    ToggleSidebar,
    ToggleRemoteAssets,
    /// View > Render text diagrams (Rust edition only, TDG-8).
    ToggleTextDiagrams,
    SetTheme(ThemePreference),
    /// Settings > Reading preferences (Rust edition only, RP-7).
    ShowPreferences,
    ShowHelp,
    ShowAbout,
    /// Help > Troubleshooting & diagnostics (.NET `ShowSelfHelp_Click`).
    ShowTroubleshooting,
    /// Help > Software components (SBOM) (.NET `ShowSbom_Click`).
    ShowSbom,
    /// Help > Check for updates (.NET `CheckForUpdates_Click`).
    CheckForUpdates,
    /// View > Interface zoom (Rust edition only): the next larger step.
    ZoomIn,
    /// The next smaller step.
    ZoomOut,
    /// Back to 100 percent.
    ZoomReset,
    /// One of the steps in `marknexia_files::shell_store::ZOOM_STEPS`.
    SetZoom(u32),
    /// File > Library folders > Add folder... (Rust edition only).
    AddLibraryFolder,
    /// Remove the library folder that holds the selected tree row.
    RemoveLibraryFolder,
    MoveLibraryFolderUp,
    MoveLibraryFolderDown,
    /// Scan the unavailable library folders again.
    RetryLibraryFolders,
    /// File > Favorite document (Ctrl+D; Rust edition only, COL-1).
    ToggleFavorite,
    /// File > Bookmark this section (Ctrl+Shift+D; Rust edition only,
    /// COL-3).
    BookmarkSection,
    /// File > Collections (Ctrl+L; Rust edition only, COL-5).
    ShowLibrary,
    /// View > Search documents (Ctrl+Shift+F, Rust edition only, FTS-7):
    /// full-text search across the library folders and open documents.
    SearchDocuments,
    /// View > Side by side (Ctrl+\; Rust edition only, SBS-1).
    ToggleSideBySide,
    /// View > Show this tab in the right pane (Ctrl+Shift+\; SBS-2).
    OpenInRightPane,
    /// Help > Handbook (Rust edition only, HELP-1): the contents page.
    ShowHandbook,
    /// Help > Help for this screen (F1; Rust edition only, HELP-2): the
    /// handbook page for the part of the window that has the focus.
    ShowContextHelp,
}

const VK_LEFT: u16 = 0x25;
const VK_RIGHT: u16 = 0x27;
const VK_D: u16 = 0x44;
const VK_F: u16 = 0x46;
const VK_I: u16 = 0x49;
const VK_L: u16 = 0x4C;
const VK_O: u16 = 0x4F;
const VK_R: u16 = 0x52;
const VK_T: u16 = 0x54;
const VK_F1: u16 = 0x70;
const VK_F5: u16 = 0x74;
const VK_0: u16 = 0x30;
const VK_NUMPAD0: u16 = 0x60;
const VK_ADD: u16 = 0x6B;
const VK_SUBTRACT: u16 = 0x6D;
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_MINUS: u16 = 0xBD;
/// The key left of Enter on most layouts (`\` on US English).
const VK_OEM_5: u16 = 0xDC;

/// The .NET accelerators: Ctrl+O and Ctrl+T open a file, Ctrl+Shift+O opens
/// a folder, F5 and Ctrl+R reload, Alt+Left and Alt+Right go back and
/// forward. Ctrl+W, Ctrl+Tab and Ctrl+Shift+Tab are routed by
/// `keyboard::route_key`. Rust edition only (COL-1): Ctrl+D marks or
/// unmarks a favorite, Ctrl+Shift+D bookmarks the current section and
/// Ctrl+L opens the library, and F1 opens the help for the screen
/// that has the focus (HELP-2).
#[must_use]
pub fn route_chrome_key(
    virtual_key: u16,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> Option<ChromeCommand> {
    match (virtual_key, ctrl, shift, alt) {
        (VK_O, true, false, false) | (VK_T, true, false, false) => Some(ChromeCommand::OpenFile),
        (VK_O, true, true, false) => Some(ChromeCommand::OpenFolder),
        (VK_I, true, false, false) => Some(ChromeCommand::ShowDetails),
        (VK_D, true, false, false) => Some(ChromeCommand::ToggleFavorite),
        (VK_D, true, true, false) => Some(ChromeCommand::BookmarkSection),
        (VK_L, true, false, false) => Some(ChromeCommand::ShowLibrary),
        (VK_F1, false, false, false) => Some(ChromeCommand::ShowContextHelp),
        (VK_F5, false, false, false) | (VK_R, true, false, false) => Some(ChromeCommand::Reload),
        (VK_LEFT, false, false, true) => Some(ChromeCommand::Back),
        (VK_RIGHT, false, false, true) => Some(ChromeCommand::Forward),
        // Interface zoom (Rust edition only): Ctrl+Shift+Plus, Minus and 0,
        // on the main row and on the number pad. Ctrl+Plus and Ctrl+Minus
        // without Shift stay with the document.
        (VK_OEM_PLUS | VK_ADD, true, true, false) => Some(ChromeCommand::ZoomIn),
        (VK_OEM_MINUS | VK_SUBTRACT, true, true, false) => Some(ChromeCommand::ZoomOut),
        (VK_0 | VK_NUMPAD0, true, true, false) => Some(ChromeCommand::ZoomReset),
        // Full-text search (Rust edition only). Ctrl+F without Shift stays
        // the find bar of the document.
        (VK_F, true, true, false) => Some(ChromeCommand::SearchDocuments),
        // Side-by-side reading (Rust edition only, SBS-1, SBS-2).
        (VK_OEM_5, true, false, false) => Some(ChromeCommand::ToggleSideBySide),
        (VK_OEM_5, true, true, false) => Some(ChromeCommand::OpenInRightPane),
        _ => None,
    }
}

/// The message shown by the diagnostics bar (.NET `ShowDiagnostic`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticMessage {
    pub message: String,
    pub severity: DiagnosticSeverity,
}

impl DiagnosticMessage {
    #[must_use]
    pub fn new(message: impl Into<String>, severity: DiagnosticSeverity) -> Self {
        Self {
            message: message.into(),
            severity,
        }
    }

    /// The severity as the WinUI `InfoBarSeverity` names it.
    #[must_use]
    pub fn severity_label(&self) -> &'static str {
        match self.severity {
            DiagnosticSeverity::Info => "Informational",
            DiagnosticSeverity::Warning => "Warning",
            DiagnosticSeverity::Error => "Error",
        }
    }

    /// The accessible name: severity first, then the message, so a screen
    /// reader announces both (the colour and glyph are not announced).
    #[must_use]
    pub fn accessible_name(&self) -> String {
        format!("{}: {}", self.severity_label(), self.message)
    }
}

/// The diagnostics bar: one message at a time, the newest replacing the
/// previous, open until dismissed (.NET `InfoBar.IsOpen`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticsBar {
    current: Option<DiagnosticMessage>,
}

impl DiagnosticsBar {
    pub fn show(&mut self, message: impl Into<String>, severity: DiagnosticSeverity) {
        self.current = Some(DiagnosticMessage::new(message, severity));
    }

    /// The close button. Returns whether the bar was open.
    pub fn dismiss(&mut self) -> bool {
        self.current.take().is_some()
    }

    #[must_use]
    pub fn current(&self) -> Option<&DiagnosticMessage> {
        self.current.as_ref()
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }
}

/// .NET `RemoteAssetsMenuItem_Click` messages.
#[must_use]
pub fn remote_assets_notice(enabled: bool) -> &'static str {
    if enabled {
        "Remote images are enabled for documents rendered from now on."
    } else {
        "Remote images are blocked by default."
    }
}

/// The notice after an interface zoom change (Rust edition only).
#[must_use]
pub fn zoom_notice(percent: u32) -> String {
    format!("Interface zoom is {percent}%.")
}

/// The library notices (Rust edition only). `name` is the folder's last name
/// or its whole path.
#[must_use]
pub fn library_added_notice(name: &str) -> String {
    format!("Added {name} to the library.")
}

#[must_use]
pub fn library_removed_notice(name: &str) -> String {
    format!("Removed {name} from the library. The files stay on disk.")
}

#[must_use]
pub fn library_refused_notice(error: &marknexia_files::shell_store::LibraryError) -> String {
    format!("The folder was not added: {error}.")
}

/// Shown when a library command needs a folder row and none is selected.
pub const LIBRARY_SELECT_NOTICE: &str =
    "Select a folder in the library tree first (Repository view).";

/// Shown when the library cannot start work.
pub const LIBRARY_SCAN_FAILED: &str = "A library folder could not be scanned.";

/// Shown when no library folder is unavailable.
pub const LIBRARY_NOTHING_TO_RETRY: &str = "All library folders are available.";

#[must_use]
pub fn library_unavailable_notice(count: usize) -> String {
    if count == 1 {
        "A library folder is unavailable. Use File > Library folders > Retry unavailable folders to try again."
            .to_owned()
    } else {
        format!(
            "{count} library folders are unavailable. Use File > Library folders > Retry unavailable folders to try again."
        )
    }
}

/// The notice after View > Render text diagrams (Rust edition only, TDG-8).
#[must_use]
pub fn text_diagrams_notice(enabled: bool) -> &'static str {
    if enabled {
        "Text diagrams are drawn for documents rendered from now on."
    } else {
        "Text diagrams are shown as code for documents rendered from now on."
    }
}

pub const HELP_TITLE: &str = "Marknexia help";
pub const ABOUT_TITLE: &str = "About Marknexia";

/// .NET `ShowHelp_Click` text.
#[must_use]
pub fn help_text() -> String {
    [
        "Open a Markdown file or drop a file/folder onto the window. Repository mode shows Markdown files and supported assets; select a heading in the document map to jump to it.",
        "",
        "Keyboard shortcuts",
        "Ctrl+O  Open file",
        "Ctrl+Shift+O  Open repository",
        "Ctrl+T  Open a file picker for a new tab",
        "Ctrl+F  Find",
        "Ctrl+Shift+F  Search documents in the library",
        "Enter / Shift+Enter  Next / previous match",
        "Alt+Left / Alt+Right  Back / forward",
        "Ctrl+Tab / Ctrl+Shift+Tab  Next / previous tab",
        "Ctrl+W  Close tab",
        "Ctrl+I  Document details",
        "Ctrl+D  Add or remove a favorite",
        "Ctrl+Shift+D  Bookmark the current section",
        "Ctrl+L  Collections",
        "Ctrl+\\  Side by side",
        "Ctrl+Shift+\\  Show this tab in the right pane",
        "F5 / Ctrl+R  Reload",
        "Ctrl+Shift+Plus / Ctrl+Shift+Minus / Ctrl+Shift+0  Interface zoom in / out / reset",
        "Esc  Close search",
        "",
        "Links stay inside the repository sandbox when enabled. External links require an explicit handoff to the system browser. Rendering assets are bundled locally.",
    ]
    .join("\n")
}

/// .NET `ShowAbout_Click` text.
#[must_use]
pub fn about_text(version: &str) -> String {
    format!(
        "Marknexia\nRead. Explore. Understand.\nGitHub-style Markdown. Native on Windows.\n\nVersion {version}\nOffline-first rendering \u{2022} Secure local navigation"
    )
}

/// .NET `CopyAnchor_Click`: the clipboard gets only the anchor, `#slug`.
#[must_use]
pub fn anchor_clipboard_text(slug: &str) -> String {
    format!("#{slug}")
}

/// .NET `CopyAnchor_Click` confirmation.
#[must_use]
pub fn anchor_copied_notice(slug: &str) -> String {
    format!("Copied #{slug}")
}

/// Shown when the clipboard could not take the anchor (.NET has no
/// handler; the exception would end the click).
pub const ANCHOR_COPY_FAILED: &str = "The heading anchor could not be copied.";

/// .NET `RevealFile_Click` failure text, followed by the error message.
#[must_use]
pub fn reveal_failed_notice(error: &str) -> String {
    format!("Could not open File Explorer: {error}")
}

/// The path gate for "Reveal in File Explorer": `path` must pass
/// `GatedPath` (no device, pipe, `.`/`..` or stream forms) and lie inside
/// the gated repository root. Without a repository nothing is revealed.
#[must_use]
pub fn reveal_allowed(path: &Path, root: Option<&Path>) -> bool {
    use marknexia_files::path::GatedPath;
    let (Ok(gated), Some(root)) = (GatedPath::new(&path.to_string_lossy()), root) else {
        return false;
    };
    GatedPath::new(&root.to_string_lossy()).is_ok_and(|root| gated.is_within(&root))
}

/// The SBOM dialog lists at most this many components.
pub const SBOM_LIST_LIMIT: usize = 5000;

/// The rows of the SBOM dialog: the first [`SBOM_LIST_LIMIT`] components,
/// then "…and N more" when there are more (the copy keeps everything).
#[must_use]
pub fn sbom_rows(components: &[String]) -> Vec<String> {
    let mut rows: Vec<String> = components.iter().take(SBOM_LIST_LIMIT).cloned().collect();
    if components.len() > SBOM_LIST_LIMIT {
        rows.push(format!(
            "\u{2026}and {} more",
            components.len() - SBOM_LIST_LIMIT
        ));
    }
    rows
}

/// The SPDX inventory that .NET ships beside the executable
/// (`AppContext.BaseDirectory`).
pub const SBOM_FILE_NAME: &str = "marknexia-sbom.spdx.json";
/// Larger inventories are refused instead of read into memory.
pub const SBOM_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const SBOM_TITLE: &str = "Marknexia software components";
pub const SBOM_INTRO: &str = "Software components included in this build. Copy the SPDX inventory for dependency and checksum details.";
pub const SBOM_LIST_NAME: &str = "Software components and versions";
pub const SBOM_COPY_BUTTON: &str = "Copy SBOM";
pub const SBOM_MISSING: &str =
    "The software components inventory is missing. Reinstall Marknexia from its release package.";
pub const SBOM_FAILED: &str =
    "The software components inventory could not be opened or copied. Try reopening Marknexia.";
pub const SBOM_COPIED: &str = "Software components inventory copied.";

/// The SBOM could not be read as an SPDX document with a package list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SbomError;

/// .NET `ShowSbom_Click`: `"{name}  {versionInfo}"` for each package,
/// ordered ordinal case-insensitively. A package without `versionInfo`
/// (optional in SPDX) shows its name only; .NET would fail on it.
///
/// # Errors
///
/// The text is not JSON, or has no `packages` array of objects with a
/// string `name`.
pub fn sbom_components(json: &str) -> Result<Vec<String>, SbomError> {
    let document: serde_json::Value = serde_json::from_str(json).map_err(|_| SbomError)?;
    let packages = document
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .ok_or(SbomError)?;
    let mut components = packages
        .iter()
        .map(|package| {
            let name = package
                .get("name")
                .and_then(serde_json::Value::as_str)
                .ok_or(SbomError)?;
            Ok(
                match package
                    .get("versionInfo")
                    .and_then(serde_json::Value::as_str)
                {
                    Some(version) => format!("{name}  {version}"),
                    None => name.to_owned(),
                },
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    components.sort_by(|left, right| {
        left.chars()
            .map(marknexia_core::text::fold_char)
            .cmp(right.chars().map(marknexia_core::text::fold_char))
    });
    Ok(components)
}

pub const TROUBLESHOOTING_TITLE: &str = "Marknexia troubleshooting";
pub const TROUBLESHOOTING_HEADING: &str = "Common fixes";
pub const TROUBLESHOOTING_TEXT: &str = "If a document looks stale, press F5. If an image is unavailable, confirm its path is relative to the Markdown file and that the file is inside the opened workspace. Remote images are blocked unless enabled in Settings. For startup or rendering problems, reopen the file and use the diagnostics copy below when reporting the issue.";
pub const TROUBLESHOOTING_DATA_TEXT: &str = "Local data and WebView2 cache are kept under the Marknexia folder. Closing Marknexia before moving or deleting that cache is recommended.";
pub const COPY_DIAGNOSTICS_BUTTON: &str = "Copy diagnostics";
pub const OPEN_DATA_FOLDER_BUTTON: &str = "Open data folder";
pub const DIAGNOSTICS_COPIED: &str = "Diagnostics copied.";
pub const TROUBLESHOOTING_FAILED: &str =
    "Troubleshooting information could not be opened. Try reopening Marknexia.";

/// The facts in the .NET troubleshooting copy (`ShowSelfHelp_Click`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticsFacts {
    pub version: String,
    /// .NET `Environment.OSVersion.VersionString`.
    pub os: String,
    /// .NET `RuntimeInformation.ProcessArchitecture`.
    pub architecture: String,
    /// .NET `AppContext.BaseDirectory` (with a trailing separator).
    pub app_path: String,
    pub local_data: String,
    pub webview_data: String,
    pub sbom_present: bool,
    pub remote_images: bool,
}

/// .NET formats `bool` as `True` or `False`.
fn dotnet_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// The text "Copy diagnostics" puts on the clipboard, line for line as .NET.
#[must_use]
pub fn diagnostics_report(facts: &DiagnosticsFacts) -> String {
    [
        "Marknexia diagnostics".to_owned(),
        format!("Version: {}", facts.version),
        format!("OS: {}", facts.os),
        format!("Architecture: {}", facts.architecture),
        format!("App path: {}", facts.app_path),
        format!("Local data: {}", facts.local_data),
        format!("WebView2 data: {}", facts.webview_data),
        format!("SBOM present: {}", dotnet_bool(facts.sbom_present)),
        format!(
            "Remote images enabled: {}",
            dotnet_bool(facts.remote_images)
        ),
    ]
    .join("\r\n")
}

/// .NET `Architecture` names for a Rust `std::env::consts::ARCH` value.
#[must_use]
pub fn dotnet_architecture(arch: &str) -> &str {
    match arch {
        "x86_64" => "X64",
        "aarch64" => "Arm64",
        "x86" => "X86",
        "arm" => "Arm",
        other => other,
    }
}

/// Ordinal case-insensitive path equality, as .NET compares open tabs.
#[must_use]
pub fn same_document_path(left: &Path, right: &Path) -> bool {
    eq_ignore_case(&left.to_string_lossy(), &right.to_string_lossy())
}

/// .NET `string.Equals(a, b, OrdinalIgnoreCase)` for optional fragments.
fn same_fragment(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => eq_ignore_case(left, right),
        _ => false,
    }
}

/// One tab's document location and back/forward history (.NET
/// `DocumentTabState.FilePath`, `CurrentFragment` and `History`).
#[derive(Clone, Debug)]
pub struct TabLocation {
    path: PathBuf,
    fragment: Option<String>,
    /// The document's last reported vertical scroll offset (CSS pixels).
    /// History entries keep it, so back and forward restore it (LNK-3).
    scroll_top: u32,
    history: NavigationHistory,
}

impl TabLocation {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            fragment: None,
            scroll_top: 0,
            history: NavigationHistory::new(),
        }
    }

    /// A new location that opens at `fragment` (a search result's heading,
    /// FTS-8) without a history entry for the top of the document.
    #[must_use]
    pub fn with_fragment(mut self, fragment: Option<&str>) -> Self {
        self.fragment = fragment.map(str::to_owned);
        self
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }

    #[must_use]
    pub fn can_go_back(&self) -> bool {
        self.history.can_go_back()
    }

    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        self.history.can_go_forward()
    }

    /// The last reported scroll offset of the shown document.
    #[must_use]
    pub fn scroll_top(&self) -> u32 {
        self.scroll_top
    }

    /// The page reported a new scroll offset.
    pub fn set_scroll_top(&mut self, top: u32) {
        self.scroll_top = top;
    }

    fn entry(&self) -> HistoryEntry {
        HistoryEntry::new(
            &self.path.to_string_lossy(),
            self.fragment.as_deref(),
            self.scroll_top,
        )
    }

    /// A followed link replaces the tab's document (.NET
    /// `ReplaceActiveDocumentAsync`): the current location, with its scroll
    /// offset, is pushed (which clears forward), and `path` at `fragment`
    /// becomes current, at the top.
    pub fn navigate_document(&mut self, path: PathBuf, fragment: Option<&str>) {
        let previous = self.entry();
        self.history.push(previous);
        self.path = path;
        self.fragment = fragment.map(str::to_owned);
        self.scroll_top = 0;
    }

    /// Applies a history entry as the current location.
    fn show(&mut self, entry: &HistoryEntry) {
        self.path = PathBuf::from(&entry.document_path);
        self.fragment.clone_from(&entry.fragment);
        self.scroll_top = history_offset(entry.scroll_top);
    }

    /// An outline jump in the open document. Returns whether the location
    /// changed; only then is the previous location pushed (.NET
    /// `locationChanged && recordHistory`).
    pub fn navigate_to_anchor(&mut self, slug: &str) -> bool {
        self.navigate_to(Some(slug))
    }

    /// A location in the open document: an anchor, or the top (`None`,
    /// .NET `scrollToTop`). Returns whether the location changed.
    pub fn navigate_to(&mut self, fragment: Option<&str>) -> bool {
        if same_fragment(self.fragment.as_deref(), fragment) {
            return false;
        }
        let previous = self.entry();
        self.history.push(previous);
        self.fragment = fragment.map(str::to_owned);
        true
    }

    /// Back: the entry to show, now current. `None` when there is no
    /// history.
    pub fn go_back(&mut self) -> Option<HistoryEntry> {
        let current = self.entry();
        let previous = self.history.go_back(current)?;
        self.show(&previous);
        Some(previous)
    }

    /// Forward: the entry to show, now current.
    pub fn go_forward(&mut self) -> Option<HistoryEntry> {
        let current = self.entry();
        let next = self.history.go_forward(current)?;
        self.show(&next);
        Some(next)
    }
}

/// A history entry's scroll offset as whole CSS pixels.
#[must_use]
pub fn history_offset(scroll_top: f64) -> u32 {
    if scroll_top.is_finite() && scroll_top > 0.0 {
        scroll_top.min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// One node of the flattened repository tree. Children are indices into
/// [`TreeArena::nodes`], so the tree view can fill folders on expansion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode {
    pub name: String,
    pub path: PathBuf,
    pub is_folder: bool,
    pub children: Vec<usize>,
}

/// The repository tree flattened iteratively (deep trees never recurse).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeArena {
    nodes: Vec<TreeNode>,
    incomplete: bool,
    /// Library mode: node 0 is a hidden container and these are the arena
    /// indices of the library folders' nodes, in list order. Empty for a
    /// single-repository tree.
    library_roots: Vec<usize>,
}

/// What the combined library tree knows about one library folder.
#[derive(Clone, Copy, Debug)]
pub enum LibraryRootState<'a> {
    /// The scan has not finished.
    Scanning,
    /// The folder is missing, is not a folder, is not supported or could not
    /// be read.
    Unavailable,
    Ready(&'a TreeArena),
}

/// One library folder for [`TreeArena::from_library`].
#[derive(Clone, Copy, Debug)]
pub struct LibraryRootView<'a> {
    pub path: &'a Path,
    pub state: LibraryRootState<'a>,
}

/// The name of the hidden container node of a library tree.
const LIBRARY_CONTAINER_NAME: &str = "Library";

/// The last name of `path`; the whole text for a drive or share root.
#[must_use]
pub fn root_folder_name(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
    let share_root = text.starts_with(r"\\")
        && trimmed
            .split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .count()
            <= 2;
    if name.is_empty() || name.ends_with(':') || share_root {
        text.into_owned()
    } else {
        name.to_owned()
    }
}

impl TreeArena {
    #[must_use]
    pub fn from_tree(tree: RepositoryTree) -> Self {
        let incomplete = tree.limits_hit.any();
        let mut nodes = Vec::new();
        // (node, parent index)
        let mut stack: Vec<(RepositoryTreeNode, Option<usize>)> = vec![(tree.root, None)];
        while let Some((mut node, parent)) = stack.pop() {
            let index = nodes.len();
            let children = std::mem::take(&mut node.children);
            let name = if node.display_name.is_empty() {
                node.full_path.to_string_lossy().into_owned()
            } else {
                node.display_name
            };
            nodes.push(TreeNode {
                name,
                path: node.full_path,
                is_folder: node.is_folder,
                children: Vec::with_capacity(children.len()),
            });
            if let Some(parent) = parent {
                nodes[parent].children.push(index);
            }
            // Reverse so children are visited, and numbered, in order.
            stack.extend(children.into_iter().rev().map(|child| (child, Some(index))));
        }
        Self {
            nodes,
            incomplete,
            library_roots: Vec::new(),
        }
    }

    /// The combined tree of several library folders. Node 0 is a hidden
    /// container whose children are the folders' nodes, in list order. A
    /// folder that is still scanning or unavailable is a folder node without
    /// children and with the state in its name. A name shared by two folders
    /// shows the whole path instead, so the rows stay apart.
    #[must_use]
    pub fn from_library(roots: &[LibraryRootView<'_>]) -> Self {
        let mut nodes = vec![TreeNode {
            name: LIBRARY_CONTAINER_NAME.to_owned(),
            path: PathBuf::new(),
            is_folder: true,
            children: Vec::new(),
        }];
        let names: Vec<String> = roots
            .iter()
            .map(|root| root_folder_name(root.path))
            .collect();
        let mut library_roots = Vec::with_capacity(roots.len());
        let mut incomplete = false;
        for (position, root) in roots.iter().enumerate() {
            let shared = names
                .iter()
                .enumerate()
                .any(|(other, name)| other != position && eq_ignore_case(name, &names[position]));
            let label = if shared {
                root.path.to_string_lossy().into_owned()
            } else {
                names[position].clone()
            };
            let start = nodes.len();
            library_roots.push(start);
            nodes[0].children.push(start);
            match root.state {
                LibraryRootState::Ready(arena) if arena.root().is_some() => {
                    incomplete |= arena.incomplete;
                    nodes.extend(arena.nodes.iter().enumerate().map(|(index, node)| {
                        let mut node = node.clone();
                        for child in &mut node.children {
                            *child += start;
                        }
                        if index == 0 {
                            node.name.clone_from(&label);
                            node.path = root.path.to_path_buf();
                        }
                        node
                    }));
                }
                state => {
                    let suffix = match state {
                        LibraryRootState::Scanning => "scanning\u{2026}",
                        _ => "unavailable",
                    };
                    nodes.push(TreeNode {
                        name: format!("{label} ({suffix})"),
                        path: root.path.to_path_buf(),
                        is_folder: true,
                        children: Vec::new(),
                    });
                }
            }
        }
        Self {
            nodes,
            incomplete,
            library_roots,
        }
    }

    /// True for the combined tree of [`Self::from_library`].
    #[must_use]
    pub fn is_library(&self) -> bool {
        !self.library_roots.is_empty()
    }

    /// The arena indices of the library folders' nodes, in list order.
    #[must_use]
    pub fn library_roots(&self) -> &[usize] {
        &self.library_roots
    }

    /// The position in the library list of the folder whose subtree holds the
    /// arena node `index`.
    #[must_use]
    pub fn library_position_of(&self, index: usize) -> Option<usize> {
        if index == 0 || index >= self.nodes.len() {
            return None;
        }
        self.library_roots
            .partition_point(|start| *start <= index)
            .checked_sub(1)
    }

    /// Like [`Self::folder_chain`] for a library tree: the chain starts at
    /// the node of the library folder `root`.
    #[must_use]
    pub fn library_folder_chain(&self, root: &Path, components: &[String]) -> Option<Vec<usize>> {
        let start = self.library_roots.iter().copied().find(|index| {
            self.node(*index).is_some_and(|node| {
                marknexia_files::shell_store::same_root(
                    &node.path.to_string_lossy(),
                    &root.to_string_lossy(),
                )
            })
        })?;
        let mut chain = vec![start];
        for component in components {
            let wanted = component.to_lowercase();
            let current = self.node(*chain.last()?)?;
            let next = current.children.iter().copied().find(|child| {
                self.node(*child)
                    .is_some_and(|node| node.is_folder && node.name.to_lowercase() == wanted)
            })?;
            chain.push(next);
        }
        Some(chain)
    }

    #[must_use]
    pub fn nodes(&self) -> &[TreeNode] {
        &self.nodes
    }

    #[must_use]
    pub fn node(&self, index: usize) -> Option<&TreeNode> {
        self.nodes.get(index)
    }

    /// The root (index 0), if the tree has one.
    #[must_use]
    pub fn root(&self) -> Option<&TreeNode> {
        self.nodes.first()
    }

    /// Scan limits shortened the tree, so it may be incomplete.
    #[must_use]
    pub fn incomplete(&self) -> bool {
        self.incomplete
    }

    /// The arena indices from the root down to the folder named by
    /// `components` (names below the root; none for the root itself). Names
    /// match ignoring case, as Windows file names do. `None` when the tree
    /// has no such folder, for example because a scan limit cut it off.
    #[must_use]
    pub fn folder_chain(&self, components: &[String]) -> Option<Vec<usize>> {
        self.root()?;
        let mut chain = vec![0];
        for component in components {
            let wanted = component.to_lowercase();
            let current = self.node(*chain.last()?)?;
            let next = current.children.iter().copied().find(|child| {
                self.node(*child)
                    .is_some_and(|node| node.is_folder && node.name.to_lowercase() == wanted)
            })?;
            chain.push(next);
        }
        Some(chain)
    }
}

/// The repository header text, marked when the tree may be incomplete.
#[must_use]
pub fn repository_header(incomplete: bool) -> &'static str {
    if incomplete {
        "Repository (incomplete)"
    } else {
        "Repository"
    }
}

/// The header above the combined library tree.
#[must_use]
pub fn library_header(incomplete: bool) -> &'static str {
    if incomplete {
        "Library (incomplete)"
    } else {
        "Library"
    }
}

/// The diagnostics text for a tree shortened by scan limits.
pub const REPOSITORY_INCOMPLETE_NOTICE: &str =
    "The repository tree is incomplete: the folder is larger than the scan limits.";

// ---------------------------------------------------------------------------
// Link navigation (.NET `HandleLinkClick`). Decision record:
// `compat/decisions/link-navigation.md`.
// ---------------------------------------------------------------------------

/// .NET `HandleLinkClick` fallbacks when the resolver gives no diagnostic.
pub const BROKEN_LINK_NOTICE: &str = "Broken link or missing target file.";
pub const BLOCKED_LINK_NOTICE: &str = "Blocked unsafe link destination.";

/// What the shell does for a resolved link (.NET `HandleLinkClick`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkAction {
    /// `SameDocumentAnchor`: scroll the open document to the anchor and
    /// record the previous location.
    ScrollToAnchor(String),
    /// `CrossDocument` and `CrossDocumentWithAnchor`: show `path` in the
    /// same tab (.NET `reuseActiveTab: true`), then scroll to `fragment`.
    OpenDocument {
        path: PathBuf,
        fragment: Option<String>,
    },
    /// `ExternalBrowser` with an `http`, `https` or `mailto` URI: hand it to
    /// the system (`ShellExecuteExW`, .NET `Launcher.LaunchUriAsync`).
    OpenExternal(String),
    /// `BrokenTarget` (warning) and `BlockedOrInvalid` (error).
    Diagnostic(DiagnosticMessage),
    /// An anchor-only link without an anchor (`#`): nothing happens.
    Nothing,
}

/// The schemes handed to the system. .NET also launches `ftp:` and `tel:`
/// (LNK-5).
#[must_use]
pub fn external_scheme_allowed(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// The resolver's target without its `#fragment`, as a Windows path.
#[must_use]
pub fn link_target_path(target_document: &str, fragment: Option<&str>) -> PathBuf {
    let path = match fragment {
        Some(fragment) => target_document
            .strip_suffix(fragment)
            .and_then(|rest| rest.strip_suffix('#'))
            .unwrap_or(target_document),
        None => target_document,
    };
    PathBuf::from(path.replace('/', "\\"))
}

/// The shell action for a resolver outcome, as .NET `HandleLinkClick`
/// switches on `NavigationIntent.Kind`.
#[must_use]
pub fn link_action(intent: &marknexia_navigation::NavigationOutcome) -> LinkAction {
    let fragment = intent
        .fragment
        .clone()
        .filter(|fragment| !fragment.is_empty());
    match intent.kind.as_str() {
        "SameDocumentAnchor" => fragment.map_or(LinkAction::Nothing, LinkAction::ScrollToAnchor),
        "CrossDocument" | "CrossDocumentWithAnchor" => match intent.target_document.as_deref() {
            Some(target) => LinkAction::OpenDocument {
                path: link_target_path(target, intent.fragment.as_deref()),
                fragment,
            },
            None => LinkAction::Nothing,
        },
        "ExternalBrowser" => match intent.external_uri.as_deref() {
            Some(uri) if external_scheme_allowed(uri) => LinkAction::OpenExternal(uri.to_owned()),
            Some(_) => LinkAction::Diagnostic(DiagnosticMessage::new(
                BLOCKED_LINK_NOTICE,
                DiagnosticSeverity::Error,
            )),
            None => LinkAction::Nothing,
        },
        "BrokenTarget" => LinkAction::Diagnostic(DiagnosticMessage::new(
            intent.diagnostic.as_deref().unwrap_or(BROKEN_LINK_NOTICE),
            DiagnosticSeverity::Warning,
        )),
        _ => LinkAction::Diagnostic(DiagnosticMessage::new(
            intent.diagnostic.as_deref().unwrap_or(BLOCKED_LINK_NOTICE),
            DiagnosticSeverity::Error,
        )),
    }
}

/// The status-bar text while a link is hovered or focused, as a browser
/// shows the target URL: the resolved document (relative to the repository
/// when inside it) with its anchor, the external URI, or why the link is
/// blocked. Lexical only: no file is probed, so it runs on the UI thread.
#[must_use]
pub fn link_status_text(
    href: &str,
    current_file: &Path,
    repository_root: Option<&Path>,
    allow_external_links: bool,
    enforce_repository_sandbox: bool,
) -> String {
    let context = marknexia_navigation::ResolutionContext {
        current_file: current_file.to_string_lossy().into_owned(),
        repository_root: repository_root.map(|root| root.to_string_lossy().into_owned()),
        allow_external_links,
        enforce_repository_sandbox,
    };
    let intent =
        marknexia_navigation::resolve(Some(href), &context, &marknexia_navigation::AssumeExists)
            .intent;
    let anchor = |fragment: Option<&str>| fragment.map_or(String::new(), |f| format!("#{f}"));
    match link_action(&intent) {
        LinkAction::ScrollToAnchor(fragment) => {
            format!("{}#{fragment}", crate::documents::tab_title(current_file))
        }
        LinkAction::OpenDocument { path, fragment } => {
            let shown = repository_root
                .and_then(|root| relative_to(&path, root))
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            format!("{shown}{}", anchor(fragment.as_deref()))
        }
        LinkAction::OpenExternal(uri) => uri,
        LinkAction::Diagnostic(message) => message.message,
        LinkAction::Nothing => String::new(),
    }
}

/// `path` relative to `root` with `/` separators, when inside it (ASCII
/// case-insensitive, like the sandbox).
fn relative_to(path: &Path, root: &Path) -> Option<String> {
    let path = path.to_string_lossy().replace('/', "\\");
    let root = root.to_string_lossy().replace('/', "\\");
    let root = root.trim_end_matches('\\');
    let head = path.get(..root.len())?;
    let rest = path.get(root.len()..)?.strip_prefix('\\')?;
    head.eq_ignore_ascii_case(root)
        .then(|| rest.replace('\\', "/"))
        .filter(|rest| !rest.is_empty())
}

/// The link a navigation that bypassed the link adapter asked for, from its
/// absolute URI (LNK-7). `base_uri` is the page's `<base href>`: the
/// virtual origin's root followed by the document's folder below its asset
/// root (`{origin}/` or `{origin}/docs/sub/`; an origin alone means the
/// root). A URI on the document's origin is turned back into a link
/// relative to the current document's folder (the base itself, with or
/// without a fragment, is the current document); any other URI is followed
/// as it is (external links).
#[must_use]
pub fn fallback_link_href(base_uri: &str, uri: &str) -> String {
    let origin_end = base_uri
        .find("://")
        .map(|scheme| scheme + 3)
        .and_then(|after| base_uri[after..].find('/').map(|path| after + path))
        .unwrap_or(base_uri.len());
    let (origin, base_path) = base_uri.split_at(origin_end);
    let Some(rest) = uri
        .strip_prefix(origin)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return uri.to_owned();
    };
    let directory: Vec<&str> = base_path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let (path, suffix) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    let target: Vec<&str> = path.split('/').collect();
    let (folders, file) = target.split_at(target.len() - 1);
    let file = file.first().copied().unwrap_or_default();
    let common = directory
        .iter()
        .zip(folders)
        .take_while(|(base, target)| base == target)
        .count();
    if common == directory.len()
        && folders.len() == common
        && file.is_empty()
        && !suffix.starts_with('?')
    {
        return if suffix.is_empty() {
            "#".to_owned()
        } else {
            suffix.to_owned()
        };
    }
    let mut href = "../".repeat(directory.len() - common);
    if href.is_empty() {
        href.push_str("./");
    }
    for folder in &folders[common..] {
        href.push_str(folder);
        href.push('/');
    }
    href.push_str(file);
    href.push_str(suffix);
    href
}
