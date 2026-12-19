//! Modal dialogs: the folder picker (.NET `FolderPicker`), the About and
//! Help dialogs (.NET `ContentDialog` with a Close button), and the
//! troubleshooting and software components dialogs (.NET `ContentDialog`
//! with extra buttons). Every caller holds no `AppState` borrow: each
//! dialog runs a nested modal loop.
//!
//! The troubleshooting and software components dialogs are system dialog
//! boxes built from an in-memory template: native keyboard handling (Tab,
//! Enter, Esc), UI Automation names from the control texts, system colors
//! (high contrast included), and 36-DIP buttons (owner decision D-3). Every
//! template dialog gets the shared look of `dialog_look` (UI revamp P7).

use std::{cell::Cell, ffi::c_void, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::SetFocus,
            Shell::{
                FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
                IFileOpenDialog, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                DLGTEMPLATE, DialogBoxIndirectParamW, EndDialog, GetDlgItem, GetWindowTextW,
                MB_ICONINFORMATION, MB_OK, MessageBoxW, SendMessageW, SetWindowTextW, WM_COMMAND,
                WM_HELP, WM_INITDIALOG,
            },
        },
    },
    core::{Error, HSTRING},
};

use super::dialog_look::{Host, LookSpec, TextRole, host_proc};
use crate::chrome_model::{
    ABOUT_TITLE, COPY_DIAGNOSTICS_BUTTON, HELP_TITLE, OPEN_DATA_FOLDER_BUTTON, SBOM_COPY_BUTTON,
    SBOM_INTRO, SBOM_LIST_NAME, SBOM_TITLE, TROUBLESHOOTING_DATA_TEXT, TROUBLESHOOTING_HEADING,
    TROUBLESHOOTING_TEXT, TROUBLESHOOTING_TITLE, about_text, help_text,
};
use crate::help::HelpContext;

/// The common item dialog in folder mode. Cancel returns `None`.
pub(super) fn pick_folder(owner: HWND) -> Result<Option<PathBuf>, Error> {
    const CANCELLED: i32 = 0x8007_04C7_u32 as i32;
    // SAFETY: runs on the shell's UI thread inside the STA the shell keeps
    // for its lifetime (without it, CoCreateInstance fails and the error is
    // reported). Interfaces are released on drop and the display name is
    // freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        if let Err(error) = dialog.Show(Some(owner)) {
            return if error.code().0 == CANCELLED {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = name.to_string();
        CoTaskMemFree(Some(name.0 as *const c_void));
        Ok(text.ok().map(PathBuf::from))
    }
}

pub(super) fn show_help(owner: HWND) {
    message(owner, HELP_TITLE, &help_text());
}

/// About Marknexia (UI-11, UI-53): the brand symbol (64 DIPs, painted as
/// vectors so it is crisp at every DPI), the wordmark "Marknexia", under it
/// the tagline "Read. Explore. Understand." (D-8: it left the command bar),
/// the description, the version and the feature line, and a Close button.
/// A template dialog with the shared look; if it cannot be shown, the
/// system message box shows the same text.
pub(super) fn show_about(owner: HWND) {
    let text = about_text(env!("CARGO_PKG_VERSION"));
    let shown = about_template(&text)
        .and_then(|template| {
            // SAFETY: `about_proc` takes no parameter.
            unsafe { template.run_with(owner, Some(about_proc), 0) }
        })
        .is_some();
    if !shown {
        message(owner, ABOUT_TITLE, &text);
    }
}

/// Static text ids of the About dialog (their AutomationIds).
const ID_ABOUT_NAME: u16 = 110;
const ID_ABOUT_TAGLINE: u16 = 111;
const ID_ABOUT_DESCRIPTION: u16 = 112;
const ID_ABOUT_VERSION: u16 = 113;
const ID_ABOUT_FEATURES: u16 = 114;

/// The About lines of `about_text`: name, tagline, description, version
/// and features (the blank line dropped). `None` when the text has another
/// shape.
fn about_lines(text: &str) -> Option<[&str; 5]> {
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    <[&str; 5]>::try_from(lines).ok()
}

