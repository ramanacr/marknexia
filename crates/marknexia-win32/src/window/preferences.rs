//! Settings > Reading preferences (Rust edition only, RP-7 in
//! `compat/decisions/reading-preferences.md`): the color theme, body font,
//! text size, reading width, line spacing and reduced motion.
//!
//! A system dialog box from an in-memory template, like the troubleshooting
//! dialog: native keyboard handling (Tab and Shift+Tab through every
//! control, access keys, Enter for OK, Esc for Cancel), UI Automation names
//! from the label before each list and from the check box and button
//! texts, system colors (high contrast included) and the system focus
//! rectangle, which the dialog shows from the start. The caller holds no
//! `AppState` borrow: the dialog runs a nested modal loop.
//!
//! UI revamp P7 (UI-52): the shared dialog look (`dialog_look`) with the
//! layout of POC 04. The ids, texts, labels, tab order and keys are
//! unchanged.

use marknexia_core::reading::{
    LINE_SPACING_CHOICES, ReadingFont, ReadingPreferences, ReadingWidth, TEXT_SIZE_CHOICES,
    line_spacing_label, nearest_choice, text_size_label,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        EndDialog, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW, SendMessageW, SetWindowLongPtrW,
        WM_COMMAND, WM_HELP, WM_INITDIALOG,
    },
};

use super::dialog_look::TextRole;
use super::dialogs::{
    BUTTON, BUTTON_HEIGHT, CLASS_BUTTON, CLASS_STATIC, DEFAULT_BUTTON, ID_HELP, Template, WS_CHILD,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL, request_help,
};
use crate::help::HelpContext;
use crate::theme::ThemePreference;

pub(super) const PREFERENCES_TITLE: &str = "Reading preferences";

/// Control ids; the AutomationId of a dialog control is its id.
const ID_OK: u16 = 1;
const ID_CANCEL: u16 = 2;
pub(super) const ID_THEME: u16 = 301;
pub(super) const ID_FONT: u16 = 302;
pub(super) const ID_SIZE: u16 = 303;
pub(super) const ID_WIDTH: u16 = 304;
pub(super) const ID_SPACING: u16 = 305;
pub(super) const ID_MOTION: u16 = 306;
pub(super) const ID_DEFAULTS: u16 = 307;
/// The note under the toggle (a static text; its AutomationId).
const ID_NOTE: u16 = 308;

const CBS_DROPDOWNLIST: u32 = 0x3;
const BS_AUTOCHECKBOX: u32 = 0x3;
const CLASS_COMBOBOX: u16 = 0x0085;
/// A label keeps its `&` access key (no `SS_NOPREFIX`): Alt plus the key
/// moves the focus to the list after it.
const LABEL: u32 = WS_CHILD | WS_VISIBLE;
const LIST: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST;
const CHECK_BOX: u32 = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX;

const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const WM_CHANGEUISTATE: u32 = 0x0127;
const UIS_CLEAR: usize = 2;
const UISF_HIDEFOCUS: usize = 1;
const UISF_HIDEACCEL: usize = 2;

/// What the dialog edits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Choices {
    pub(super) theme: ThemePreference,
    pub(super) reading: ReadingPreferences,
}

/// The list positions of `choices`, in the order theme, font, size, width,
/// spacing.
fn selection(choices: &Choices) -> [usize; 5] {
    let reading = choices.reading.normalized();
    [
        choices.theme.index(),
        ReadingFont::ALL
            .iter()
            .position(|font| *font == reading.font)
            .unwrap_or(0),
        nearest_choice(&TEXT_SIZE_CHOICES, reading.text_size_percent),
        ReadingWidth::ALL
            .iter()
            .position(|width| *width == reading.width)
            .unwrap_or(0),
        nearest_choice(&LINE_SPACING_CHOICES, reading.line_spacing),
    ]
}

