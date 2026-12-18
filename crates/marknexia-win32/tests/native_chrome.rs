#![cfg(windows)]

//! Native gates for the shell chrome (Phase 2 tasks 1, 2 and 6): toolbar,
//! menu bar, sidebar views, repository tree, settings persistence and the
//! diagnostics bar, through the platform UIA proxies of the native controls.
//!
//! Ignored by default: they need `MARKNEXIA_SHELL_EXE` and an unlocked
//! interactive desktop. Every launch uses an isolated settings file and
//! WebView2 profile (`support/shell.rs`). Keys are sent only through
//! `send_chord_to`, which re-checks the foreground owner first.

use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use marknexia_core::settings::parse_settings;
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement,
                IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
                IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, TreeScope_Children,
                TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
                UIA_CONTROLTYPE_ID, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
                UIA_EditControlTypeId, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
                UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_MenuBarControlTypeId,
                UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TabControlTypeId,
                UIA_TabItemControlTypeId, UIA_TreeControlTypeId, UIA_TreeItemControlTypeId,
                UIA_ValuePatternId,
            },
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{VK_LEFT, VK_MENU, VK_RETURN},
        },
    },
    core::{BSTR, Interface},
};

#[path = "support/shell.rs"]
mod shell_support;

use shell_support::{
    ShellProcess, activate_attempt, find_shell_window, foreground_owner, send_chord_to,
};

const TIMEOUT: Duration = Duration::from_secs(20);
const TARGET_DIP: f64 = 44.0;
/// Sidebar list rows and the heading row (owner decision D-3, UI-20).
const ROW_DIP: f64 = 36.0;

struct Apartment;

impl Apartment {
    fn enter() -> Self {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .expect("UIA STA");
        Self
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test-fixtures/markdown/gfm")
        .join(name)
}

/// A fresh, empty temporary folder, removed on drop.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "marknexia-chrome-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create temporary folder");
        Self(std::path::absolute(path).expect("absolute temporary folder"))
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn json_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

struct Launched {
    // Drop order: UIA objects, then the apartment, then the process.
    root: IUIAutomationElement,
    automation: IUIAutomation,
    _apartment: Apartment,
    hwnd: HWND,
    shell: ShellProcess,
}

fn launch(args: &[&std::ffi::OsStr], settings: Option<&[u8]>) -> Launched {
    launch_with_shell_file(args, settings, None)
}

/// Like [`launch`], with the Rust-only shell file (library folders and
/// interface zoom) written first.
fn launch_with_shell_file(
    args: &[&std::ffi::OsStr],
    settings: Option<&[u8]>,
    shell_file: Option<&[u8]>,
) -> Launched {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let shell = match shell_file {
        Some(shell_file) => {
            ShellProcess::launch_with_shell_file(&executable, args, settings, shell_file)
        }
        None => ShellProcess::launch_with_settings(&executable, args, settings),
    };
    let hwnd = wait_for("the launched shell HWND", || find_shell_window(shell.id()));
    let apartment = Apartment::enter();
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("CUIAutomation");
    let root = shell_support::element_from_handle(&automation, hwnd);
    Launched {
        root,
        automation,
        _apartment: apartment,
        hwnd,
        shell,
    }
}

fn name(element: &IUIAutomationElement) -> String {
    unsafe { element.CurrentName() }
        .map(|name| name.to_string())
        .unwrap_or_default()
}

impl Launched {
    fn find_all(
        &self,
        scope_root: &IUIAutomationElement,
        kind: UIA_CONTROLTYPE_ID,
        children_only: bool,
    ) -> Vec<IUIAutomationElement> {
        let Ok(condition) = (unsafe {
            self.automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
        }) else {
            return Vec::new();
        };
        let scope = if children_only {
            TreeScope_Children
        } else {
            TreeScope_Descendants
        };
        let Ok(found) = (unsafe { scope_root.FindAll(scope, &condition) }) else {
            return Vec::new();
        };
        (0..unsafe { found.Length() }.unwrap_or(0))
            .filter_map(|index| unsafe { found.GetElement(index) }.ok())
            .collect()
    }

    /// The first element of `kind` named `wanted` anywhere in the shell.
    fn find(&self, kind: UIA_CONTROLTYPE_ID, wanted: &str) -> Option<IUIAutomationElement> {
        let Ok(by_name) = (unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(wanted)))
        }) else {
            return None;
        };
        let Ok(by_kind) = (unsafe {
            self.automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
        }) else {
            return None;
        };
        let condition = unsafe { self.automation.CreateAndCondition(&by_name, &by_kind) }.ok()?;
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    /// The element whose AutomationId is `id` (a Win32 control's ID).
    fn find_id(&self, id: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
        }
        .ok()?;
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    /// Waits for the control with AutomationId `id`, then asserts its
    /// control type and accessible name.
    fn wait_id(&self, id: &str, kind: UIA_CONTROLTYPE_ID, wanted: &str) -> IUIAutomationElement {
        let element = self.until(&format!("AutomationId {id} ({wanted:?})"), || {
            self.find_id(id)
                .filter(|element| unsafe { element.CurrentControlType() }.is_ok_and(|k| k == kind))
                .filter(|element| name(element) == wanted)
        });
        assert_eq!(
            name(&element),
            wanted,
            "accessible name of AutomationId {id}"
        );
        element
    }

    /// `wait_for` that prints the shell's UIA subtree when it times out.
    fn until<T>(&self, what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(value) = probe() {
                return value;
            }
            if Instant::now() >= deadline {
                eprintln!("UIA subtree of the shell window (depth <= 4):");
                self.dump(&self.root, 0);
                panic!("timed out waiting for {what}");
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn dump(&self, element: &IUIAutomationElement, depth: usize) {
        let kind = unsafe { element.CurrentControlType() }.map_or(0, |kind| kind.0);
        let id = unsafe { element.CurrentAutomationId() }
            .map(|id| id.to_string())
            .unwrap_or_default();
        let offscreen = unsafe { element.CurrentIsOffscreen() }.is_ok_and(|o| o.as_bool());
        eprintln!(
            "{:indent$}- {:?} type={kind} id={id:?}{}",
            "",
            name(element),
            if offscreen { " offscreen" } else { "" },
            indent = depth * 2
        );
        if depth >= 4 {
            return;
        }
        let Ok(walker) = (unsafe { self.automation.RawViewWalker() }) else {
            return;
        };
        let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
        while let Some(current) = child {
            self.dump(&current, depth + 1);
            child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
        }
    }

    fn minimum_pixels(&self) -> f64 {
        TARGET_DIP * f64::from(unsafe { GetDpiForWindow(self.hwnd) }) / 96.0
    }

    /// Dialog push buttons: 36 DIPs (owner decision D-3, UI-50; 44 before
    /// the UI revamp P7), less a pixel of rounding.
    fn dialog_minimum_pixels(&self) -> f64 {
        ROW_DIP * f64::from(unsafe { GetDpiForWindow(self.hwnd) }) / 96.0 - 1.0
    }

    fn activate(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut attempt = 0;
        while foreground_owner() != self.shell.id() && Instant::now() < deadline {
            activate_attempt(self.hwnd, attempt);
            attempt += 1;
            thread::sleep(Duration::from_millis(200));
        }
        foreground_owner() == self.shell.id()
    }
}

fn is_enabled(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsEnabled() }.is_ok_and(|enabled| enabled.as_bool())
}

fn is_onscreen(element: &IUIAutomationElement) -> bool {
    unsafe { element.CurrentIsOffscreen() }.is_ok_and(|offscreen| !offscreen.as_bool())
}

fn invoke(element: &IUIAutomationElement) {
    let pattern: IUIAutomationInvokePattern =
        unsafe { element.GetCurrentPattern(UIA_InvokePatternId) }
            .expect("Invoke pattern")
            .cast()
            .expect("Invoke interface");
    unsafe { pattern.Invoke() }.expect("Invoke");
}

fn assert_target(element: &IUIAutomationElement, minimum: f64, check_width: bool) {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    let width = f64::from(rect.right - rect.left);
    let height = f64::from(rect.bottom - rect.top);
    eprintln!("{:?}: {width} x {height} px", name(element));
    assert!(
        height >= minimum,
        "{:?} is {height} px high; minimum {minimum}",
        name(element)
    );
    if check_width {
        assert!(
            width >= minimum,
            "{:?} is {width} px wide; minimum {minimum}",
            name(element)
        );
    }
}

/// A sidebar list row (D-3, UI-20): at least the 36-DIP row target high,
/// and one row (not more than 36 DIPs and a pixel of rounding).
fn assert_row(element: &IUIAutomationElement, shell: &Launched) {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    let height = f64::from(rect.bottom - rect.top);
    let row = shell.dip_px(ROW_DIP);
    eprintln!("{:?}: {height} px high; row {row} px", name(element));
    assert!(
        (height - row).abs() <= 1.0,
        "{:?} is {height} px high; a 36-DIP row is {row} px",
        name(element)
    );
}

/// A sidebar heading-row button (spec 5.5, D-3, UI-21): the 44-DIP target
/// wide and the 36-DIP heading row high.
fn assert_row_button(element: &IUIAutomationElement, shell: &Launched) {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    let width = f64::from(rect.right - rect.left);
    let height = f64::from(rect.bottom - rect.top);
    eprintln!("{:?}: {width} x {height} px", name(element));
    assert!(
        width >= shell.minimum_pixels(),
        "{:?} is {width} px wide; minimum {}",
        name(element),
        shell.minimum_pixels()
    );
    assert!(
        height >= shell.dip_px(ROW_DIP) - 1.0,
        "{:?} is {height} px high; the 36-DIP row is {} px",
        name(element),
        shell.dip_px(ROW_DIP)
    );
}