/// The About dialog: the symbol at the left, the texts at its right, the
/// Close button in the footer band.
fn about_template(text: &str) -> Option<Template> {
    let [name, tagline, description, version, features] = about_lines(text)?;
    let mut template = Template::new(ABOUT_TITLE, 232, 112);
    template.symbol(12, 12, 64);
    let texts = [
        (ID_ABOUT_NAME, 10, 16, name),
        (ID_ABOUT_TAGLINE, 28, 10, tagline),
        (ID_ABOUT_DESCRIPTION, 44, 10, description),
        (ID_ABOUT_VERSION, 58, 10, version),
        (ID_ABOUT_FEATURES, 70, 10, features),
    ];
    for (id, y, height, line) in texts {
        template.item(STATIC, 60, y, 164, height, id, CLASS_STATIC, line);
    }
    template.role(ID_ABOUT_NAME, TextRole::Title);
    template.role(ID_ABOUT_TAGLINE, TextRole::Secondary);
    template.role(ID_ABOUT_FEATURES, TextRole::Secondary);
    template.item(
        DEFAULT_BUTTON,
        160,
        88,
        64,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    Some(template)
}

/// Closes the About dialog on Close, Enter or Esc. F1 does nothing, as in
/// the earlier task dialog.
unsafe extern "system" fn about_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    _lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => 1,
        WM_HELP => 1,
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            if (wparam.0 >> 16) & 0xFFFF == 0 && matches!(id, ID_PRIMARY | ID_CLOSE) {
                // SAFETY: ends this modal dialog.
                let _ = unsafe { EndDialog(dialog, ID_CLOSE as isize) };
                return 1;
            }
            0
        }
        _ => 0,
    }
}

/// .NET `CheckForUpdates_Click` "up to date" dialog.
pub(super) fn show_up_to_date(owner: HWND, text: &str) {
    message(owner, marknexia_update::check::UP_TO_DATE_TITLE, text);
}

/// .NET `CheckForUpdates_Click` "update available" dialog for an
/// installable portable update: "Download and restart" and "Later" (the
/// manifest has no release page, so there is no "Open release page").
/// `Some(true)` when the user chose to install; `None` if the dialog could
/// not be shown.
pub(super) fn show_update_available(owner: HWND, text: &str) -> Option<bool> {
    use marknexia_update::check::{AVAILABLE_TITLE, DOWNLOAD_AND_RESTART, LATER};
    set_dialog_context(HelpContext::Settings);
    let mut template = Template::new(AVAILABLE_TITLE, 260, 84);
    template.item(STATIC, 7, 7, 246, 40, 0xFFFF, CLASS_STATIC, text);
    template.item(
        BUTTON,
        86,
        52,
        92,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        DOWNLOAD_AND_RESTART,
    );
    template.item(
        DEFAULT_BUTTON,
        183,
        52,
        70,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        LATER,
    );
    template.run(owner, None).map(|result| result == 1)
}

/// A system message box: native keyboard, UIA and high-contrast support.
fn message(owner: HWND, title: &str, text: &str) {
    // SAFETY: the HSTRINGs outlive the modal call; `owner` is the live shell
    // window on this thread.
    let _ = unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            &HSTRING::from(title),
            MB_OK | MB_ICONINFORMATION,
        )
    };
}

/// Control ids in the template dialogs. The AutomationId of a dialog
/// control is its id.
pub(super) const ID_PRIMARY: u16 = 1;
pub(super) const ID_CLOSE: u16 = 2;
pub(super) const ID_SECONDARY: u16 = 100;
const ID_COMPONENTS: u16 = 101;
const ID_DETAILS: u16 = 102;
/// The Help button of a dialog (HELP-3). Its AutomationId is its id.
pub(super) const ID_HELP: u16 = 103;

thread_local! {
    /// The help page a dialog asked for when it closed (F1 or its Help
    /// button). The caller of the dialog opens it after the dialog is gone
    /// (`take_help_request`).
    static HELP_REQUEST: Cell<Option<HelpContext>> = const { Cell::new(None) };
    /// What `dialog_proc` opens for F1 and its Help button.
    static DIALOG_CONTEXT: Cell<HelpContext> = const { Cell::new(HelpContext::Settings) };
}