/// The choices for list positions (a position out of range keeps the
/// default) and the check box.
fn from_selection(positions: [isize; 5], reduce_motion: bool) -> Choices {
    fn pick<T: Copy>(items: &[T], position: isize, default: T) -> T {
        usize::try_from(position)
            .ok()
            .and_then(|index| items.get(index).copied())
            .unwrap_or(default)
    }
    let defaults = ReadingPreferences::default();
    Choices {
        theme: ThemePreference::from_index(positions[0]),
        reading: ReadingPreferences {
            font: pick(&ReadingFont::ALL, positions[1], defaults.font),
            text_size_percent: pick(&TEXT_SIZE_CHOICES, positions[2], defaults.text_size_percent),
            width: pick(&ReadingWidth::ALL, positions[3], defaults.width),
            line_spacing: pick(&LINE_SPACING_CHOICES, positions[4], defaults.line_spacing),
            reduce_motion,
        },
    }
}

/// The theme list texts, in [`ThemePreference::ALL`] order.
fn theme_label(theme: ThemePreference) -> &'static str {
    match theme {
        ThemePreference::System => "System (follow Windows)",
        ThemePreference::Light => "Light",
        ThemePreference::Dark => "Dark",
        ThemePreference::Sepia => "Sepia (warm paper)",
        ThemePreference::Dusk => "Dusk (low-contrast dark)",
    }
}

/// Every list's texts, in the order of [`selection`].
fn list_items() -> [Vec<String>; 5] {
    [
        ThemePreference::ALL
            .iter()
            .map(|theme| theme_label(*theme).to_owned())
            .collect(),
        ReadingFont::ALL
            .iter()
            .map(|font| font.label().to_owned())
            .collect(),
        TEXT_SIZE_CHOICES
            .iter()
            .map(|size| text_size_label(*size))
            .collect(),
        ReadingWidth::ALL
            .iter()
            .map(|width| width.label().to_owned())
            .collect(),
        LINE_SPACING_CHOICES
            .iter()
            .map(|spacing| line_spacing_label(*spacing))
            .collect(),
    ]
}

const LISTS: [u16; 5] = [ID_THEME, ID_FONT, ID_SIZE, ID_WIDTH, ID_SPACING];

/// Shows the dialog. `Some` with the new choices after OK; `None` after
/// Cancel, Esc, or when the dialog could not be shown.
pub(super) fn show(owner: HWND, current: Choices) -> Option<Choices> {
    let mut data = current;
    let parameter = std::ptr::from_mut(&mut data) as isize;
    // SAFETY: `data` outlives the modal call; the procedure reads and
    // writes it only during the call.
    let result = unsafe { template().run_with(owner, Some(preferences_proc), parameter) };
    (result == Some(ID_OK as isize)).then_some(data)
}

/// The rows of the lists: id, label (with its access key) and the top of
/// the row in dialog units. The order is the tab order.
const ROWS: [(u16, &str, i16); 5] = [
    (ID_THEME, "Color &theme", 44),
    (ID_FONT, "Body &font", 78),
    (ID_SIZE, "Text &size", 98),
    (ID_WIDTH, "Reading &width", 118),
    (ID_SPACING, "&Line spacing", 138),
];