fn read_settings(shell: &ShellProcess) -> Option<marknexia_core::settings::AppSettings> {
    let bytes = std::fs::read(shell.settings_path()).ok()?;
    parse_settings(&bytes).ok().map(|parsed| parsed.settings)
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn chrome_controls_are_native_named_and_meet_the_44_dip_target() {
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let minimum = shell.minimum_pixels();

    for (id, button) in [
        ("2001", "Toggle sidebar"),
        ("2002", "Back"),
        ("2003", "Forward"),
        ("2004", "Reload document"),
        ("2005", "Open repository folder"),
        ("2008", "Find in document"),
    ] {
        let element = shell.wait_id(id, UIA_ButtonControlTypeId, button);
        assert_target(&element, minimum, true);
    }
    let theme = shell.wait_id("2007", UIA_ComboBoxControlTypeId, "Theme");
    assert_target(&theme, minimum, true);

    let selector = shell.wait_id("1003", UIA_TabControlTypeId, "Sidebar view");
    let views: Vec<String> = shell
        .find_all(&selector, UIA_TabItemControlTypeId, true)
        .iter()
        .map(name)
        .collect();
    assert_eq!(views, ["Outline", "Repository", "Recent files"]);
    for item in shell.find_all(&selector, UIA_TabItemControlTypeId, true) {
        assert_target(&item, minimum, false);
    }

    // The outline comes from the rendered document's headings.
    let outline = shell.wait_id("2011", UIA_ListControlTypeId, "Document outline");
    let heading = shell.until("the outline's first heading", || {
        shell
            .find_all(&outline, UIA_ListItemControlTypeId, true)
            .into_iter()
            .find(|item| name(item) == "GFM Full Features Test")
    });
    // Outline rows are 36 DIPs (D-3, UI-20; were 44): the row meets the
    // list-row target and is not taller than one row.
    assert_row(&heading, &shell);
    // A newly opened document has no history yet; it can be reloaded.
    assert!(!is_enabled(&shell.wait_id(
        "2002",
        UIA_ButtonControlTypeId,
        "Back"
    )));
    assert!(is_enabled(&shell.wait_id(
        "2004",
        UIA_ButtonControlTypeId,
        "Reload document"
    )));

    let menus: Vec<String> = shell
        .find_all(&shell.root, UIA_MenuBarControlTypeId, false)
        .iter()
        .flat_map(|bar| {
            shell
                .find_all(
                    bar,
                    windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
                    true,
                )
                .into_iter()
                .map(|item| name(&item))
                .collect::<Vec<_>>()
        })
        .collect();
    for menu in ["File", "View", "Settings", "Help"] {
        assert!(
            menus.iter().any(|item| item == menu),
            "menu {menu} in {menus:?}"
        );
    }
    // The opened file joined the recent files in the isolated settings.
    let settings = shell.until("the recent file to be saved", || {
        read_settings(&shell.shell).filter(|settings| !settings.recent_files.is_empty())
    });
    assert!(settings.recent_files[0].ends_with("features.md"));
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn toggling_the_sidebar_hides_it_and_persists_the_setting() {
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let outline = shell.wait_id("2011", UIA_ListControlTypeId, "Document outline");
    assert!(is_onscreen(&outline));
    invoke(&shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar"));
    shell.until("IsSidebarOpen=false in the settings file", || {
        read_settings(&shell.shell)
            .filter(|settings| !settings.is_sidebar_open)
            .map(drop)
    });
    shell.until("the outline to leave the screen", || {
        (shell
            .find(UIA_ListControlTypeId, "Document outline")
            .is_none()
            || !is_onscreen(&outline))
        .then_some(())
    });
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_saved_repository_is_restored_as_a_lazily_filled_tree() {
    let repository = TempFolder::new("repo");
    std::fs::write(repository.0.join("README.md"), "# Repository readme\n").unwrap();
    std::fs::create_dir(repository.0.join("docs")).unwrap();
    std::fs::write(repository.0.join("docs").join("guide.md"), "# Guide\n").unwrap();
    std::fs::write(repository.0.join("notes.bin"), [0_u8; 4]).unwrap();
    let settings = format!(
        "{{\"RepositoryRoot\": {}, \"SidebarMode\": 1}}",
        json_string(&repository.0.to_string_lossy())
    );
    let shell = launch(&[], Some(settings.as_bytes()));

    let tree = shell.wait_id("2012", UIA_TreeControlTypeId, "Repository files");
    let root_name = repository
        .0
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let root = shell.until("the repository root item", || {
        shell
            .find_all(&tree, UIA_TreeItemControlTypeId, true)
            .into_iter()
            .find(|item| name(item) == root_name)
    });
    let children = shell.until("the root's children", || {
        let names: Vec<String> = shell
            .find_all(&root, UIA_TreeItemControlTypeId, true)
            .iter()
            .map(name)
            .collect();
        (!names.is_empty()).then_some(names)
    });
    // Folders first, unsupported files left out (.NET RepositoryTreeBuilder).
    assert_eq!(children, ["docs", "README.md"]);
    let docs = shell
        .find_all(&root, UIA_TreeItemControlTypeId, true)
        .into_iter()
        .find(|item| name(item) == "docs")
        .unwrap();
    let expand: IUIAutomationExpandCollapsePattern =
        unsafe { docs.GetCurrentPattern(UIA_ExpandCollapsePatternId) }
            .expect("ExpandCollapse pattern")
            .cast()
            .expect("ExpandCollapse interface");
    unsafe { expand.Expand() }.expect("Expand");
    shell.until("guide.md after expansion", || {
        shell
            .find_all(&docs, UIA_TreeItemControlTypeId, true)
            .into_iter()
            .find(|item| name(item) == "guide.md")
    });
    let selector = shell.wait_id("1003", UIA_TabControlTypeId, "Sidebar view");
    let selected: Vec<String> = shell
        .find_all(&selector, UIA_TabItemControlTypeId, true)
        .into_iter()
        .filter(|item| {
            unsafe { item.GetCurrentPattern(UIA_SelectionItemPatternId) }
                .ok()
                .and_then(|pattern| pattern.cast::<IUIAutomationSelectionItemPattern>().ok())
                .is_some_and(|pattern| {
                    unsafe { pattern.CurrentIsSelected() }.is_ok_and(|selected| selected.as_bool())
                })
        })
        .map(|item| name(&item))
        .collect();
    assert_eq!(selected, ["Repository"]);
}

/// Sets the text of an edit control through the UIA Value pattern (what a
/// screen reader or a switch device does).
fn set_value(element: &IUIAutomationElement, text: &str) {
    let pattern: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPattern(UIA_ValuePatternId) }
            .expect("Value pattern")
            .cast()
            .expect("Value interface");
    unsafe { pattern.SetValue(&BSTR::from(text)) }.expect("SetValue");
}

fn value_of(element: &IUIAutomationElement) -> String {
    let Ok(pattern) = (unsafe { element.GetCurrentPattern(UIA_ValuePatternId) }) else {
        return String::new();
    };
    pattern
        .cast::<IUIAutomationValuePattern>()
        .ok()
        .and_then(|pattern| unsafe { pattern.CurrentValue() }.ok())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn is_selected(element: &IUIAutomationElement) -> bool {
    unsafe { element.GetCurrentPattern(UIA_SelectionItemPatternId) }
        .ok()
        .and_then(|pattern| pattern.cast::<IUIAutomationSelectionItemPattern>().ok())
        .is_some_and(|pattern| {
            unsafe { pattern.CurrentIsSelected() }.is_ok_and(|selected| selected.as_bool())
        })
}

/// The names of every tree item under `tree`, nested items included.
fn tree_item_names(shell: &Launched, tree: &IUIAutomationElement) -> Vec<String> {
    shell
        .find_all(tree, UIA_TreeItemControlTypeId, false)
        .iter()
        .map(name)
        .collect()
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_filter_box_reduces_the_tree_and_the_breadcrumb_reveals_folders() {
    let repository = TempFolder::new("filter");
    let root_path = &repository.0;
    // The `.git` marker makes the folder the repository of the document.
    std::fs::create_dir(root_path.join(".git")).unwrap();
    std::fs::write(root_path.join("README.md"), "# Readme\n").unwrap();
    std::fs::create_dir_all(root_path.join("docs").join("api")).unwrap();
    std::fs::write(root_path.join("docs").join("guide.md"), "# Guide\n").unwrap();
    std::fs::write(
        root_path.join("docs").join("api").join("Reference.md"),
        "# Reference\n",
    )
    .unwrap();
    std::fs::create_dir(root_path.join("other")).unwrap();
    std::fs::write(root_path.join("other").join("notes.md"), "# Notes\n").unwrap();
    let guide = root_path.join("docs").join("guide.md");
    let shell = launch(&[guide.as_os_str()], Some(b"{\"SidebarMode\": 1}"));

    // The breadcrumb: Repository > docs > guide.md. The root button appears
    // once the repository is found.
    let root_crumb = shell.wait_id(
        "2060",
        UIA_ButtonControlTypeId,
        "Repository (reveal in tree)",
    );
    assert!(is_onscreen(&root_crumb));
    shell.wait_id("2061", UIA_ButtonControlTypeId, "docs (reveal in tree)");
    assert!(
        shell
            .find_id("2062")
            .is_none_or(|crumb| !is_onscreen(&crumb)),
        "a document directly in docs has two folder buttons"
    );
    let document = shell.until("the breadcrumb's document name", || {
        shell
            .find_id("2067")
            .filter(|label| name(label) == "guide.md" && is_onscreen(label))
    });
    assert!(is_onscreen(&document));
    // The document header (spec 5.6, UI-15): crumbs and the document name
    // are 28 DIPs high on one line, centred in the 36-DIP row, so the row
    // keeps 4 DIPs of sheet above them.
    let crumb = bounds(&root_crumb);
    let label = bounds(&document);
    assert_near(
        f64::from(crumb.bottom - crumb.top),
        shell.dip_px(28.0),
        "crumb height",
    );
    assert_eq!(
        (crumb.top, crumb.bottom),
        (label.top, label.bottom),
        "the crumbs and the document name share one line"
    );
    assert!(
        label.left >= crumb.right,
        "the document name follows the crumbs"
    );

    // The filter box has a name and a Value.
    let tree = shell.wait_id("2012", UIA_TreeControlTypeId, "Repository files");
    let filter = shell.wait_id("2050", UIA_EditControlTypeId, "Filter repository files");
    shell.until("the unfiltered tree", || {
        let names = tree_item_names(&shell, &tree);
        ["other", "README.md"]
            .iter()
            .all(|wanted| names.iter().any(|item| item == wanted))
            .then_some(())
    });

    // A name match keeps the file and its parent folders, and hides the rest.
    set_value(&filter, "REFERENCE");
    shell.until("the filtered tree", || {
        let names = tree_item_names(&shell, &tree);
        let has = |wanted: &str| names.iter().any(|item| item == wanted);
        (has("docs") && has("api") && has("Reference.md") && !has("other") && !has("README.md"))
            .then_some(names)
    });
    let names = tree_item_names(&shell, &tree);
    assert!(
        !names
            .iter()
            .any(|item| item == "guide.md" || item == "notes.md"),
        "files that do not match are hidden: {names:?}"
    );
    assert!(
        names
            .iter()
            .any(|item| item == root_path.file_name().unwrap().to_str().unwrap()),
        "the repository root stays: {names:?}"
    );

    // A path match: text in a folder name matches the files below it.
    set_value(&filter, "other/");
    shell.until("the path filter", || {
        let names = tree_item_names(&shell, &tree);
        let has = |wanted: &str| names.iter().any(|item| item == wanted);
        (has("other") && has("notes.md") && !has("docs")).then_some(())
    });

    // An empty box shows the full tree again.
    set_value(&filter, "");
    shell.until("the full tree", || {
        let names = tree_item_names(&shell, &tree);
        let has = |wanted: &str| names.iter().any(|item| item == wanted);
        (has("docs") && has("other") && has("README.md")).then_some(())
    });

    // A folder button of the breadcrumb clears a filter that hides the
    // folder, then selects the folder in the tree.
    set_value(&filter, "notes");
    shell.until("the filter to hide docs", || {
        let names = tree_item_names(&shell, &tree);
        (!names.iter().any(|item| item == "docs")).then_some(())
    });
    invoke(&shell.wait_id("2061", UIA_ButtonControlTypeId, "docs (reveal in tree)"));
    shell.until("the filter to clear", || {
        value_of(&filter).is_empty().then_some(())
    });
    let docs = shell.until("docs selected in the tree", || {
        shell
            .find_all(&tree, UIA_TreeItemControlTypeId, false)
            .into_iter()
            .find(|item| name(item) == "docs" && is_selected(item))
    });
    assert!(is_onscreen(&docs));
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn corrupt_settings_show_a_dismissible_warning() {
    let shell = launch(&[], Some(b"{ this is not JSON"));
    let warning = shell.until("the settings warning", || {
        shell
            .find_id("2020")
            .filter(|text| name(text).starts_with("Warning: Settings were reset to defaults"))
    });
    assert_eq!(
        unsafe { warning.CurrentControlType() }.unwrap(),
        windows::Win32::UI::Accessibility::UIA_TextControlTypeId,
        "the diagnostics message is exposed as text"
    );
    assert!(is_onscreen(&warning));
    let profile = shell.shell.settings_path().parent().unwrap().to_path_buf();
    let preserved = std::fs::read_dir(&profile)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("settings.json.corrupt-")
        });
    assert!(preserved, "the corrupt file is kept beside the new one");
    let close = shell.wait_id("2021", UIA_ButtonControlTypeId, "Close");
    assert_target(&close, shell.minimum_pixels(), true);
    // The inset card (spec 5.8, UI-17): the message and the 44-DIP Close
    // target share one row inside the card; Close ends 4 DIPs inside the
    // card, which ends 8 DIPs inside the sheet (the client's right edge).
    let text = bounds(&warning);
    let target = bounds(&close);
    assert_eq!(
        (text.top, text.bottom),
        (target.top, target.bottom),
        "the message and Close share one row"
    );
    assert_near(
        f64::from(target.bottom - target.top),
        shell.minimum_pixels(),
        "Close height",
    );
    assert!(text.right <= target.left, "Close follows the message");
    assert_near(
        f64::from(shell.client_screen().right - target.right),
        shell.dip_px(12.0),
        "Close inset from the sheet's right edge",
    );
    invoke(&close);
    shell.until("the diagnostics bar to close", || {
        (!is_onscreen(&warning) || name(&warning).is_empty()).then_some(())
    });
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn enter_on_a_heading_jumps_and_alt_left_goes_back() {
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let outline = shell.wait_id("2011", UIA_ListControlTypeId, "Document outline");
    let items = shell.until("outline items", || {
        let items = shell.find_all(&outline, UIA_ListItemControlTypeId, true);
        (items.len() > 2).then_some(items)
    });
    let back = shell.wait_id("2002", UIA_ButtonControlTypeId, "Back");
    let forward = shell.wait_id("2003", UIA_ButtonControlTypeId, "Forward");
    assert!(!is_enabled(&back));

    let pattern: IUIAutomationSelectionItemPattern =
        unsafe { items[2].GetCurrentPattern(UIA_SelectionItemPatternId) }
            .expect("SelectionItem pattern")
            .cast()
            .expect("SelectionItem interface");
    unsafe { pattern.Select() }.expect("Select");
    assert!(
        shell.activate(),
        "the shell must own the foreground to send keys"
    );
    unsafe { outline.SetFocus() }.expect("focus the outline");
    send_chord_to(shell.shell.id(), &[VK_RETURN]);
    shell.until("Back to be enabled after the jump", || {
        is_enabled(&back).then_some(())
    });
    send_chord_to(shell.shell.id(), &[VK_MENU, VK_LEFT]);
    shell.until("Forward to be enabled after Alt+Left", || {
        is_enabled(&forward).then_some(())
    });
    assert!(!is_enabled(&back));
}

// ---------------------------------------------------------------------------
// CHROME-2 and CHROME-3 ports: name parity, brand, tooltips, compact layout,
// Help items, row buttons and the dark menu bar.
// ---------------------------------------------------------------------------

use windows::Win32::{
    Foundation::{LPARAM, RECT, WPARAM},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{
        Accessibility::{UIA_ProcessIdPropertyId, UIA_TextControlTypeId, UIA_WindowControlTypeId},
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, EnumWindows, GW_OWNER, GetClassNameW, GetWindow,
            HWND_MESSAGE, PostMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
            SendMessageTimeoutW, SetWindowPos, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND,
        },
    },
};

const MENU_TROUBLESHOOTING: usize = 2133;
const MENU_SBOM: usize = 2134;
const MENU_CHECK_UPDATES: usize = 2135;
const TTM_GETTOOLCOUNT: u32 = 0x040D;

impl Launched {
    fn dpi(&self) -> f64 {
        f64::from(unsafe { GetDpiForWindow(self.hwnd) })
    }

    /// `dip` DIPs in pixels at the shell's DPI (interface zoom 100 %).
    fn dip_px(&self, dip: f64) -> f64 {
        (dip * self.dpi() / 96.0).ceil()
    }

    /// The shell's client area in screen pixels.
    fn client_screen(&self) -> RECT {
        use windows::Win32::{
            Foundation::POINT, Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::GetClientRect,
        };
        let mut client = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut client) }.expect("client rectangle");
        let mut origin = POINT::default();
        let _ = unsafe { ClientToScreen(self.hwnd, &mut origin) };
        RECT {
            left: client.left + origin.x,
            top: client.top + origin.y,
            right: client.right + origin.x,
            bottom: client.bottom + origin.y,
        }
    }

    /// A menu command, posted as the menu bar would send it (no input).
    fn post_command(&self, id: usize) {
        unsafe { PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(id), LPARAM(0)) }
            .expect("post WM_COMMAND");
    }

    /// The diagnostics message once its accessible name starts with
    /// `prefix`.
    fn wait_diagnostic(&self, prefix: &str) -> String {
        self.until(&format!("the diagnostic {prefix:?}"), || {
            self.find_id("2020")
                .map(|text| name(&text))
                .filter(|text| text.starts_with(prefix))
        })
    }

    /// A top-level window of the shell process named `title` (a dialog).
    fn find_dialog(&self, title: &str) -> Option<IUIAutomationElement> {
        let root = unsafe { self.automation.GetRootElement() }.ok()?;
        let by_name = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(title)))
        }
        .ok()?;
        let by_process = unsafe {
            self.automation.CreatePropertyCondition(
                UIA_ProcessIdPropertyId,
                &VARIANT::from(self.shell.id() as i32),
            )
        }
        .ok()?;
        let condition =
            unsafe { self.automation.CreateAndCondition(&by_name, &by_process) }.ok()?;
        // UIA shows an owned dialog under its owner; a desktop child is
        // accepted too.
        unsafe { self.root.FindFirst(TreeScope_Descendants, &condition) }
            .ok()
            .or_else(|| unsafe { root.FindFirst(TreeScope_Children, &condition) }.ok())
    }

    /// The control with AutomationId `id` inside `scope`.
    fn find_id_in(&self, scope: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
        let condition = unsafe {
            self.automation
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id)))
        }
        .ok()?;
        unsafe { scope.FindFirst(TreeScope_Descendants, &condition) }.ok()
    }

    fn resize(&self, width_dip: f64, height_dip: f64) {
        let scale = self.dpi() / 96.0;
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                (width_dip * scale) as i32,
                (height_dip * scale) as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .expect("resize the shell window");
    }
}