/// Asks for the help page of `context` and ends `dialog` with `result`
/// (the value that means "closed without a choice"). A modal dialog hides
/// the handbook tab, so the dialog closes first and the shell opens the
/// page next (HELP-3).
pub(super) fn request_help(dialog: HWND, context: HelpContext, result: isize) {
    HELP_REQUEST.with(|request| request.set(Some(context)));
    // SAFETY: ends this modal dialog.
    let _ = unsafe { EndDialog(dialog, result) };
}

/// The help request of the dialog that just closed, if it had one.
pub(super) fn take_help_request() -> Option<HelpContext> {
    HELP_REQUEST.with(Cell::take)
}

fn set_dialog_context(context: HelpContext) {
    DIALOG_CONTEXT.with(|current| current.set(context));
}

/// What the troubleshooting dialog's user chose (.NET
/// `ContentDialogResult`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Choice {
    Primary,
    Secondary,
    Close,
}

/// .NET `ShowSelfHelp_Click` dialog: "Copy diagnostics", "Open data
/// folder", "Close". `None` if the dialog could not be shown.
pub(super) fn show_troubleshooting(owner: HWND) -> Option<Choice> {
    set_dialog_context(HelpContext::Settings);
    let mut template = Template::new(TROUBLESHOOTING_TITLE, 300, 140);
    template.item(
        STATIC,
        7,
        7,
        286,
        10,
        0xFFFF,
        CLASS_STATIC,
        TROUBLESHOOTING_HEADING,
    );
    template.item(
        STATIC,
        7,
        20,
        286,
        50,
        0xFFFF,
        CLASS_STATIC,
        TROUBLESHOOTING_TEXT,
    );
    // The note on what the diagnostics hold, on a card (UI-49).
    template.card(7, 72, 286, 30);
    template.item(
        STATIC,
        12,
        74,
        276,
        26,
        0xFFFF,
        CLASS_STATIC,
        TROUBLESHOOTING_DATA_TEXT,
    );
    template.item(
        BUTTON,
        7,
        108,
        92,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        COPY_DIAGNOSTICS_BUTTON,
    );
    template.item(
        BUTTON,
        104,
        108,
        92,
        BUTTON_HEIGHT,
        ID_SECONDARY,
        CLASS_BUTTON,
        OPEN_DATA_FOLDER_BUTTON,
    );
    template.item(
        DEFAULT_BUTTON,
        201,
        108,
        92,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    match template.run(owner, None) {
        Some(1) => Some(Choice::Primary),
        Some(100) => Some(Choice::Secondary),
        Some(_) => Some(Choice::Close),
        None => None,
    }
}

/// .NET `ShowSbom_Click` dialog: the component list, "Copy SBOM" and
/// "Close". `Some(true)` when "Copy SBOM" was chosen; `None` if the dialog
/// could not be shown.
pub(super) fn show_sbom(owner: HWND, components: &[String]) -> Option<bool> {
    set_dialog_context(HelpContext::Settings);
    let mut template = Template::new(SBOM_TITLE, 300, 236);
    template.item(STATIC, 7, 7, 286, 18, 0xFFFF, CLASS_STATIC, SBOM_INTRO);
    // The list takes its accessible name from this label just before it
    // (.NET `AutomationProperties.Name` of the list).
    template.item(STATIC, 7, 29, 286, 9, 0xFFFF, CLASS_STATIC, SBOM_LIST_NAME);
    template.item(LIST, 7, 40, 286, 160, ID_COMPONENTS, CLASS_LISTBOX, "");
    template.item(
        BUTTON,
        126,
        204,
        80,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        SBOM_COPY_BUTTON,
    );
    template.item(
        DEFAULT_BUTTON,
        213,
        204,
        80,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    template
        .run(owner, Some(components))
        .map(|result| result == 1)
}

/// The Document details dialog: one read-only, selectable text with one
/// fact per line (`doc_details::detail_text`) and a Close button.
///
/// It is a system dialog box: Tab moves between the text and Close, Escape
/// and Enter close it, and system colors apply. The text control takes its
/// accessible name from the label before it, so a screen reader announces
/// "Details for <file>" and then reads the lines with the caret. Nothing in
/// it edits the document or the file.
pub(super) fn show_details(owner: HWND, file_name: &str, text: &str) {
    set_dialog_context(HelpContext::DocumentDetails);
    let mut template = Template::new("Document details", 320, 250);
    template.item(
        STATIC,
        7,
        7,
        306,
        10,
        0xFFFF,
        CLASS_STATIC,
        &format!("Details for {file_name}"),
    );
    template.item(
        READ_ONLY_TEXT,
        7,
        20,
        306,
        190,
        ID_DETAILS,
        CLASS_EDIT,
        text,
    );
    template.item(
        BUTTON,
        147,
        216,
        80,
        BUTTON_HEIGHT,
        ID_HELP,
        CLASS_BUTTON,
        "&Help",
    );
    template.item(
        DEFAULT_BUTTON,
        233,
        216,
        80,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Close",
    );
    let _ = template.run(owner, None);
}

/// What the user chose in the unsaved-changes question (EDIT-3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

/// Optional editing (EDIT-3): "Save", "Don't save" or "Cancel" before
/// unsaved changes would be lost. Escape and a failed dialog are Cancel.
pub(super) fn ask_unsaved(owner: HWND, text: &str) -> UnsavedChoice {
    set_dialog_context(HelpContext::Settings);
    let mut template = Template::new("Unsaved changes", 280, 84);
    template.item(STATIC, 7, 7, 266, 40, 0xFFFF, CLASS_STATIC, text);
    template.item(
        DEFAULT_BUTTON,
        58,
        52,
        70,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        "&Save",
    );
    template.item(
        BUTTON,
        133,
        52,
        70,
        BUTTON_HEIGHT,
        ID_SECONDARY,
        CLASS_BUTTON,
        "Do&n't save",
    );
    template.item(
        BUTTON,
        208,
        52,
        65,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Cancel",
    );
    match template.run(owner, None) {
        Some(1) => UnsavedChoice::Save,
        Some(100) => UnsavedChoice::Discard,
        _ => UnsavedChoice::Cancel,
    }
}

/// Optional editing (EDIT-4): the file changed on disk after the editor
/// read it. `true` only when the user chose to replace it; Cancel is the
/// default button.
pub(super) fn ask_overwrite(owner: HWND, text: &str) -> bool {
    set_dialog_context(HelpContext::Settings);
    let mut template = Template::new("File changed on disk", 280, 84);
    template.item(STATIC, 7, 7, 266, 40, 0xFFFF, CLASS_STATIC, text);
    template.item(
        BUTTON,
        118,
        52,
        90,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        "&Replace the file",
    );
    template.item(
        DEFAULT_BUTTON,
        213,
        52,
        60,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Cancel",
    );
    template.run(owner, None) == Some(1)
}

/// The name field of [`ask_name`]. Its AutomationId is its id.
const ID_NAME: u16 = 104;
/// `ES_AUTOHSCROLL`.
const ES_AUTOHSCROLL: u32 = 0x80;
/// `EM_LIMITTEXT`.
const EM_LIMITTEXT: u32 = 0x00C5;

thread_local! {
    /// The text that [`ask_name`] starts with, and the text it returns.
    static NAME_TEXT: std::cell::RefCell<(String, usize, Option<String>)> =
        const { std::cell::RefCell::new((String::new(), 0, None)) };
}

/// Optional editing (EDIT-10): asks for a file name. `label` names the
/// field (its accessible name); the field starts with `initial`, with its
/// first `selected` characters selected. `None` on Cancel.
pub(super) fn ask_name(
    owner: HWND,
    title: &str,
    label: &str,
    initial: &str,
    selected: usize,
) -> Option<String> {
    set_dialog_context(HelpContext::Settings);
    NAME_TEXT.with(|text| *text.borrow_mut() = (initial.to_owned(), selected, None));
    let mut template = Template::new(title, 260, 84);
    template.item(STATIC, 7, 7, 246, 18, 0xFFFF, CLASS_STATIC, label);
    template.item(
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL,
        7,
        27,
        246,
        14,
        ID_NAME,
        CLASS_EDIT,
        "",
    );
    template.item(
        DEFAULT_BUTTON,
        128,
        52,
        60,
        BUTTON_HEIGHT,
        ID_PRIMARY,
        CLASS_BUTTON,
        "OK",
    );
    template.item(
        BUTTON,
        193,
        52,
        60,
        BUTTON_HEIGHT,
        ID_CLOSE,
        CLASS_BUTTON,
        "Cancel",
    );
    // SAFETY: `name_proc` takes no parameter; its text is thread-local.
    let result = unsafe { template.run_with(owner, Some(name_proc), 0) };
    let typed = NAME_TEXT.with(|text| text.borrow_mut().2.take());
    (result == Some(1)).then_some(typed).flatten()
}

unsafe extern "system" fn name_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            if let Ok(field) = unsafe { GetDlgItem(Some(dialog), i32::from(ID_NAME)) } {
                let (initial, selected) =
                    NAME_TEXT.with(|text| (text.borrow().0.clone(), text.borrow().1));
                let text: Vec<u16> = initial.encode_utf16().chain(std::iter::once(0)).collect();
                let selected = initial
                    .chars()
                    .take(selected)
                    .map(char::len_utf16)
                    .sum::<usize>();
                // SAFETY: plain messages to this dialog's own edit; the text
                // buffer outlives the synchronous calls.
                unsafe {
                    SendMessageW(field, EM_LIMITTEXT, Some(WPARAM(255)), Some(LPARAM(0)));
                    let _ = SetWindowTextW(field, windows::core::PCWSTR(text.as_ptr()));
                    let _ = SetFocus(Some(field));
                    SendMessageW(
                        field,
                        EM_SETSEL,
                        Some(WPARAM(0)),
                        Some(LPARAM(selected as isize)),
                    );
                }
                // The focus is set: the dialog manager must not move it.
                return 0;
            }
            1
        }
        WM_COMMAND
            if (wparam.0 & 0xFFFF) as u16 == ID_PRIMARY && (wparam.0 >> 16) & 0xFFFF == 0 =>
        {
            if let Ok(field) = unsafe { GetDlgItem(Some(dialog), i32::from(ID_NAME)) } {
                let mut buffer = [0_u16; 300];
                // SAFETY: the buffer is writable for its full length.
                let length = unsafe { GetWindowTextW(field, &mut buffer) };
                let typed =
                    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0)]);
                NAME_TEXT.with(|text| text.borrow_mut().2 = Some(typed));
            }
            // SAFETY: ends this modal dialog.
            let _ = unsafe { EndDialog(dialog, 1) };
            1
        }
        // F1, Help and Cancel as in the other template dialogs.
        _ => unsafe { dialog_proc(dialog, message, wparam, lparam) },
    }
}