/// The dialog (UI-52, POC 04): the painted heading, the groups
/// "Appearance", "Text" and "Motion" with `section` headings, a 132-DIP
/// label column and 32-DIP fields, the note on a card, and the footer band
/// with Restore defaults at the left and Help, OK and Cancel at the right.
/// Dialog units.
fn template() -> Template {
    let mut template = Template::new(PREFERENCES_TITLE, 310, 266);
    template.heading(12, 8, 286, 18);
    template.tall_fields();
    for (id, label, y) in ROWS {
        match id {
            ID_THEME => template.section(12, 32, 286, "Appearance"),
            ID_FONT => template.section(12, 66, 286, "Text"),
            _ => {}
        }
        template.item(LABEL, 12, y + 4, 74, 10, 0xFFFF, CLASS_STATIC, label);
        template.item(LIST, 90, y, 208, 140, id, CLASS_COMBOBOX, "");
    }
    template.section(12, 162, 286, "Motion");
    template.item(
        CHECK_BOX,
        12,
        174,
        286,
        20,
        ID_MOTION,
        CLASS_BUTTON,
        "&Reduce motion (no smooth scrolling or animations)",
    );
    template.card(12, 200, 286, 30);
    template.item(
        LABEL,
        18,
        203,
        274,
        24,
        ID_NOTE,
        CLASS_STATIC,
        "Changes apply to open documents at once. Windows high contrast replaces the color theme, and Windows \"Animation effects\" off also reduces motion.",
    );
    template.role(ID_NOTE, TextRole::Secondary);
    template.item(
        BUTTON,
        12,
        240,
        80,
        BUTTON_HEIGHT,
        ID_DEFAULTS,
        CLASS_BUTTON,
        "Restore &defaults",
    );
    template.item(
        BUTTON,
        98,
        240,
        64,
        BUTTON_HEIGHT,
        ID_HELP,
        CLASS_BUTTON,
        "&Help",
    );
    template.item(
        DEFAULT_BUTTON,
        166,
        240,
        64,
        BUTTON_HEIGHT,
        ID_OK,
        CLASS_BUTTON,
        "OK",
    );
    template.item(
        BUTTON,
        234,
        240,
        64,
        BUTTON_HEIGHT,
        ID_CANCEL,
        CLASS_BUTTON,
        "Cancel",
    );
    template
}

fn control(dialog: HWND, id: u16) -> Option<HWND> {
    // SAFETY: plain lookup of a child of this dialog.
    unsafe { GetDlgItem(Some(dialog), i32::from(id)) }.ok()
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: plain messages to this dialog's own controls; pointers passed
    // in lParam outlive the synchronous call.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn select(dialog: HWND, choices: &Choices) {
    for (id, position) in LISTS.into_iter().zip(selection(choices)) {
        if let Some(list) = control(dialog, id) {
            send(list, CB_SETCURSEL, position, 0);
        }
    }
    if let Some(check) = control(dialog, ID_MOTION) {
        send(
            check,
            BM_SETCHECK,
            usize::from(choices.reading.reduce_motion),
            0,
        );
    }
}

fn read(dialog: HWND) -> Choices {
    let positions =
        LISTS.map(|id| control(dialog, id).map_or(-1, |list| send(list, CB_GETCURSEL, 0, 0)));
    let reduce_motion = control(dialog, ID_MOTION)
        .is_some_and(|check| send(check, BM_GETCHECK, 0, 0) == BST_CHECKED as isize);
    from_selection(positions, reduce_motion)
}