/// An element's bounding rectangle in screen pixels.
fn bounds(element: &IUIAutomationElement) -> RECT {
    unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle")
}

/// `actual` within one pixel of `expected` (DIP rounding).
fn assert_near(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1.0,
        "{what}: {actual} px, expected {expected} px"
    );
}

fn width_of(element: &IUIAutomationElement) -> f64 {
    let rect = unsafe { element.CurrentBoundingRectangle() }.expect("BoundingRectangle");
    f64::from(rect.right - rect.left)
}

/// The clipboard's Unicode text, read from this test process.
fn clipboard_text() -> Option<String> {
    let mut opened = false;
    for _ in 0..20 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if !opened {
        return None;
    }
    let text = unsafe {
        GetClipboardData(13).ok().and_then(|handle| {
            let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                return None;
            }
            let mut length = 0;
            while *pointer.add(length) != 0 {
                length += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length));
            let _ = GlobalUnlock(memory);
            Some(text)
        })
    };
    let _ = unsafe { CloseClipboard() };
    text
}

/// Top-level windows of `class` (with their owner, for tooltips).
fn top_level_windows(class: &str) -> Vec<HWND> {
    struct Search {
        class: Vec<u16>,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        let search = unsafe { &mut *(data.0 as *mut Search) };
        let mut name = [0_u16; 64];
        let length = unsafe { GetClassNameW(hwnd, &mut name) };
        if usize::try_from(length).is_ok_and(|length| name[..length] == search.class[..]) {
            search.found.push(hwnd);
        }
        true.into()
    }
    let mut search = Search {
        class: class.encode_utf16().collect(),
        found: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize)) };
    search.found
}

/// Replaces the clipboard with `text` (or empties it), from this test
/// process. A message-only window owns the new data.
fn set_clipboard_text(text: Option<&str>) {
    let Ok(owner) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            windows::core::w!("STATIC"),
            None,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }) else {
        return;
    };
    for _ in 0..20 {
        if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
            unsafe {
                let _ = EmptyClipboard();
                if let Some(text) = text {
                    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                    if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
                        let target = GlobalLock(memory).cast::<u16>();
                        if !target.is_null() {
                            std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
                            let _ = GlobalUnlock(memory);
                            let _ = SetClipboardData(
                                13,
                                Some(windows::Win32::Foundation::HANDLE(memory.0)),
                            );
                        }
                    }
                }
                let _ = CloseClipboard();
            }
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = unsafe { DestroyWindow(owner) };
}

/// Saves the clipboard text and puts it back on drop, so a test that
/// copies leaves the user's clipboard as it was.
struct ClipboardGuard(Option<String>);

impl ClipboardGuard {
    fn save() -> Self {
        Self(clipboard_text())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        set_clipboard_text(self.0.as_deref());
    }
}

/// Restores File Explorer on drop: closes every Explorer window that
/// opened after `new` (matched by new window handles, never by title), and
/// ends every `explorer.exe` process that started after `new`. On a hosted
/// runner `SHOpenFolderAndSelectItems` can start Explorer itself; left
/// running, it made later `ShellExecuteEx` launches (PowerShell
/// `Start-Process` in the desktop performance step) wait.
struct ExplorerWindows {
    windows: Vec<HWND>,
    processes: Vec<u32>,
}

impl ExplorerWindows {
    fn new() -> Self {
        Self {
            windows: top_level_windows("CabinetWClass"),
            processes: explorer_processes(),
        }
    }

    fn opened(&self) -> Vec<HWND> {
        top_level_windows("CabinetWClass")
            .into_iter()
            .filter(|window| !self.windows.contains(window))
            .collect()
    }
}

impl Drop for ExplorerWindows {
    fn drop(&mut self) {
        for window in self.opened() {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        // Give a new instance a moment to finish starting before it ends.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !self.opened().is_empty() {
            thread::sleep(Duration::from_millis(100));
        }
        // Ending processes is only for disposable CI runners: on a developer
        // desktop a new explorer.exe may be the user's own shell restarting.
        if !shell_support::on_github_actions() {
            return;
        }
        for process in explorer_processes()
            .into_iter()
            .filter(|process| !self.processes.contains(process))
        {
            eprintln!("ending explorer.exe {process}, started by this test");
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &process.to_string(), "/F"])
                .output();
        }
    }
}