pub(super) const WS_CHILD: u32 = 0x4000_0000;
pub(super) const WS_VISIBLE: u32 = 0x1000_0000;
pub(super) const WS_TABSTOP: u32 = 0x0001_0000;
const WS_BORDER: u32 = 0x0080_0000;
pub(super) const WS_VSCROLL: u32 = 0x0020_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const DS_SETFONT: u32 = 0x40;
const DS_MODALFRAME: u32 = 0x80;
const DS_CENTER: u32 = 0x800;
const SS_NOPREFIX: u32 = 0x80;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
/// `EM_SETSEL`: select a range of an edit control (0, 0 is the caret at the start).
const EM_SETSEL: u32 = 0x00B1;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_READONLY: u32 = 0x800;
const LB_ADDSTRING: u32 = 0x0180;
const LB_SETITEMHEIGHT: u32 = 0x01A0;
const LB_SETCURSEL: u32 = 0x0186;
const STATIC: u32 = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
pub(super) const BUTTON: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
pub(super) const DEFAULT_BUTTON: u32 = BUTTON | BS_DEFPUSHBUTTON;
const LIST: u32 =
    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WS_VSCROLL | LBS_NOINTEGRALHEIGHT;
const READ_ONLY_TEXT: u32 = WS_CHILD
    | WS_VISIBLE
    | WS_TABSTOP
    | WS_BORDER
    | WS_VSCROLL
    | ES_MULTILINE
    | ES_AUTOVSCROLL
    | ES_READONLY;