unsafe extern "system" fn preferences_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            // SAFETY: keeps the `Choices` pointer from `show` for the
            // dialog's lifetime (the modal call).
            unsafe { SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0) };
            for (id, items) in LISTS.into_iter().zip(list_items()) {
                let Some(list) = control(dialog, id) else {
                    continue;
                };
                for item in items {
                    let text: Vec<u16> = item.encode_utf16().chain(std::iter::once(0)).collect();
                    send(list, CB_ADDSTRING, 0, text.as_ptr() as isize);
                }
            }
            // SAFETY: lParam is the `Choices` from `show`, alive for the call.
            if let Some(choices) = unsafe { (lparam.0 as *const Choices).as_ref() } {
                select(dialog, choices);
            }
            // Focus rectangles and access-key underlines from the start, also
            // when the dialog was opened with the mouse.
            send(
                dialog,
                WM_CHANGEUISTATE,
                UIS_CLEAR | ((UISF_HIDEFOCUS | UISF_HIDEACCEL) << 16),
                0,
            );
            // Focus goes to the first tab stop (the theme list).
            1
        }
        // F1: close without saving, then show the page (HELP-3).
        WM_HELP => {
            request_help(dialog, HelpContext::ReadingPreferences, ID_CANCEL as isize);
            1
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = (wparam.0 >> 16) & 0xFFFF;
            if code != 0 {
                return 0;
            }
            match id {
                ID_HELP => {
                    request_help(dialog, HelpContext::ReadingPreferences, ID_CANCEL as isize);
                    1
                }
                ID_OK => {
                    let choices = read(dialog);
                    // SAFETY: the pointer stored at WM_INITDIALOG; `show`
                    // keeps the value alive until the modal call returns.
                    if let Some(data) = unsafe {
                        (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Choices).as_mut()
                    } {
                        *data = choices;
                    }
                    // SAFETY: ends this modal dialog.
                    let _ = unsafe { EndDialog(dialog, ID_OK as isize) };
                    1
                }
                ID_CANCEL => {
                    // SAFETY: ends this modal dialog.
                    let _ = unsafe { EndDialog(dialog, ID_CANCEL as isize) };
                    1
                }
                ID_DEFAULTS => {
                    // The theme stays; only the reading choices reset.
                    let theme = read(dialog).theme;
                    select(
                        dialog,
                        &Choices {
                            theme,
                            reading: ReadingPreferences::default(),
                        },
                    );
                    1
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_round_trip_every_listed_choice() {
        for theme in ThemePreference::ALL {
            for font in ReadingFont::ALL {
                for width in ReadingWidth::ALL {
                    for (size, spacing) in TEXT_SIZE_CHOICES.into_iter().zip(LINE_SPACING_CHOICES) {
                        let choices = Choices {
                            theme,
                            reading: ReadingPreferences {
                                font,
                                text_size_percent: size,
                                width,
                                line_spacing: spacing,
                                reduce_motion: size.is_multiple_of(20),
                            },
                        };
                        let positions = selection(&choices).map(|index| index as isize);
                        assert_eq!(
                            from_selection(positions, choices.reading.reduce_motion),
                            choices
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn defaults_select_the_default_rows_and_bad_positions_keep_defaults() {
        let defaults = Choices {
            theme: ThemePreference::System,
            reading: ReadingPreferences::default(),
        };
        assert_eq!(selection(&defaults), [0, 0, 1, 2, 1]);
        assert_eq!(from_selection([-1; 5], false), defaults);
        assert_eq!(from_selection([99; 5], false), defaults);
        // A stored value between choices selects the nearest one.
        let between = Choices {
            reading: ReadingPreferences {
                text_size_percent: 133,
                line_spacing: 160,
                ..ReadingPreferences::default()
            },
            ..defaults
        };
        assert_eq!(selection(&between)[2], 4);
        assert_eq!(selection(&between)[4], 1);
    }

    #[test]
    fn every_list_has_one_text_per_choice_and_access_keys_are_unique() {
        let items = list_items();
        assert_eq!(items[0].len(), ThemePreference::ALL.len());
        assert_eq!(items[1].len(), ReadingFont::ALL.len());
        assert_eq!(items[2].len(), TEXT_SIZE_CHOICES.len());
        assert_eq!(items[3].len(), ReadingWidth::ALL.len());
        assert_eq!(items[4].len(), LINE_SPACING_CHOICES.len());
        let keys: Vec<char> = [
            "Color &theme",
            "Body &font",
            "Text &size",
            "Reading &width",
            "&Line spacing",
            "&Reduce motion",
            "Restore &defaults",
        ]
        .iter()
        .map(|text| {
            let index = text.find('&').unwrap();
            text[index + 1..]
                .chars()
                .next()
                .unwrap()
                .to_ascii_lowercase()
        })
        .collect();
        let mut unique = keys.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), keys.len(), "{keys:?}");
    }

    #[test]
    fn the_layout_keeps_the_tab_order_and_fits_the_dialog() {
        let ids: Vec<u16> = ROWS.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids, LISTS.to_vec(), "rows in the tab order of the lists");
        // Rows go down the dialog, 20 units or more apart.
        for pair in ROWS.windows(2) {
            assert!(pair[1].2 - pair[0].2 >= 20, "{pair:?}");
        }
        let template = template();
        // 3 sections, 5 labels, 5 lists, the toggle, the note and 4
        // buttons.
        assert_eq!(template.item_count(), 19);
    }
}