/// The process ids of the running `explorer.exe` instances.
fn explorer_processes() -> Vec<u32> {
    std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq explorer.exe", "/FO", "CSV", "/NH"])
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.split("\",\"").nth(1)?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}
/// The menu bar items' names and access keys.
fn menu_bar_items(shell: &Launched) -> Vec<(String, String)> {
    shell.until("the menu bar items", || {
        let items: Vec<(String, String)> = shell
            .find_all(&shell.root, UIA_MenuBarControlTypeId, false)
            .iter()
            .flat_map(|bar| {
                shell
                    .find_all(
                        bar,
                        windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
                        true,
                    )
                    .into_iter()
                    .map(|item| {
                        let key = unsafe { item.CurrentAccessKey() }
                            .map(|key| key.to_string())
                            .unwrap_or_default();
                        (name(&item), key)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        (items.len() >= 4).then_some(items)
    })
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_brand_tooltips_and_open_button_follow_dotnet() {
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let minimum = shell.minimum_pixels();
    // .NET `OpenFileButton` name.
    let open = shell.wait_id("1001", UIA_ButtonControlTypeId, "Open Markdown file");
    assert_target(&open, minimum, true);
    // .NET `BrandDetails`. The brand image has no window and no UIA
    // element (the shell window paints it), so "Marknexia" is exposed once.
    let product = shell.wait_id("2041", UIA_TextControlTypeId, "Marknexia");
    assert!(shell.find_id("2040").is_none(), "no element for the image");
    let named: Vec<String> = shell
        .find_all(&shell.root, UIA_TextControlTypeId, false)
        .iter()
        .chain(&shell.find_all(
            &shell.root,
            windows::Win32::UI::Accessibility::UIA_ImageControlTypeId,
            false,
        ))
        .map(name)
        .filter(|text| text == "Marknexia")
        .collect();
    assert_eq!(named.len(), 1, "\"Marknexia\" exposed once");
    assert!(is_onscreen(&product));
    // The symbol is painted right of the sidebar toggle (UI-9): a 20-DIP
    // square 4 DIPs into the 28-DIP slot that starts 4 DIPs after the
    // toggle. Some pixel across it differs from the background in the gap
    // before it.
    let toggle = shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let bounds = unsafe { toggle.CurrentBoundingRectangle() }.expect("toggle bounds");
    let scale = shell.dpi() / 96.0;
    let gap = bounds.right + (2.0 * scale) as i32;
    let symbol = bounds.right + (8.0 * scale).ceil() as i32;
    let middle = (bounds.top + bounds.bottom) / 2;
    let mut points = vec![(gap, middle)];
    for step in 0..9 {
        points.push((
            symbol + ((2.0 + 2.0 * f64::from(step)) * scale) as i32,
            middle,
        ));
    }
    match capture_client_pixels(shell.hwnd, &points) {
        Some(pixels) => assert!(
            pixels[1..].iter().any(|pixel| *pixel != pixels[0]),
            "the brand image is painted: {pixels:X?}"
        ),
        None => eprintln!("the window capture is unavailable on this desktop"),
    }
    // The tagline left the command bar (D-8, UI-11); About shows it.
    assert!(
        shell
            .find_id("2042")
            .is_none_or(|tagline| !is_onscreen(&tagline)),
        "the tagline is not on screen"
    );
    // One tooltip window owned by the shell: six toolbar buttons, the
    // resize handle, the two row buttons, the two header toggles (UI-57)
    // and the tab strip's new-tab button (UI-56).
    // The common controls (the tree view, for one) own tooltips of their
    // own: among the tooltip windows owned by the shell, exactly one is the
    // chrome's, with its twelve tools.
    let counts: Vec<usize> = top_level_windows("tooltips_class32")
        .into_iter()
        .filter(|tip| unsafe { GetWindow(*tip, GW_OWNER) }.is_ok_and(|owner| owner == shell.hwnd))
        .map(|tip| {
            let mut count = 0_usize;
            unsafe {
                SendMessageTimeoutW(
                    tip,
                    TTM_GETTOOLCOUNT,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    5000,
                    Some(&mut count),
                )
            };
            count
        })
        .collect();
    assert_eq!(
        counts.iter().filter(|count| **count == 12).count(),
        1,
        "one chrome tooltip with twelve tools among {counts:?}"
    );
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_compact_layout_collapses_labels_and_closes_the_pane() {
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let minimum = shell.minimum_pixels();
    let scale = shell.dpi() / 96.0;
    shell.resize(1100.0, 760.0);
    let outline = shell.wait_id("2011", UIA_ListControlTypeId, "Document outline");
    shell.until("the outline on screen in the wide layout", || {
        is_onscreen(&outline).then_some(())
    });
    let folder = shell.wait_id("2005", UIA_ButtonControlTypeId, "Open repository folder");
    let theme = shell.wait_id("2007", UIA_ComboBoxControlTypeId, "Theme");
    assert!((width_of(&folder) - 96.0 * scale).abs() <= 2.0);
    // The wide field shows the theme glyph, the value and the chevron
    // (120 DIPs; UI-8, was 150 with "Theme: ").
    assert!((width_of(&theme) - 120.0 * scale).abs() <= 2.0);

    // Below 720 DIPs: .NET `CompactWindow`.
    shell.resize(600.0, 700.0);
    shell.until("the pane to close in the compact layout", || {
        (!is_onscreen(&outline)).then_some(())
    });
    shell.until("the brand details to collapse", || {
        shell
            .find_id("2041")
            .is_none_or(|details| !is_onscreen(&details))
            .then_some(())
    });
    shell.until("the Folder label to collapse", || {
        ((width_of(&folder) - 44.0 * scale).abs() <= 2.0).then_some(())
    });
    assert!(
        // The glyph only (44 DIPs; UI-8, was 86).
        (width_of(&theme) - 44.0 * scale).abs() <= 2.0,
        "compact theme width"
    );
    let open = shell.wait_id("1001", UIA_ButtonControlTypeId, "Open Markdown file");
    assert_target(&open, minimum, true);

    // The toggle opens the 240-DIP pane (and saves IsSidebarOpen).
    invoke(&shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar"));
    shell.until("the pane to open in the compact layout", || {
        is_onscreen(&outline).then_some(())
    });
    assert!(
        width_of(&outline) <= 240.0 * scale + 2.0,
        "compact pane length"
    );
    shell.until("IsSidebarOpen=true in the settings file", || {
        read_settings(&shell.shell)
            .filter(|settings| settings.is_sidebar_open)
            .map(drop)
    });
    invoke(&shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar"));
    shell.until("the pane to close again", || {
        (!is_onscreen(&outline)).then_some(())
    });

    // Back above 720 DIPs: .NET `WideWindow` opens the pane.
    shell.resize(1100.0, 760.0);
    shell.until("the pane to open in the wide layout", || {
        is_onscreen(&outline).then_some(())
    });
    shell.until("the Folder label to return", || {
        ((width_of(&folder) - 96.0 * scale).abs() <= 2.0).then_some(())
    });
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_help_menu_lists_troubleshooting_sbom_and_updates() {
    let shell = launch(&[], None);
    let help = shell.until("the Help menu", || {
        shell.find(
            windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
            "Help",
        )
    });
    assert!(
        shell.activate(),
        "the shell must own the foreground to open its menu"
    );
    let expand: IUIAutomationExpandCollapsePattern =
        unsafe { help.GetCurrentPattern(UIA_ExpandCollapsePatternId) }
            .expect("ExpandCollapse pattern")
            .cast()
            .expect("ExpandCollapse interface");
    unsafe { expand.Expand() }.expect("Expand Help");
    let root = unsafe { shell.automation.GetRootElement() }.expect("desktop root");
    // A slow runner may drop the first Expand (the menu loop starts only
    // once the shell is ready): expand again every two seconds.
    let mut attempts = 0_u32;
    let items = shell.until("the Help items", || {
        attempts += 1;
        if attempts.is_multiple_of(20) {
            let _ = unsafe { expand.Expand() };
        }
        let names: Vec<String> = shell
            .find_all(
                &root,
                windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
                false,
            )
            .iter()
            .filter(|item| {
                unsafe { item.CurrentProcessId() }.is_ok_and(|id| id as u32 == shell.shell.id())
            })
            .map(name)
            .collect();
        names
            .iter()
            .any(|item| item == "About Marknexia")
            .then_some(names)
    });
    let _ = unsafe { expand.Collapse() };
    for wanted in [
        "Keyboard shortcuts",
        // The .NET automation name; the text has no "&&" to leak.
        "Troubleshooting and diagnostics",
        "Software components (SBOM)",
        "Check for updates",
        "About Marknexia",
    ] {
        assert!(
            items.iter().any(|item| item == wanted),
            "{wanted} in {items:?}"
        );
    }
}

/// Opens the menu `menu_name` and returns the names of the menu items of
/// the shell once `sentinel` is among them.
fn open_menu_items(shell: &Launched, menu_name: &str, sentinel: &str) -> Vec<String> {
    let menu = shell.until("the menu", || {
        shell.find(
            windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
            menu_name,
        )
    });
    assert!(
        shell.activate(),
        "the shell must own the foreground to open its menu"
    );
    let expand: IUIAutomationExpandCollapsePattern =
        unsafe { menu.GetCurrentPattern(UIA_ExpandCollapsePatternId) }
            .expect("ExpandCollapse pattern")
            .cast()
            .expect("ExpandCollapse interface");
    unsafe { expand.Expand() }.expect("Expand the menu");
    let root = unsafe { shell.automation.GetRootElement() }.expect("desktop root");
    let mut attempts = 0_u32;
    let items = shell.until("the menu items", || {
        attempts += 1;
        if attempts.is_multiple_of(20) {
            let _ = unsafe { expand.Expand() };
        }
        let names: Vec<String> = shell
            .find_all(
                &root,
                windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
                false,
            )
            .iter()
            .filter(|item| {
                unsafe { item.CurrentProcessId() }.is_ok_and(|id| id as u32 == shell.shell.id())
            })
            .map(name)
            .collect();
        names.iter().any(|item| item == sentinel).then_some(names)
    });
    let _ = unsafe { expand.Collapse() };
    items
}

// LIB-5: two library folders are separate top-level roots; a missing folder
// shows as unavailable and never blocks start-up. LIB-8: the filter works
// across the folders.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn library_folders_are_separate_roots_and_a_missing_one_is_unavailable() {
    let first = TempFolder::new("library-a");
    std::fs::write(first.0.join("README.md"), "# First\n").unwrap();
    std::fs::create_dir(first.0.join("docs")).unwrap();
    std::fs::write(first.0.join("docs").join("guide.md"), "# Guide\n").unwrap();
    let second = TempFolder::new("library-b");
    std::fs::write(second.0.join("plan.md"), "# Plan\n").unwrap();
    let missing = second.0.join("not-there");
    let shell_file = format!(
        "{{\"version\":1,\"libraryRoots\":[{},{},{}]}}",
        json_string(&first.0.to_string_lossy()),
        json_string(&missing.to_string_lossy()),
        json_string(&second.0.to_string_lossy()),
    );
    let shell = launch_with_shell_file(
        &[],
        Some(b"{\"SidebarMode\": 1}"),
        Some(shell_file.as_bytes()),
    );
    let tree = shell.wait_id("2012", UIA_TreeControlTypeId, "Repository files");
    let first_name = first.0.file_name().unwrap().to_string_lossy().into_owned();
    let second_name = second.0.file_name().unwrap().to_string_lossy().into_owned();
    let tops = shell.until("three library roots", || {
        let names: Vec<String> = shell
            .find_all(&tree, UIA_TreeItemControlTypeId, true)
            .iter()
            .map(name)
            .collect();
        (names.len() == 3
            && !names
                .iter()
                .any(|item| item.ends_with("(scanning\u{2026})")))
        .then_some(names)
    });
    assert_eq!(
        tops,
        [
            first_name.clone(),
            "not-there (unavailable)".to_owned(),
            second_name
        ]
    );
    // One filter query reaches the files of both available folders.
    let filter = shell.wait_id("2050", UIA_EditControlTypeId, "Filter repository files");
    set_value(&filter, ".md");
    shell.until("matches in both folders", || {
        let names = tree_item_names(&shell, &tree);
        ["guide.md", "README.md", "plan.md"]
            .iter()
            .all(|wanted| names.iter().any(|item| item == wanted))
            .then_some(())
    });
    // The folder's own name is not part of the matched path.
    set_value(&filter, &first_name);
    shell.until("no match on a folder name", || {
        tree_item_names(&shell, &tree)
            .iter()
            .all(|item| item != "README.md")
            .then_some(())
    });
}

// LIB-4: a corrupt shell file is kept aside and the defaults load.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn a_corrupt_shell_file_is_kept_aside() {
    let shell = launch_with_shell_file(&[], None, Some(b"{ not json"));
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let aside = shell.until("the corrupt file to move aside", || {
        let folder = shell
            .shell
            .shell_file_path()
            .parent()
            .map(std::path::Path::to_path_buf)?;
        std::fs::read_dir(folder)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .find(|file| file.starts_with("rust-shell.json.corrupt-"))
    });
    assert!(aside.starts_with("rust-shell.json.corrupt-"));
    assert!(!shell.shell.shell_file_path().exists());
}

// ZOOM-2, ZOOM-3 and ZOOM-6: a 150 percent zoom scales the chrome (a 44-DIP
// target becomes 66 DIPs); Reset brings the 100 percent size back and stores
// it.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_interface_zoom_scales_the_chrome() {
    let shell = launch_with_shell_file(&[], None, Some(b"{\"version\":1,\"interfaceZoom\":150}"));
    let toggle = shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let expected = shell.minimum_pixels() * 1.5;
    shell.until("the zoomed toggle button", || {
        ((width_of(&toggle) - expected).abs() <= 3.0).then_some(())
    });
    shell.post_command(2142);
    let minimum = shell.minimum_pixels();
    shell.until("the reset toggle button", || {
        ((width_of(&toggle) - minimum).abs() <= 3.0).then_some(())
    });
    shell.until("the stored zoom", || {
        std::fs::read_to_string(shell.shell.shell_file_path())
            .ok()
            .filter(|text| text.contains("\"interfaceZoom\": 100"))
            .map(|_| ())
    });
}

// LIB-1 and ZOOM-4: the Library folders and Interface zoom submenus.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_file_and_view_menus_offer_the_library_and_the_interface_zoom() {
    let shell = launch(&[], None);
    let file = open_menu_items(&shell, "File", "Library folders");
    assert!(
        file.iter().any(|item| item.starts_with("Open repository")),
        "{file:?}"
    );
    let view = open_menu_items(&shell, "View", "Interface zoom");
    assert!(
        view.iter()
            .any(|item| item.starts_with("Render text diagrams")),
        "{view:?}"
    );
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn check_for_updates_reports_an_unconfigured_build() {
    // Default builds have no update channel: nothing is contacted.
    let shell = launch(&[], None);
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.post_command(MENU_CHECK_UPDATES);
    shell.wait_diagnostic(
        "Warning: Update check unavailable: Updates are not configured for this build.",
    );
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn troubleshooting_copies_the_dotnet_diagnostics() {
    let _clipboard = ClipboardGuard::save();
    let shell = launch(&[], None);
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.post_command(MENU_TROUBLESHOOTING);
    let dialog = shell.until("the troubleshooting dialog", || {
        shell.find_dialog("Marknexia troubleshooting")
    });
    assert_eq!(
        unsafe { dialog.CurrentControlType() }.unwrap(),
        UIA_WindowControlTypeId
    );
    let minimum = shell.dialog_minimum_pixels();
    let mut copy = None;
    for (id, wanted) in [
        ("1", "Copy diagnostics"),
        ("100", "Open data folder"),
        ("2", "Close"),
    ] {
        let button = shell.until(&format!("dialog button {wanted:?}"), || {
            shell
                .find_id_in(&dialog, id)
                .filter(|button| name(button) == wanted)
        });
        assert_target(&button, minimum, false);
        if id == "1" {
            copy = Some(button);
        }
    }
    invoke(&copy.unwrap());
    shell.wait_diagnostic("Informational: Diagnostics copied.");
    let copied = clipboard_text().expect("clipboard text");
    let lines: Vec<&str> = copied.split("\r\n").collect();
    assert_eq!(lines[0], "Marknexia diagnostics");
    for (line, prefix) in lines[1..].iter().zip([
        "Version: ",
        "OS: Microsoft Windows NT ",
        "Architecture: ",
        "App path: ",
        "Local data: ",
        "WebView2 data: ",
        // The isolated MARKNEXIA_SBOM_PATH has no file.
        "SBOM present: False",
        "Remote images enabled: False",
    ]) {
        assert!(line.starts_with(prefix), "{line:?} starts with {prefix:?}");
    }
    assert_eq!(lines.len(), 9);
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_sbom_item_warns_when_missing_and_copies_the_inventory() {
    let _clipboard = ClipboardGuard::save();
    // Each launch reads its own MARKNEXIA_SBOM_PATH (support/shell.rs),
    // never the executable folder.
    let shell = launch(&[], None);
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.post_command(MENU_SBOM);
    // .NET: "missing" while no inventory exists.
    shell.wait_diagnostic(
        "Warning: The software components inventory is missing. Reinstall Marknexia from its release package.",
    );
    let json = "{\"spdxVersion\":\"SPDX-2.3\",\"packages\":[{\"name\":\"zeta\",\"versionInfo\":\"2\"},{\"name\":\"Alpha\",\"versionInfo\":\"1.0\"}]}";
    std::fs::write(shell.shell.sbom_path(), json).expect("write the test SBOM");
    shell.post_command(MENU_SBOM);
    let dialog = shell.until("the software components dialog", || {
        shell.find_dialog("Marknexia software components")
    });
    let list = shell.until("the component list", || {
        shell
            .find_id_in(&dialog, "101")
            .filter(|list| name(list) == "Software components and versions")
    });
    let entries: Vec<String> = shell
        .find_all(&list, UIA_ListItemControlTypeId, true)
        .iter()
        .map(name)
        .collect();
    assert_eq!(entries, ["Alpha  1.0", "zeta  2"]);
    let minimum = shell.dialog_minimum_pixels();
    let copy = shell.until("Copy SBOM", || {
        shell
            .find_id_in(&dialog, "1")
            .filter(|button| name(button) == "Copy SBOM")
    });
    assert_target(&copy, minimum, false);
    assert_target(
        &shell
            .find_id_in(&dialog, "2")
            .filter(|button| name(button) == "Close")
            .expect("Close"),
        minimum,
        false,
    );
    invoke(&copy);
    shell.wait_diagnostic("Informational: Software components inventory copied.");
    assert_eq!(clipboard_text().as_deref(), Some(json));
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn copy_heading_anchor_copies_only_the_anchor() {
    let _clipboard = ClipboardGuard::save();
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let outline = shell.wait_id("2011", UIA_ListControlTypeId, "Document outline");
    let items = shell.until("outline items", || {
        let items = shell.find_all(&outline, UIA_ListItemControlTypeId, true);
        (items.len() > 2).then_some(items)
    });
    let pattern: IUIAutomationSelectionItemPattern =
        unsafe { items[2].GetCurrentPattern(UIA_SelectionItemPatternId) }
            .expect("SelectionItem pattern")
            .cast()
            .expect("SelectionItem interface");
    unsafe { pattern.Select() }.expect("Select");
    let copy = shell.wait_id("2018", UIA_ButtonControlTypeId, "Copy heading anchor");
    shell.until("Copy heading anchor to be enabled", || {
        is_enabled(&copy).then_some(())
    });
    assert!(is_onscreen(&copy));
    assert_row_button(&copy, &shell);
    invoke(&copy);
    let notice = shell.wait_diagnostic("Informational: Copied #");
    let anchor = notice
        .strip_prefix("Informational: Copied ")
        .expect("the anchor in the notice");
    assert!(anchor.len() > 1 && !anchor.contains(char::is_whitespace));
    assert_eq!(clipboard_text().as_deref(), Some(anchor));
    // The repository view's button is hidden with its view.
    assert!(
        shell
            .find_id("2019")
            .is_none_or(|reveal| !is_onscreen(&reveal))
    );
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn reveal_in_file_explorer_selects_the_file_in_its_folder() {
    let repository = TempFolder::new("reveal");
    std::fs::write(repository.0.join("README.md"), "# Reveal readme\n").unwrap();
    let settings = format!(
        "{{\"RepositoryRoot\": {}, \"SidebarMode\": 1}}",
        json_string(&repository.0.to_string_lossy())
    );
    let shell = launch(&[], Some(settings.as_bytes()));
    let tree = shell.wait_id("2012", UIA_TreeControlTypeId, "Repository files");
    let root_name = repository
        .0
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let root = shell.until("the repository root item", || {
        shell
            .find_all(&tree, UIA_TreeItemControlTypeId, true)
            .into_iter()
            .find(|item| name(item) == root_name)
    });
    let readme = shell.until("README.md in the tree", || {
        shell
            .find_all(&root, UIA_TreeItemControlTypeId, true)
            .into_iter()
            .find(|item| name(item) == "README.md")
    });
    let select: IUIAutomationSelectionItemPattern =
        unsafe { readme.GetCurrentPattern(UIA_SelectionItemPatternId) }
            .expect("SelectionItem pattern")
            .cast()
            .expect("SelectionItem interface");
    unsafe { select.Select() }.expect("Select README.md");
    let reveal = shell.wait_id("2019", UIA_ButtonControlTypeId, "Reveal in File Explorer");
    shell.until("Reveal to be enabled", || is_enabled(&reveal).then_some(()));
    assert_row_button(&reveal, &shell);
    // Closes the Explorer windows this test opened, also on failure.
    let _explorer = ExplorerWindows::new();
    invoke(&reveal);
    // The shell records each hand-off (MARKNEXIA_REVEAL_LOG): a hosted
    // runner's shell may open no window, so the gated path and the
    // SHOpenFolderAndSelectItems result are the gate.
    let record = shell.until("the File Explorer hand-off record", || {
        std::fs::read_to_string(shell.shell.reveal_log_path())
            .ok()
            .filter(|text| text.ends_with('\n'))
    });
    let lines: Vec<&str> = record.lines().collect();
    assert_eq!(lines.len(), 1, "{record:?}");
    let (path, outcome) = lines[0].split_once('\t').expect("path and outcome");
    assert!(
        Path::new(path) == repository.0.join("README.md"),
        "the gated README path, got {path:?}"
    );
    if outcome == "ok" {
        assert!(
            shell
                .find_id("2020")
                .is_none_or(|text| !name(&text).contains("Could not open File Explorer"))
        );
    } else {
        // The runner's shell refused: the .NET failure message shows it.
        eprintln!("SHOpenFolderAndSelectItems on this desktop: {outcome}");
        shell.wait_diagnostic("Warning: Could not open File Explorer: ");
    }
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_dark_menu_bar_is_dark_and_keeps_its_names_and_access_keys() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenu, GetMenuInfo, GetMenuItemInfoW, MENUINFO, MENUITEMINFOW, MFT_OWNERDRAW, MIIM_FTYPE,
        MIM_BACKGROUND,
    };
    // Theme 1 is Light (the system menu bar), 2 is Dark (.NET `AppTheme`).
    let light = {
        let shell = launch(&[], Some(b"{\"Theme\": 1}"));
        shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
        menu_bar_items(&shell)
    };
    let shell = launch(&[], Some(b"{\"Theme\": 2}"));
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let dark = menu_bar_items(&shell);
    for (menu, key) in [
        ("File", "Alt+F"),
        ("View", "Alt+V"),
        ("Settings", "Alt+S"),
        ("Help", "Alt+H"),
    ] {
        let found = dark
            .iter()
            .find(|(name, _)| name == menu)
            .unwrap_or_else(|| panic!("{menu} in {dark:?}"));
        assert!(found.1.eq_ignore_ascii_case(key), "{menu}: {found:?}");
    }
    // The owner-drawn bar exposes what the system bar exposes.
    assert_eq!(dark, light);
    // Structure: owner-drawn items on a bar brush in the dark theme.
    let menu = unsafe { GetMenu(shell.hwnd) };
    assert!(!menu.is_invalid(), "the shell has a menu bar");
    for position in 0..4 {
        let mut item = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            ..Default::default()
        };
        unsafe { GetMenuItemInfoW(menu, position, true, &mut item) }.expect("GetMenuItemInfoW");
        assert!(
            item.fType.0 & MFT_OWNERDRAW.0 != 0,
            "bar item {position} is owner-drawn"
        );
    }
    let mut info = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND,
        ..Default::default()
    };
    unsafe { GetMenuInfo(menu, &mut info) }.expect("GetMenuInfo");
    assert!(
        !info.hbrBack.is_invalid(),
        "the dark bar has a background brush"
    );
    // Pixels: a DWM capture of the whole window (no screen access needed),
    // sampled in the empty bar right of the items.
    match capture_menu_bar_background(shell.hwnd) {
        Some(pixel) => {
            let channels = [pixel & 0xFF, (pixel >> 8) & 0xFF, (pixel >> 16) & 0xFF];
            eprintln!("menu bar background: #{pixel:06X}");
            assert!(
                channels.iter().all(|channel| *channel < 0x60),
                "dark menu bar background, got {channels:?}"
            );
        }
        None => eprintln!("the window capture is unavailable on this desktop; structure checked"),
    }
}

/// The color of the menu bar's empty right end, from a `PrintWindow`
/// capture of the whole window. `None` when the capture fails.
fn capture_menu_bar_background(hwnd: HWND) -> Option<u32> {
    use windows::Win32::{
        Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetPixel,
            HGDIOBJ, ReleaseDC, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        UI::WindowsAndMessaging::{
            GetMenuBarInfo, GetWindowRect, MENUBARINFO, OBJID_MENU, WM_NULL,
        },
    };
    // PrintWindow is synchronous: first prove the shell answers.
    let mut reply = 0_usize;
    let responsive = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut reply),
        )
    };
    if responsive.0 == 0 {
        return None;
    }
    let mut bar = MENUBARINFO {
        cbSize: std::mem::size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMenuBarInfo(hwnd, OBJID_MENU, 0, &mut bar) }.ok()?;
    let mut window = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut window) }.ok()?;
    let width = window.right - window.left;
    let height = window.bottom - window.top;
    let x = bar.rcBar.right - 8 - window.left;
    let y = (bar.rcBar.top + bar.rcBar.bottom) / 2 - window.top;
    let screen = unsafe { GetDC(None) };
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
    let previous = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
    // PW_RENDERFULLCONTENT: the DWM content of the whole window.
    let printed = unsafe { PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(2)) }.as_bool();
    let pixel = printed
        .then(|| unsafe { GetPixel(memory, x, y) }.0)
        .filter(|pixel| *pixel != 0xFFFF_FFFF);
    unsafe {
        SelectObject(memory, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
    pixel
}

/// Pixels at screen `points`, from a `PrintWindow` capture of the client
/// area (no screen access needed). `None` when the capture fails.
fn capture_client_pixels(hwnd: HWND, points: &[(i32, i32)]) -> Option<Vec<u32>> {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetPixel,
            HGDIOBJ, ReleaseDC, ScreenToClient, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        UI::WindowsAndMessaging::{GetClientRect, WM_NULL},
    };
    let mut reply = 0_usize;
    let responsive = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut reply),
        )
    };
    if responsive.0 == 0 {
        return None;
    }
    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client) }.ok()?;
    let screen = unsafe { GetDC(None) };
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    let bitmap = unsafe { CreateCompatibleBitmap(screen, client.right, client.bottom) };
    let previous = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
    // PW_CLIENTONLY | PW_RENDERFULLCONTENT.
    let printed = unsafe { PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(3)) }.as_bool();
    let pixels = printed.then(|| {
        points
            .iter()
            .map(|(x, y)| {
                let mut point = POINT { x: *x, y: *y };
                let _ = unsafe { ScreenToClient(hwnd, &mut point) };
                unsafe { GetPixel(memory, point.x, point.y) }.0
            })
            .collect::<Vec<u32>>()
    });
    unsafe {
        SelectObject(memory, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
    pixels.filter(|pixels| !pixels.contains(&0xFFFF_FFFF))
}

// ---------------------------------------------------------------------------
// RP-7: Settings > Reading preferences (Rust edition only).
// ---------------------------------------------------------------------------

const MENU_PREFERENCES: usize = 2122;

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn reading_preferences_dialog_is_named_keyboard_reachable_and_saves() {
    use windows::Win32::UI::{
        Accessibility::UIA_CheckBoxControlTypeId,
        Input::KeyboardAndMouse::{VK_DOWN, VK_TAB},
    };
    let shell = launch(&[], None);
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    // The toolbar theme field lists the two reading themes after .NET's.
    let theme = shell.wait_id("2007", UIA_ComboBoxControlTypeId, "Theme");
    let field = HWND(
        unsafe { theme.CurrentNativeWindowHandle() }
            .expect("theme HWND")
            .0,
    );
    let count = unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            field, 0x0146, // CB_GETCOUNT
            None, None,
        )
    };
    assert_eq!(count.0, 5, "System, Light, Dark, Sepia, Dusk");
    assert!(shell.activate(), "the shell must own the foreground");
    shell.post_command(MENU_PREFERENCES);
    let dialog = shell.until("the reading preferences dialog", || {
        shell.find_dialog("Reading preferences")
    });
    assert_eq!(
        unsafe { dialog.CurrentControlType() }.unwrap(),
        UIA_WindowControlTypeId
    );
    // Every control has a UI Automation name (from its label or text).
    let controls = [
        ("301", UIA_ComboBoxControlTypeId, "Color theme"),
        ("302", UIA_ComboBoxControlTypeId, "Body font"),
        ("303", UIA_ComboBoxControlTypeId, "Text size"),
        ("304", UIA_ComboBoxControlTypeId, "Reading width"),
        ("305", UIA_ComboBoxControlTypeId, "Line spacing"),
        (
            "306",
            UIA_CheckBoxControlTypeId,
            "Reduce motion (no smooth scrolling or animations)",
        ),
        ("307", UIA_ButtonControlTypeId, "Restore defaults"),
        ("103", UIA_ButtonControlTypeId, "Help"),
        ("1", UIA_ButtonControlTypeId, "OK"),
        ("2", UIA_ButtonControlTypeId, "Cancel"),
    ];
    for (id, kind, wanted) in controls {
        let element = shell.until(&format!("dialog control {id} ({wanted:?})"), || {
            shell
                .find_id_in(&dialog, id)
                .filter(|element| unsafe { element.CurrentControlType() }.is_ok_and(|k| k == kind))
        });
        assert_eq!(name(&element), wanted, "UIA name of dialog control {id}");
        assert!(
            unsafe { element.CurrentIsKeyboardFocusable() }
                .is_ok_and(|focusable| focusable.as_bool()),
            "{wanted:?} is keyboard focusable"
        );
    }
    // D-6 (UI-59): the preview card is a named, decorative text: not a Tab
    // stop.
    let preview = shell.until("the preview card", || shell.find_id_in(&dialog, "309"));
    assert_eq!(name(&preview), "Preview");
    assert!(
        !unsafe { preview.CurrentIsKeyboardFocusable() }.is_ok_and(|focusable| focusable.as_bool()),
        "the preview is not a Tab stop"
    );
    let focused_id = || {
        unsafe { shell.automation.GetFocusedElement() }
            .ok()
            .and_then(|element| unsafe { element.CurrentAutomationId() }.ok())
            .map(|id| id.to_string())
    };
    // Focus starts on the first list; Tab visits every control in order and
    // wraps around.
    shell.until("focus on the Color theme list", || {
        (focused_id().as_deref() == Some("301")).then_some(())
    });
    for (id, _, wanted) in controls.iter().skip(1).chain(controls.iter().take(1)) {
        send_chord_to(shell.shell.id(), &[VK_TAB]);
        shell.until(&format!("Tab to {wanted:?}"), || {
            (focused_id().as_deref() == Some(*id)).then_some(())
        });
    }
    // Tab to Text size, choose the next size (110%) and press Enter (OK).
    send_chord_to(shell.shell.id(), &[VK_TAB]);
    send_chord_to(shell.shell.id(), &[VK_TAB]);
    shell.until("focus on the Text size list", || {
        (focused_id().as_deref() == Some("303")).then_some(())
    });
    send_chord_to(shell.shell.id(), &[VK_DOWN]);
    send_chord_to(shell.shell.id(), &[VK_RETURN]);
    let saved = shell.until("the saved text size", || {
        read_settings(&shell.shell).filter(|settings| settings.reading.text_size_percent == 110)
    });
    assert_eq!(
        saved.reading,
        marknexia_core::reading::ReadingPreferences {
            text_size_percent: 110,
            ..marknexia_core::reading::ReadingPreferences::default()
        }
    );
    assert!(shell.find_dialog("Reading preferences").is_none());
}