pub(super) const CLASS_BUTTON: u16 = 0x0080;
pub(super) const CLASS_STATIC: u16 = 0x0082;
const CLASS_LISTBOX: u16 = 0x0083;
const CLASS_EDIT: u16 = 0x0081;
/// The template slot of a push button, in dialog units: with Segoe UI 9 pt
/// a vertical unit is at least 1.875 pixels at 96 DPI, so 20 units are at
/// least 37 pixels. The shared look (`dialog_look`) then sets every push
/// button to exactly 36 DIPs high at the dialog's DPI (owner decision
/// D-3, UI-50), centred on this slot.
pub(super) const BUTTON_HEIGHT: i16 = 20;

/// The first id of the section headings a template adds (`section`).
const FIRST_SECTION_ID: u16 = 0x7F00;

/// An in-memory `DLGTEMPLATE` with its items (`DLGITEMTEMPLATE`) and what
/// it adds to the shared dialog look.
pub(super) struct Template {
    words: Vec<u16>,
    count: u16,
    look: LookSpec,
}

impl Template {
    pub(super) fn new(title: &str, width: i16, height: i16) -> Self {
        let mut words = Vec::new();
        push_u32(
            &mut words,
            WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTER,
        );
        push_u32(&mut words, 0);
        // `cdit`, patched by `item`.
        words.push(0);
        for value in [0, 0, width, height] {
            words.push(value as u16);
        }
        // No menu, the default class, then the title.
        words.extend([0, 0]);
        push_text(&mut words, title);
        // DS_SETFONT: point size and typeface.
        words.push(crate::zoom::dialog_point_size());
        push_text(&mut words, "Segoe UI");
        Self {
            words,
            count: 0,
            look: LookSpec::default(),
        }
    }