// ---------------------------------------------------------------------------
// RS-6 to RS-8: session restore (Rust edition only).
// ---------------------------------------------------------------------------

const MENU_RESTORE_TABS: usize = 2123;

fn reading_state(shell: &ShellProcess) -> Option<marknexia_core::reading_state::ReadingState> {
    let bytes = std::fs::read(shell.reading_state_path()).ok()?;
    marknexia_core::reading_state::ReadingState::parse(&bytes).ok()
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn saved_tabs_are_restored_missing_files_reported_and_the_session_saved() {
    let folder = TempFolder::new("session");
    let kept = folder.0.join("kept.md");
    let second = folder.0.join("second.md");
    let gone = folder.0.join("gone.md");
    std::fs::write(&kept, "# Kept\n\nText.\n").expect("write kept.md");
    std::fs::write(&second, "# Second\n\nText.\n").expect("write second.md");
    let state = format!(
        r#"{{"version": 1, "restoreTabs": true,
            "session": {{"active": 2, "tabs": [{{"path": {}}}, {{"path": {}}}, {{"path": {}}}]}},
            "documents": []}}"#,
        json_string(&kept.to_string_lossy()),
        json_string(&gone.to_string_lossy()),
        json_string(&second.to_string_lossy()),
    );
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let executable = std::env::var_os("MARKNEXIA_SHELL_EXE").expect("MARKNEXIA_SHELL_EXE");
    let process = ShellProcess::launch_with_reading_state(&executable, &[], state.as_bytes());
    let hwnd = wait_for("the launched shell HWND", || {
        find_shell_window(process.id())
    });
    let apartment = Apartment::enter();
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("CUIAutomation");
    let root = shell_support::element_from_handle(&automation, hwnd);
    let shell = Launched {
        root,
        automation,
        _apartment: apartment,
        hwnd,
        shell: process,
    };

    // The existing files open in their saved order; the first replaces
    // the start page. The missing file is skipped and reported.
    let second_tab = shell.until("the restored tabs", || {
        shell.find(UIA_TabItemControlTypeId, "kept.md")?;
        shell.find(UIA_TabItemControlTypeId, "second.md")
    });
    shell.wait_diagnostic(
        "Informational: 1 saved tab was not restored: its file is missing or could not be reached.",
    );
    assert!(shell.find(UIA_TabItemControlTypeId, "Welcome").is_none());
    assert!(shell.find(UIA_TabItemControlTypeId, "gone.md").is_none());
    // The saved active tab is selected.
    shell.until("the saved active tab to be selected", || {
        let pattern: IUIAutomationSelectionItemPattern =
            unsafe { second_tab.GetCurrentPattern(UIA_SelectionItemPatternId) }
                .ok()?
                .cast()
                .ok()?;
        unsafe { pattern.CurrentIsSelected() }
            .ok()?
            .as_bool()
            .then_some(())
    });

    // Settings > Restore open tabs at start: off is saved at once and
    // clears the saved session; on again is announced too.
    shell.post_command(MENU_RESTORE_TABS);
    shell.wait_diagnostic("Informational: Open tabs will not be restored at the next start.");
    let saved = reading_state(&shell.shell).expect("the reading state is saved at once");
    assert!(!saved.restore_tabs());
    assert!(saved.session().is_empty());
    shell.post_command(MENU_RESTORE_TABS);
    shell.wait_diagnostic("Informational: Open tabs will be restored at the next start.");

    // Closing saves the open tabs in order, with the active one.
    unsafe { PostMessageW(Some(shell.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
        .expect("post WM_CLOSE");
    let saved = shell.until("the saved session", || {
        reading_state(&shell.shell).filter(|state| state.session().tabs().len() == 2)
    });
    assert!(saved.restore_tabs());
    let paths: Vec<&str> = saved
        .session()
        .tabs()
        .iter()
        .map(marknexia_core::reading_state::SessionTab::path)
        .collect();
    assert_eq!(paths, [kept.to_string_lossy(), second.to_string_lossy()]);
    assert_eq!(saved.session().active(), Some(1));
    // Both documents were recorded as opened.
    assert!(saved.last_opened(&kept.to_string_lossy()).is_some());
    assert!(saved.last_opened(&second.to_string_lossy()).is_some());
}

/// The names of the shell's menu items anywhere on the desktop (the open
/// popups' items included).
fn shell_menu_item_names(shell: &Launched) -> Vec<String> {
    let Ok(root) = (unsafe { shell.automation.GetRootElement() }) else {
        return Vec::new();
    };
    shell
        .find_all(
            &root,
            windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
            false,
        )
        .iter()
        .filter(|item| {
            unsafe { item.CurrentProcessId() }.is_ok_and(|id| id as u32 == shell.shell.id())
        })
        .map(name)
        .collect()
}

// UI revamp P6a (spec 5.4, UI-36): with `UseMenuStrip` on, the native menu
// bar is gone and the command bar's menu strip is a UIA MenuBar whose four
// items open the same popups through ExpandCollapse and from the keyboard
// (Alt+H, Left across popups, Esc, F10).
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn menu_strip_opens_every_menu_with_mouse_and_keyboard() {
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{VK_ESCAPE, VK_F10, VK_H},
        WindowsAndMessaging::GetMenu,
    };
    let shell = launch(&[], Some(b"{\"SchemaVersion\": 2, \"UseMenuStrip\": true}"));
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.until("the native menu bar to be removed", || {
        unsafe { GetMenu(shell.hwnd) }.is_invalid().then_some(())
    });
    let strip = shell.wait_id("2070", UIA_MenuBarControlTypeId, "Application");
    let items: Vec<(String, String)> = shell
        .find_all(
            &strip,
            windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId,
            true,
        )
        .iter()
        .map(|item| {
            let key = unsafe { item.CurrentAccessKey() }
                .map(|key| key.to_string())
                .unwrap_or_default();
            (name(item), key)
        })
        .collect();
    let expected: Vec<(String, String)> = [
        ("File", "Alt+F"),
        ("View", "Alt+V"),
        ("Settings", "Alt+S"),
        ("Help", "Alt+H"),
    ]
    .iter()
    .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
    .collect();
    assert_eq!(items, expected);
    // ExpandCollapse opens each popup (the same items as the menu bar).
    for (menu, sentinel) in [
        ("File", "Library folders"),
        ("View", "Interface zoom"),
        ("Settings", "Restore open tabs at start"),
        ("Help", "About Marknexia"),
    ] {
        let names = open_menu_items(&shell, menu, sentinel);
        assert!(
            names.iter().any(|item| item == sentinel),
            "{menu}: {names:?}"
        );
    }
    shell.until("every popup to close", || {
        (!shell_menu_item_names(&shell)
            .iter()
            .any(|item| item == "About Marknexia" || item == "Restore open tabs at start"))
        .then_some(())
    });
    // Keyboard: Alt+H opens Help, Left moves to Settings, Esc closes.
    assert!(
        shell.activate(),
        "the shell must own the foreground to send keys"
    );
    send_chord_to(shell.shell.id(), &[VK_MENU, VK_H]);
    shell.until("Alt+H to open Help", || {
        shell_menu_item_names(&shell)
            .iter()
            .any(|item| item == "About Marknexia")
            .then_some(())
    });
    send_chord_to(shell.shell.id(), &[VK_LEFT]);
    shell.until("Left to move to the Settings popup", || {
        let names = shell_menu_item_names(&shell);
        (names
            .iter()
            .any(|item| item == "Restore open tabs at start")
            && !names.iter().any(|item| item == "About Marknexia"))
        .then_some(())
    });
    send_chord_to(shell.shell.id(), &[VK_ESCAPE]);
    shell.until("Esc to close the popup", || {
        (!shell_menu_item_names(&shell)
            .iter()
            .any(|item| item == "Restore open tabs at start"))
        .then_some(())
    });
    // F10: menu mode, "File" has keyboard focus; F10 again leaves it and
    // focus returns. The runner's Alt unlock (`activate_attempt`) is an Alt
    // tap, which itself enters menu mode (CI showed focus already on the
    // strip's "Help" before F10, so F10 left menu mode): start from a known
    // control, Toggle sidebar.
    let toggle = shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let focused_name = || {
        let focused = unsafe { shell.automation.GetFocusedElement() }.ok()?;
        let kind = unsafe { focused.CurrentControlType() }.ok()?;
        Some((kind, name(&focused)))
    };
    // Activate first: a lost foreground is recovered with an Alt tap.
    assert!(
        shell.activate(),
        "the shell must own the foreground to send keys"
    );
    unsafe { toggle.SetFocus() }.expect("focus Toggle sidebar");
    shell.until("Toggle sidebar to have focus", || {
        focused_name()
            .filter(|(kind, name)| *kind == UIA_ButtonControlTypeId && name == "Toggle sidebar")
            .map(|_| ())
    });
    if let Some((_, before)) = focused_name() {
        eprintln!("before F10: focus on {before:?}");
    }
    send_chord_to(shell.shell.id(), &[VK_F10]);
    shell.until("F10 to focus File", || {
        focused_name()
            .filter(|(kind, name)| {
                *kind == windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId
                    && name == "File"
            })
            .map(|_| ())
    });
    send_chord_to(shell.shell.id(), &[VK_ESCAPE]);
    shell.until("Esc to return focus to Toggle sidebar", || {
        focused_name()
            .filter(|(kind, name)| *kind == UIA_ButtonControlTypeId && name == "Toggle sidebar")
            .map(|_| ())
    });
}

// UI revamp P6b (spec 4.1 and 5.1, UI-39 to UI-42): with `UseIntegratedFrame`
// on (Windows 11, no high contrast) the system caption and the native menu
// bar are gone; a 44-DIP title band at the top of the client area holds the
// document tabs and the caption buttons. The non-client hit test answers
// HTMINBUTTON, HTMAXBUTTON (snap layouts) and HTCLOSE on the buttons,
// HTCAPTION on the drag area and HTTOP on the top edge; UI Automation sees
// the caption buttons through the system title bar; a maximized window
// does not overhang its monitor.
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn integrated_frame_has_a_title_band_with_tabs_and_caption_buttons() {
    use windows::Win32::{
        Foundation::{LPARAM, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{
            GetMenu, GetWindowRect, IsZoomed, SC_MAXIMIZE, SC_RESTORE, SendMessageW, WM_NCHITTEST,
            WM_SYSCOMMAND,
        },
    };
    let build = shell_support::windows_build();
    if build < 22000 {
        eprintln!("SKIPPED: the integrated frame needs Windows 11; this is build {build}");
        return;
    }
    let shell = launch(&[], Some(shell_support::INTEGRATED_FRAME_SETTINGS));
    let toggle = shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.until("the native menu bar to be removed", || {
        unsafe { GetMenu(shell.hwnd) }.is_invalid().then_some(())
    });
    shell.wait_id("2070", UIA_MenuBarControlTypeId, "Application");
    // No system caption: the client area starts at the window's top edge.
    let window_top = || {
        let mut window = RECT::default();
        unsafe { GetWindowRect(shell.hwnd, &mut window) }.expect("window rectangle");
        window.top
    };
    shell.until("the caption to leave the non-client area", || {
        (shell.client_screen().top - window_top() <= 1).then_some(())
    });
    let client = shell.client_screen();
    let band = shell.dip_px(44.0) as i32;
    let px = |dip: i32| shell.dip_px(f64::from(dip)) as i32;
    // The tabs are in the band, right of the brand; the command bar is
    // under the band.
    let tabs = shell.wait_id("1002", UIA_TabControlTypeId, "Document tabs");
    let strip = bounds(&tabs);
    assert!(
        strip.top >= client.top && strip.bottom <= client.top + band + 1,
        "the tab strip {strip:?} must be inside the {band}-px band of {client:?}"
    );
    assert!(
        strip.left >= client.left + px(40),
        "the brand comes first: {strip:?}"
    );
    let toggle_rect = bounds(&toggle);
    assert!(
        toggle_rect.top >= client.top + band - 1,
        "Toggle sidebar {toggle_rect:?} must be under the band"
    );
    // The non-client hit test of the band.
    let hit = |x: i32, y: i32| {
        let packed = ((y as u32 & 0xffff) << 16) | (x as u32 & 0xffff);
        unsafe {
            SendMessageW(
                shell.hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(LPARAM(packed as i32 as isize)),
            )
        }
        .0
    };
    let middle = client.top + band / 2;
    let checks = [
        ("Close", client.right - px(23), middle, 20),
        ("Maximize", client.right - px(69), middle, 9),
        ("Minimize", client.right - px(115), middle, 8),
        ("drag area", client.right - px(138) - px(24), middle, 2),
        (
            "top edge",
            (client.left + client.right) / 2,
            client.top + 1,
            12,
        ),
        (
            "command bar",
            (toggle_rect.left + toggle_rect.right) / 2,
            (toggle_rect.top + toggle_rect.bottom) / 2,
            1,
        ),
    ];
    for (what, x, y, expected) in checks {
        assert_eq!(
            hit(x, y),
            expected,
            "WM_NCHITTEST on the {what} at ({x}, {y})"
        );
    }
    // UI Automation: the system title bar exposes the caption buttons with
    // the band's bounds (WM_GETTITLEBARINFOEX).
    let title_bar = shell.until("the system title bar in UIA", || {
        shell
            .find_all(
                &shell.root,
                windows::Win32::UI::Accessibility::UIA_TitleBarControlTypeId,
                true,
            )
            .into_iter()
            .next()
    });
    for wanted in ["Minimize", "Maximize", "Close"] {
        let button = shell.until(&format!("the {wanted} caption button in UIA"), || {
            shell
                .find_all(&title_bar, UIA_ButtonControlTypeId, false)
                .into_iter()
                .find(|element| name(element) == wanted)
        });
        let rect = bounds(&button);
        assert!(
            rect.top >= client.top - 1
                && rect.bottom <= client.top + band + 1
                && rect.right <= client.right + 1
                && rect.left >= client.right - px(138) - 1,
            "the {wanted} button {rect:?} must be the painted one in the band of {client:?}"
        );
    }
    // Maximized: the band starts at the monitor's top edge (no overhang,
    // no gap) and the client stays on the monitor.
    unsafe {
        SendMessageW(
            shell.hwnd,
            WM_SYSCOMMAND,
            Some(WPARAM(SC_MAXIMIZE as usize)),
            Some(LPARAM(0)),
        )
    };
    shell.until("the window to maximize", || {
        unsafe { IsZoomed(shell.hwnd) }.as_bool().then_some(())
    });
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    assert!(
        unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(shell.hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
        }
        .as_bool()
    );
    let work = monitor.rcWork;
    let maximized = shell.until("the maximized layout", || {
        let client = shell.client_screen();
        (client.top >= work.top && client.top <= work.top + 1).then_some(client)
    });
    assert!(
        maximized.left >= work.left
            && maximized.right <= work.right
            && maximized.bottom <= work.bottom,
        "the maximized client {maximized:?} must stay in the work area {work:?}"
    );
    // The very top pixel above Close is Close (no resize border).
    assert_eq!(hit(maximized.right - 2, maximized.top), 20);
    unsafe {
        SendMessageW(
            shell.hwnd,
            WM_SYSCOMMAND,
            Some(WPARAM(SC_RESTORE as usize)),
            Some(LPARAM(0)),
        )
    };
    shell.until("the window to restore", || {
        (!unsafe { IsZoomed(shell.hwnd) }.as_bool()).then_some(())
    });
}

// UI revamp P6c (spec 5.1 techniques 4 and 5, UI-44 to UI-48): the title
// band shows Mica through the extended frame when every condition holds,
// else it keeps the opaque P6b look. CI runners may have no GPU (WARP) or
// no backdrop, so either mode is accepted, but the reported mode must be
// consistent with the tab strip window and the system state, and the tab
// strip must keep its UIA tabs, bounds and hit tests.

/// The shell's `MarknexiaBandMode` (1 opaque, 2 Mica) and
/// `MarknexiaBandSurface` (1 none, 2 hardware, 3 WARP) properties; `None`
/// when the shell never set them (the integrated frame is impossible).
fn band_properties(hwnd: HWND) -> (Option<usize>, Option<usize>) {
    use windows::Win32::UI::WindowsAndMessaging::GetPropW;
    let read = |name: windows::core::PCWSTR| {
        let value = unsafe { GetPropW(hwnd, name) };
        (!value.is_invalid()).then_some(value.0 as usize)
    };
    (
        read(windows::core::w!("MarknexiaBandMode")),
        read(windows::core::w!("MarknexiaBandSurface")),
    )
}

/// The tab strip child and whether it was made with
/// `WS_EX_NOREDIRECTIONBITMAP` (the DirectComposition strip).
fn composited_strip(hwnd: HWND) -> (HWND, bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_NOREDIRECTIONBITMAP,
    };
    let strip = unsafe {
        FindWindowExW(
            Some(hwnd),
            None,
            windows::core::w!("MarknexiaRustTabStrip"),
            None,
        )
    }
    .expect("MarknexiaRustTabStrip child");
    let style = unsafe { GetWindowLongPtrW(strip, GWL_EXSTYLE) } as u32;
    (strip, style & WS_EX_NOREDIRECTIONBITMAP.0 != 0)
}

/// Windows "Transparency effects" (on when the value is absent).
fn transparency_effects_on() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value = 1_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_err() || value != 0
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn integrated_frame_band_mode_is_consistent_and_keeps_the_tabs() {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        Graphics::Gdi::{RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow},
        UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_REMOTESESSION, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
            SendMessageW, WM_NCHITTEST, WM_NULL,
        },
    };
    let build = shell_support::windows_build();
    if build < 22000 {
        eprintln!("SKIPPED: the integrated frame needs Windows 11; this is build {build}");
        return;
    }
    let shell = launch(&[], Some(shell_support::INTEGRATED_FRAME_SETTINGS));
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    let (mode, surface) = shell.until("the band mode property", || {
        let (mode, surface) = band_properties(shell.hwnd);
        Some((mode?, surface?))
    });
    let (strip, composited) = composited_strip(shell.hwnd);
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    let transparency = transparency_effects_on();
    eprintln!(
        "build {build}: band mode {mode} (1 opaque, 2 Mica), surface {surface} (1 none, \
         2 hardware, 3 WARP), strip composited {composited}, transparency {transparency}, \
         remote {remote}"
    );
    assert!(matches!(mode, 1 | 2), "band mode {mode}");
    assert!(matches!(surface, 1..=3), "band surface {surface}");
    // The composition strip exists only from build 22621 (the backdrop).
    if build < 22621 {
        assert!(!composited, "no DirectComposition strip below build 22621");
        assert_eq!(mode, 1, "no Mica below build 22621");
    }
    // A working surface means the strip was made for composition.
    if surface != 1 {
        assert!(
            composited,
            "a composition surface without the composited strip"
        );
    }
    if !composited {
        assert_eq!(surface, 1, "the redirected strip reports a surface");
        assert_eq!(mode, 1, "Mica without the composited strip");
    }
    if mode == 2 {
        assert!(surface != 1, "Mica without a composition surface");
        assert!(transparency, "Mica with transparency effects off");
        assert!(!remote, "Mica in a remote session");
    }
    // The tabs keep their UIA elements and lie in the band.
    let client = shell.client_screen();
    let band = shell.dip_px(44.0) as i32;
    let tabs = shell.wait_id("1002", UIA_TabControlTypeId, "Document tabs");
    let items = shell.until("a TabItem in the band", || {
        let items = shell.find_all(&tabs, UIA_TabItemControlTypeId, true);
        (!items.is_empty()).then_some(items)
    });
    for item in &items {
        let rect = bounds(item);
        assert!(
            rect.top >= client.top - 1 && rect.bottom <= client.top + band + 1,
            "TabItem {rect:?} must be in the {band}-px band of {client:?}"
        );
    }
    // A forced repaint of the band and its children (the composited strip
    // presents again) leaves the shell responsive.
    unsafe {
        let _ = RedrawWindow(
            Some(shell.hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
        let _ = RedrawWindow(Some(strip), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
    let mut reply = 0_usize;
    let answered = unsafe {
        SendMessageTimeoutW(
            shell.hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut reply),
        )
    };
    assert_ne!(answered.0, 0, "the shell answers after the repaint");
    // The hit tests are unchanged: Close, the drag area right of the tabs.
    let hit = |x: i32, y: i32| {
        let packed = ((y as u32 & 0xffff) << 16) | (x as u32 & 0xffff);
        unsafe {
            SendMessageW(
                shell.hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(LPARAM(packed as i32 as isize)),
            )
        }
        .0
    };
    let px = |dip: i32| shell.dip_px(f64::from(dip)) as i32;
    let middle = client.top + band / 2;
    assert_eq!(hit(client.right - px(23), middle), 20, "Close");
    assert_eq!(
        hit(client.right - px(138) - px(24), middle),
        2,
        "the drag area"
    );
    // The mode is still reported (no crash, no lost state).
    let (again, _) = band_properties(shell.hwnd);
    assert!(matches!(again, Some(1 | 2)), "band mode after the repaint");
}

/// With `UseIntegratedFrame` off (the default) nothing of phase 6c runs:
/// no band properties, and the tab strip is the ordinary redirected
/// window (no DirectComposition).
#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn default_frame_makes_no_composition_strip() {
    let shell = launch(&[], None);
    shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar");
    shell.wait_id("1002", UIA_TabControlTypeId, "Document tabs");
    let (_, composited) = composited_strip(shell.hwnd);
    assert!(!composited, "the default tab strip must stay redirected");
    assert_eq!(
        band_properties(shell.hwnd),
        (None, None),
        "the default frame must not decide a band mode"
    );
}

// UI revamp P8 (D-4, UI-56): the "Open file in new tab" button after the
// last tab. It is a Button child of the tab strip's UIA tree with its own
// AutomationId, and Invoke runs the Ctrl+T command (the file picker).

/// `MENU_FAVORITE` in `window/chrome/bookmarks.rs`, `MENU_SIDE_BY_SIDE`
/// in `window/split.rs`.
const MENU_FAVORITE: usize = 2105;
const MENU_SIDE_BY_SIDE: usize = 2180;

/// The file picker of the shell process: a top-level `#32770` window
/// owned by the shell window.
fn open_dialogs(shell: &Launched) -> Vec<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_OWNER, GetWindow};
    top_level_windows("#32770")
        .into_iter()
        .filter(|dialog| {
            unsafe { GetWindow(*dialog, GW_OWNER) }.is_ok_and(|owner| owner == shell.hwnd)
        })
        .collect()
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_new_tab_button_follows_the_tabs_and_opens_the_file_picker() {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str()], None);
    let tabs = shell.wait_id("1002", UIA_TabControlTypeId, "Document tabs");
    let button = shell.wait_id("2079", UIA_ButtonControlTypeId, "Open file in new tab");
    assert!(is_enabled(&button) && is_onscreen(&button));
    assert!(
        unsafe { button.CurrentIsKeyboardFocusable() }.is_ok_and(|focusable| focusable.as_bool()),
        "the new-tab button is a Tab stop"
    );
    // A child of the tab strip, right after the last tab, inside the strip.
    let items = shell.find_all(&tabs, UIA_TabItemControlTypeId, true);
    let last = bounds(items.last().expect("a tab"));
    let face = bounds(&button);
    let strip = bounds(&tabs);
    assert!(
        face.left >= last.right - 1 && face.left <= last.right + shell.dip_px(16.0) as i32,
        "the button {face:?} follows the last tab {last:?}"
    );
    assert!(
        face.right <= strip.right + 1 && face.top >= strip.top - 1,
        "the button {face:?} is in the strip {strip:?}"
    );
    assert!(
        f64::from(face.right - face.left) >= shell.dip_px(32.0) - 1.0,
        "the button {face:?} keeps its 32-DIP face"
    );
    // Invoke runs the Ctrl+T command: the file picker opens. It is closed
    // again without opening a file.
    assert!(open_dialogs(&shell).is_empty(), "no file picker before");
    invoke(&button);
    let dialog = shell.until("the file picker", || {
        open_dialogs(&shell).into_iter().next()
    });
    let _ = unsafe { PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    shell.until("the file picker to close", || {
        open_dialogs(&shell).is_empty().then_some(())
    });
    assert_eq!(
        shell.find_all(&tabs, UIA_TabItemControlTypeId, true).len(),
        items.len(),
        "a cancelled picker opens no tab"
    );
}

// UI revamp P8 (D-5, UI-57): the Favorite document and Side by side
// toggles at the right end of the document header. UIA Buttons with the
// Toggle pattern; their state follows the menu commands (Ctrl+D and
// Ctrl+\ run the same commands).

fn toggle_state(element: &IUIAutomationElement) -> Option<bool> {
    use windows::Win32::UI::Accessibility::{
        IUIAutomationTogglePattern, ToggleState_Off, ToggleState_On, UIA_TogglePatternId,
    };
    let pattern: IUIAutomationTogglePattern =
        unsafe { element.GetCurrentPattern(UIA_TogglePatternId) }
            .ok()?
            .cast()
            .ok()?;
    match unsafe { pattern.CurrentToggleState() }.ok()? {
        state if state == ToggleState_On => Some(true),
        state if state == ToggleState_Off => Some(false),
        _ => None,
    }
}

fn toggle(element: &IUIAutomationElement) {
    use windows::Win32::UI::Accessibility::{IUIAutomationTogglePattern, UIA_TogglePatternId};
    let pattern: IUIAutomationTogglePattern =
        unsafe { element.GetCurrentPattern(UIA_TogglePatternId) }
            .expect("Toggle pattern")
            .cast()
            .expect("Toggle interface");
    unsafe { pattern.Toggle() }.expect("Toggle");
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn the_header_toggles_are_named_and_follow_the_menu_commands() {
    let folder = TempFolder::new("toggles");
    let document = folder.0.join("toggles.md");
    std::fs::write(&document, "# Toggles\n\nText.\n").expect("write the document");
    let shell = launch(&[document.as_os_str()], None);
    let favorite = shell.wait_id("2068", UIA_ButtonControlTypeId, "Favorite document");
    let side = shell.wait_id("2069", UIA_ButtonControlTypeId, "Side by side");
    let row_target = shell.dip_px(ROW_DIP) - 1.0;
    for button in [&favorite, &side] {
        assert!(is_onscreen(button), "{:?} is shown", name(button));
        let rect = bounds(button);
        assert!(
            f64::from(rect.right - rect.left) >= row_target,
            "{:?} {rect:?} has a 36-DIP target",
            name(button)
        );
    }
    // The toggles are at the right end: after the document name.
    if let Some(document_name) = shell.find_id("2067") {
        assert!(bounds(&document_name).right <= bounds(&favorite).left + 1);
    }
    assert!(bounds(&favorite).right <= bounds(&side).left + 1);

    shell.until("Favorite document off", || {
        (toggle_state(&favorite) == Some(false)).then_some(())
    });
    // The toggle runs the menu command: the document is a favorite.
    toggle(&favorite);
    shell.until("Favorite document on", || {
        (toggle_state(&favorite) == Some(true)).then_some(())
    });
    // The menu item (the Ctrl+D command) turns it off again.
    shell.post_command(MENU_FAVORITE);
    shell.until("Favorite document off after the menu command", || {
        (toggle_state(&favorite) == Some(false)).then_some(())
    });

    assert_eq!(toggle_state(&side), Some(false));
    shell.post_command(MENU_SIDE_BY_SIDE);
    shell.until("Side by side on after the menu command", || {
        (toggle_state(&side) == Some(true)).then_some(())
    });
    toggle(&side);
    shell.until("Side by side off after the toggle", || {
        (toggle_state(&side) == Some(false)).then_some(())
    });
}

// UI revamp P8 (spec 3.9, UI-58): with Windows client-area animations off,
// the chrome changes state at once. The shell marks a window whose
// animation clock runs with the `MarknexiaMotion` property; with
// animations off no window may get it. The test turns the system setting
// off only on a GitHub Actions runner (`GITHUB_ACTIONS`) and restores it.

/// Restores the client-area animation setting on drop.
struct ClientAreaAnimation(bool);

impl ClientAreaAnimation {
    fn current() -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };
        let mut enabled = windows::core::BOOL(1);
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut enabled as *mut windows::core::BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        enabled.as_bool()
    }

    fn set(enabled: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_SETCLIENTAREAANIMATION, SPIF_SENDCHANGE, SystemParametersInfoW,
        };
        // SPI_SETCLIENTAREAANIMATION takes the BOOL in the pointer value.
        unsafe {
            SystemParametersInfoW(
                SPI_SETCLIENTAREAANIMATION,
                0,
                Some(usize::from(enabled) as *mut std::ffi::c_void),
                SPIF_SENDCHANGE,
            )
        }
        .expect("set SPI_SETCLIENTAREAANIMATION");
    }

    fn turn_off() -> Self {
        let saved = Self(Self::current());
        Self::set(false);
        saved
    }
}