    /// Paints the dialog's title as a `dialog_title` heading in `rect`
    /// (dialog units). It is decorative: no control, so the window title
    /// stays the one UIA name of the dialog.
    pub(super) fn heading(&mut self, x: i16, y: i16, width: i16, height: i16) {
        self.look.title = Some([x, y, width, height]);
    }

    /// The number of items (controls) in the template.
    #[cfg(test)]
    pub(super) fn item_count(&self) -> u16 {
        self.count
    }

    /// A rounded `sheet_subtle` card behind the controls in `rect`.
    pub(super) fn card(&mut self, x: i16, y: i16, width: i16, height: i16) {
        self.look.cards.push([x, y, width, height]);
    }

    /// The brand symbol, `size` DIPs, with its top-left corner at `x`, `y`.
    pub(super) fn symbol(&mut self, x: i16, y: i16, size: u32) {
        self.look.symbol = Some((x, y, size));
    }

    /// Gives the static text `id` a role (font and colour).
    pub(super) fn role(&mut self, id: u16, role: TextRole) {
        self.look.roles.push((id, role));
    }

    /// 32-DIP selection fields for the drop-down lists.
    pub(super) fn tall_fields(&mut self) {
        self.look.tall_fields = true;
    }

    /// A group heading (`section` type, `text_secondary`): a static text
    /// without an access key, before the group's first label.
    pub(super) fn section(&mut self, x: i16, y: i16, width: i16, text: &str) {
        let id = FIRST_SECTION_ID + self.count;
        self.item(STATIC, x, y, width, 9, id, CLASS_STATIC, text);
        self.role(id, TextRole::Section);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn item(
        &mut self,
        style: u32,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
        id: u16,
        class: u16,
        text: &str,
    ) {
        // Each item starts on a DWORD boundary.
        if self.words.len() % 2 == 1 {
            self.words.push(0);
        }
        push_u32(&mut self.words, style);
        push_u32(&mut self.words, 0);
        for value in [x, y, width, height] {
            self.words.push(value as u16);
        }
        self.words.push(id);
        self.words.extend([0xFFFF, class]);
        push_text(&mut self.words, text);
        // No creation data.
        self.words.push(0);
        self.count += 1;
        self.words[4] = self.count;
    }

    /// An item of a window class named by `class` (for example
    /// `SysListView32`) rather than by a predefined class atom.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn item_named(
        &mut self,
        style: u32,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
        id: u16,
        class: &str,
        text: &str,
    ) {
        if self.words.len() % 2 == 1 {
            self.words.push(0);
        }
        push_u32(&mut self.words, style);
        push_u32(&mut self.words, 0);
        for value in [x, y, width, height] {
            self.words.push(value as u16);
        }
        self.words.push(id);
        push_text(&mut self.words, class);
        push_text(&mut self.words, text);
        self.words.push(0);
        self.count += 1;
        self.words[4] = self.count;
    }