impl Drop for ClientAreaAnimation {
    fn drop(&mut self) {
        Self::set(self.0);
    }
}

fn in_motion(window: HWND) -> bool {
    use windows::{Win32::UI::WindowsAndMessaging::GetPropW, core::w};
    !unsafe { GetPropW(window, w!("MarknexiaMotion")) }.is_invalid()
}

/// Watches `windows` for 400 ms; panics if any clock runs.
fn assert_no_motion(windows: &[HWND], what: &str) {
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        for window in windows {
            assert!(
                !in_motion(*window),
                "{what}: a transition ran on {window:?}"
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires MARKNEXIA_SHELL_EXE and a controlled interactive desktop"]
fn without_client_area_animation_the_chrome_changes_state_at_once() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        eprintln!("SKIPPED: changes a system setting; runs on GitHub Actions only");
        return;
    }
    let _restore = ClientAreaAnimation::turn_off();
    let folder = TempFolder::new("motion");
    let second = folder.0.join("second.md");
    std::fs::write(&second, "# Second\n\nText.\n").expect("write the document");
    let features = fixture("features.md");
    let shell = launch(&[features.as_os_str(), second.as_os_str()], None);
    let tabs = shell.wait_id("1002", UIA_TabControlTypeId, "Document tabs");
    let items = shell.until("two tabs", || {
        let items = shell.find_all(&tabs, UIA_TabItemControlTypeId, true);
        (items.len() == 2).then_some(items)
    });
    let strip = unsafe { tabs.CurrentNativeWindowHandle() }.expect("the tab strip window");
    let windows = [strip, shell.hwnd];
    // A tab switch: the thread is under the new tab at once.
    for item in items.iter().rev().chain(items.iter()) {
        let pattern: IUIAutomationSelectionItemPattern =
            unsafe { item.GetCurrentPattern(UIA_SelectionItemPatternId) }
                .expect("SelectionItem pattern")
                .cast()
                .expect("SelectionItem interface");
        unsafe { pattern.Select() }.expect("Select");
        shell.until("the tab to be selected", || is_selected(item).then_some(()));
        assert_no_motion(&windows, "tab switch");
    }
    // The find bar opens in its final height at once.
    invoke(&shell.wait_id("2008", UIA_ButtonControlTypeId, "Find in document"));
    shell.until("the find box", || {
        shell.find_id("1004").filter(is_onscreen).map(drop)
    });
    assert_no_motion(&windows, "find bar reveal");
    // The sidebar hides at once.
    invoke(&shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar"));
    assert_no_motion(&windows, "sidebar hide");
    invoke(&shell.wait_id("2001", UIA_ButtonControlTypeId, "Toggle sidebar"));
    assert_no_motion(&windows, "sidebar show");
}