    /// Runs the dialog modally; the `EndDialog` value, or `None` when it
    /// could not be created.
    fn run(self, owner: HWND, list: Option<&[String]>) -> Option<isize> {
        let list = list.map(<[String]>::to_vec);
        let parameter = list
            .as_ref()
            .map_or(0, |list| std::ptr::from_ref(list) as isize);
        // SAFETY: the list outlives the modal call; the dialog procedure only
        // reads it during WM_INITDIALOG.
        unsafe { self.run_with(owner, Some(dialog_proc), parameter) }
    }

    /// Runs the dialog modally with `procedure` and its `WM_INITDIALOG`
    /// parameter; the `EndDialog` value, or `None` when it could not be
    /// created.
    ///
    /// # Safety
    ///
    /// Whatever `parameter` points to must outlive the call and match what
    /// `procedure` expects.
    pub(super) unsafe fn run_with(
        self,
        owner: HWND,
        procedure: windows::Win32::UI::WindowsAndMessaging::DLGPROC,
        parameter: isize,
    ) -> Option<isize> {
        // The template must be DWORD-aligned: copy it into u32 storage.
        let mut storage = vec![0_u32; self.words.len().div_ceil(2)];
        // SAFETY: `storage` holds at least as many bytes as `words`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.words.as_ptr(),
                storage.as_mut_ptr().cast::<u16>(),
                self.words.len(),
            );
        }
        // Every template dialog gets the shared look: `host_proc` applies it
        // and hands each message to `procedure` with its own parameter.
        let host = Host::new(procedure, parameter, self.look);
        // SAFETY: the template and the host outlive the modal call; the
        // caller keeps the parameter alive (see `# Safety`).
        let result = unsafe {
            DialogBoxIndirectParamW(
                None,
                storage.as_ptr().cast::<DLGTEMPLATE>(),
                Some(owner),
                Some(host_proc),
                LPARAM(std::ptr::from_ref(&host) as isize),
            )
        };
        (result > 0).then_some(result)
    }
}

fn push_u32(words: &mut Vec<u16>, value: u32) {
    words.push((value & 0xFFFF) as u16);
    words.push((value >> 16) as u16);
}

fn push_text(words: &mut Vec<u16>, text: &str) {
    words.extend(text.encode_utf16());
    words.push(0);
}

unsafe extern "system" fn dialog_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            // SAFETY: lParam is the list passed by `Template::run`, alive for
            // the modal call, or zero.
            if let Some(list) = unsafe { (lparam.0 as *const Vec<String>).as_ref() }
                && let Ok(control) = unsafe { GetDlgItem(Some(dialog), i32::from(ID_COMPONENTS)) }
            {
                // SAFETY: plain query for this dialog.
                let dpi = crate::zoom::chrome_dpi(unsafe { GetDpiForWindow(dialog) }.max(96));
                let height = crate::layout::Dip(crate::theme::metrics::LIST_ROW).to_pixels(dpi);
                for entry in list {
                    let text: Vec<u16> = entry.encode_utf16().chain(std::iter::once(0)).collect();
                    // SAFETY: the buffer outlives the synchronous call.
                    unsafe {
                        SendMessageW(
                            control,
                            LB_ADDSTRING,
                            Some(WPARAM(0)),
                            Some(LPARAM(text.as_ptr() as isize)),
                        )
                    };
                }
                // SAFETY: plain messages to this dialog's list box.
                unsafe {
                    SendMessageW(
                        control,
                        LB_SETITEMHEIGHT,
                        Some(WPARAM(0)),
                        Some(LPARAM(height as isize)),
                    );
                    SendMessageW(control, LB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));
                }
            }
            // The Document details dialog: the dialog manager would select
            // all of a multiline edit it focuses, and a screen reader would
            // then read the whole text at once. Focus the text here, put the
            // caret at the start with nothing selected, and return FALSE so
            // the manager does not move the focus again.
            if let Ok(text) = unsafe { GetDlgItem(Some(dialog), i32::from(ID_DETAILS)) } {
                // SAFETY: plain messages to this dialog's read-only edit.
                unsafe {
                    let _ = SetFocus(Some(text));
                    SendMessageW(text, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(0)));
                }
                return 0;
            }
            // Focus goes to the first tab stop.
            1
        }
        // F1 with the focus in any control of the dialog.
        WM_HELP => {
            request_help(dialog, DIALOG_CONTEXT.with(Cell::get), ID_CLOSE as isize);
            1
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = (wparam.0 >> 16) & 0xFFFF;
            if code == 0 && id == ID_HELP {
                request_help(dialog, DIALOG_CONTEXT.with(Cell::get), ID_CLOSE as isize);
                return 1;
            }
            if code == 0 && matches!(id, ID_PRIMARY | ID_CLOSE | ID_SECONDARY) {
                // SAFETY: ends this modal dialog.
                let _ = unsafe { EndDialog(dialog, id as isize) };
                return 1;
            }
            0
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_counts_and_aligns_its_items() {
        let mut template = Template::new("T", 100, 50);
        template.item(STATIC, 1, 2, 3, 4, 0xFFFF, CLASS_STATIC, "ab");
        template.item(
            BUTTON,
            1,
            2,
            3,
            BUTTON_HEIGHT,
            ID_CLOSE,
            CLASS_BUTTON,
            "Close",
        );
        assert_eq!(template.words[4], 2);
        // Header: style, exstyle, cdit, 4 coordinates, menu, class,
        // "T\0", point size, "Segoe UI\0" = 2+2+1+4+2+2+1+9 = 23 words, so
        // the first item is padded to word 24.
        assert_eq!(template.words[23], 0);
        assert_eq!(
            u32::from(template.words[24]) | (u32::from(template.words[25]) << 16),
            STATIC
        );
    }

    #[test]
    fn the_about_dialog_shows_the_brand_lines() {
        let text = about_text("1.2.3");
        let [name, tagline, description, version, features] =
            about_lines(&text).expect("five About lines");
        assert_eq!(name, "Marknexia");
        assert_eq!(tagline, "Read. Explore. Understand.");
        assert!(!description.is_empty());
        assert_eq!(version, "Version 1.2.3");
        assert!(!features.is_empty());
        let template = about_template(&text).expect("the About template");
        // Five texts and Close; the symbol is painted, not a control.
        assert_eq!(template.count, 6);
        assert_eq!(template.look.symbol, Some((12, 12, 64)));
        assert!(
            template
                .look
                .roles
                .contains(&(ID_ABOUT_NAME, TextRole::Title))
        );
    }

    #[test]
    fn sections_get_their_own_ids_and_the_section_role() {
        let mut template = Template::new("T", 100, 50);
        template.section(1, 2, 50, "Appearance");
        template.item(STATIC, 1, 12, 3, 4, 0xFFFF, CLASS_STATIC, "x");
        template.section(1, 20, 50, "Text");
        assert_eq!(
            template.look.roles,
            vec![
                (FIRST_SECTION_ID, TextRole::Section),
                (FIRST_SECTION_ID + 2, TextRole::Section)
            ]
        );
    }
}
