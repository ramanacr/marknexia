//! The command toolbar and the menu bar (.NET `MainWindow.xaml` command
//! grid and `MenuBar`). Buttons are owner-drawn `BUTTON` controls: the
//! window text is the .NET automation name, the face shows the .NET glyph
//! and label, and a tooltip shows the .NET `ToolTipService.ToolTip` text.

use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            BeginPaint, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
            DT_VCENTER, DrawFocusRect, EndPaint, FW_NORMAL, FW_SEMIBOLD, HFONT, HGDIOBJ,
            InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        UI::{
            Controls::{
                DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED,
                TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS, TTTOOLINFOW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CW_USEDEFAULT, CreateIconFromResourceEx, CreateMenu, CreatePopupMenu,
                CreateWindowExW, DI_NORMAL, DestroyIcon, DrawIconEx, HICON, HMENU, LR_DEFAULTCOLOR,
                MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SetMenu, WINDOW_STYLE, WS_CHILD,
                WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use super::render2d::{self, Align, Font};
use super::style;
use super::{
    COMMAND_OPEN_ID, child_style,
    chrome::{
        ChromeControls, ID_BACK, ID_BRAND_NAME, ID_BRAND_TAGLINE, ID_FIND, ID_FORWARD,
        ID_OPEN_FOLDER, ID_RELOAD, ID_THEME, ID_THEME_LABEL, ID_TOGGLE_SIDEBAR, MENU_ABOUT,
        MENU_CHECK_UPDATES, MENU_CLOSE_TAB, MENU_FIND, MENU_HELP, MENU_OPEN_FILE, MENU_OPEN_FOLDER,
        MENU_PREFERENCES, MENU_RELOAD, MENU_REMOTE_ASSETS, MENU_SBOM, MENU_TEXT_DIAGRAMS,
        MENU_TOGGLE_SIDEBAR, MENU_TROUBLESHOOTING, dip, send, set_bounds, show, wide,
    },
    create_child, fill, native_color,
};
use crate::{
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, Palette, SystemColorRole, TypeFace, type_scale},
};
use windows::Win32::Foundation::HINSTANCE;

const BS_OWNERDRAW: u32 = 0x0B;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CBS_OWNERDRAWFIXED: u32 = 0x10;
const CBS_HASSTRINGS: u32 = 0x200;
const WS_VSCROLL: u32 = 0x0020_0000;
const SS_NOPREFIX: u32 = 0x80;
const SS_CENTERIMAGE: u32 = 0x200;
const SS_ENDELLIPSIS: u32 = 0x4000;
const CB_ADDSTRING: u32 = 0x0143;
const CB_SETITEMHEIGHT: u32 = 0x0153;
const TTS_ALWAYSTIP: u32 = 0x01;
const TTS_NOPREFIX: u32 = 0x02;
const TTM_ADDTOOLW: u32 = 0x0432;

/// The brand image (.NET `Assets/marknexia-48.png` family). Direct2D
/// draws the symbol as vector data (`render2d::symbol`, UI-9); these PNGs
/// serve the GDI fallback and the About dialog. The larger source is used
/// above 64 pixels.
const BRAND_PNG_64: &[u8] = include_bytes!("../../assets/marknexia-64.png");
const BRAND_PNG_128: &[u8] = include_bytes!("../../assets/marknexia-128.png");
/// The symbol: 20 DIPs (spec 5.1), in a 28-DIP slot after the sidebar
/// toggle, 4 DIPs in and 12 DIPs down in the 44-DIP bar (4-DIP grid).
const BRAND_SYMBOL: u32 = 20;
const BRAND_SLOT: u32 = 28;
const BRAND_INSET: u32 = 4;
/// The title band (integrated frame, spec 5.1): 12 DIPs before the
/// symbol and 8 between the symbol and the wordmark.
const TITLE_PADDING: u32 = 12;
const TITLE_SYMBOL_GAP: u32 = 8;

/// One toolbar button: control id, glyph (Segoe MDL2 Assets, as the .NET
/// `FontIcon`), optional label, width in DIPs (with and without the label)
/// and the .NET tooltip.
struct ToolButton {
    id: usize,
    name: PCWSTR,
    glyph: char,
    label: Option<&'static str>,
    width: u32,
    tooltip: Option<&'static str>,
}

const BUTTONS: [ToolButton; 6] = [
    ToolButton {
        id: ID_TOGGLE_SIDEBAR,
        name: w!("Toggle sidebar"),
        glyph: '\u{E8A0}',
        label: None,
        width: 44,
        tooltip: Some("Toggle Sidebar"),
    },
    ToolButton {
        id: ID_BACK,
        name: w!("Back"),
        glyph: '\u{E72B}',
        label: None,
        width: 44,
        tooltip: Some("Back (Alt+Left)"),
    },
    ToolButton {
        id: ID_FORWARD,
        name: w!("Forward"),
        glyph: '\u{E72A}',
        label: None,
        width: 44,
        tooltip: Some("Forward (Alt+Right)"),
    },
    ToolButton {
        id: ID_RELOAD,
        name: w!("Reload document"),
        glyph: '\u{E72C}',
        label: None,
        width: 44,
        tooltip: Some("Reload (F5 / Ctrl+R)"),
    },
    ToolButton {
        id: ID_OPEN_FOLDER,
        name: w!("Open repository folder"),
        glyph: '\u{ED25}',
        label: Some("Folder"),
        width: 96,
        tooltip: Some("Open Folder (Ctrl+Shift+O)"),
    },
    // .NET `SearchToggleButton`, left of the theme selector.
    ToolButton {
        id: ID_FIND,
        name: w!("Find in document"),
        glyph: '\u{E721}',
        label: None,
        width: 44,
        tooltip: Some("Find in Document (Ctrl+F)"),
    },
];

/// The .NET `OpenFileButton` face: the Open glyph and the "Open" label
/// (`OpenFileLabel`). Its name is "Open Markdown file"; .NET gives it no
/// tooltip.
const OPEN_FACE: (char, Option<&str>) = ('\u{E8E5}', Some("Open"));
const OPEN_BUTTON_WIDTH: u32 = 88;
/// A labelled button collapsed to its glyph (.NET `CompactWindow`).
const ICON_WIDTH: u32 = 44;
/// The wordmark "Marknexia" (`type_scale::WORDMARK`) right of the symbol.
const WORDMARK_WIDTH: u32 = 80;
/// A divider slot: a 1 x 20 `hairline` in its middle (spec 5.3).
const DIVIDER: u32 = 8;
const DIVIDER_HEIGHT: u32 = 20;
/// The theme field: glyph, value and chevron (spec 5.3; was 150 with the
/// "Theme: " prefix), and its glyph only in the compact layout.
const THEME_WIDTH: u32 = 120;
const COMPACT_THEME_WIDTH: u32 = 44;
const GAP: u32 = 4;
const PADDING: u32 = 8;
/// Button faces inside the 44-DIP targets: icon buttons 36 x 32, labelled
/// buttons 32 high (spec 5.3).
const FACE_HEIGHT: u32 = 32;
const ICON_FACE_WIDTH: u32 = 36;

#[derive(Clone, Copy)]
pub(super) struct Toolbar {
    pub toggle: HWND,

    /// .NET `BrandDetails`: the product name and the tagline.
    pub brand_name: HWND,
    pub brand_tagline: HWND,
    pub back: HWND,
    pub forward: HWND,
    pub reload: HWND,
    pub folder: HWND,
    pub find: HWND,
    pub theme_label: HWND,
    pub theme: HWND,
}

pub(super) fn create(parent: HWND, instance: HINSTANCE) -> Result<Toolbar, super::WindowError> {
    let mut buttons = Vec::with_capacity(BUTTONS.len());
    for button in &BUTTONS {
        buttons.push(create_child(
            parent,
            instance,
            w!("BUTTON"),
            button.name,
            child_style(BS_OWNERDRAW),
            button.id as isize,
        )?);
    }
    // Not tab stops: the brand is decoration, as in .NET.
    let static_style = |extra: u32| WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_NOPREFIX | extra);

    let brand_name = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!("Marknexia"),
        static_style(SS_CENTERIMAGE | SS_ENDELLIPSIS),
        ID_BRAND_NAME as isize,
    )?;
    let brand_tagline = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!("Read. Explore. Understand."),
        static_style(SS_CENTERIMAGE | SS_ENDELLIPSIS),
        ID_BRAND_TAGLINE as isize,
    )?;
    let theme_label = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!("Theme"),
        // Not a tab stop: it only names the combo box that follows it.
        static_style(SS_CENTERIMAGE),
        ID_THEME_LABEL as isize,
    )?;
    let theme = create_child(
        parent,
        instance,
        w!("COMBOBOX"),
        w!("Theme"),
        // Owner-drawn: the field shows "Theme: Light", vertically centred.
        child_style(CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS | WS_VSCROLL),
        ID_THEME as isize,
    )?;
    // .NET lists System, Light and Dark; Sepia and Dusk are Rust edition
    // only (RP-1).
    for item in crate::theme::ThemePreference::ALL {
        let text = wide(item.label());
        send(theme, CB_ADDSTRING, 0, text.as_ptr() as isize);
    }
    for button in &buttons {
        style::track_hover(*button, style::HoverKind::Button);
    }
    // The theme field: hover look and its own paint (UI-8).
    style::track_hover(theme, style::HoverKind::Button);
    own_theme_field(theme);
    Ok(Toolbar {
        toggle: buttons[0],
        brand_name,
        brand_tagline,
        back: buttons[1],
        forward: buttons[2],
        reload: buttons[3],
        folder: buttons[4],
        find: buttons[5],
        theme_label,
        theme,
    })
}

/// The .NET tooltips of the toolbar buttons, plus `extra` (sidebar
/// controls). One tooltip window serves every tool; it subclasses each
/// tool for its mouse messages and copies the texts. It never touches the
/// shell state. `None` when the tooltip window could not be created.
pub(super) fn create_tooltips(
    parent: HWND,
    instance: HINSTANCE,
    toolbar: &Toolbar,
    extra: &[(HWND, &str)],
) -> Option<HWND> {
    // SAFETY: creates a tooltip window owned by the shell window on this
    // thread; it is destroyed with its owner.
    let tooltip = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WINDOW_STYLE(WS_POPUP.0 | TTS_ALWAYSTIP | TTS_NOPREFIX),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(parent),
            None,
            Some(instance),
            None,
        )
    }
    .ok()?;
    let buttons = [
        toolbar.toggle,
        toolbar.back,
        toolbar.forward,
        toolbar.reload,
        toolbar.folder,
        toolbar.find,
    ];
    let tools = buttons
        .into_iter()
        .zip(&BUTTONS)
        .filter_map(|(window, button)| button.tooltip.map(|text| (window, text)))
        .chain(extra.iter().copied());
    for (window, text) in tools {
        let mut text = wide(text);
        let info = TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_IDISHWND | TTF_SUBCLASS,
            hwnd: parent,
            uId: window.0 as usize,
            lpszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        // The tooltip copies the text during the call.
        send(tooltip, TTM_ADDTOOLW, 0, std::ptr::from_ref(&info) as isize);
    }
    TOOLTIP.with(|cell| cell.set(tooltip.0 as isize));
    Some(tooltip)
}

thread_local! {
    /// The chrome's tooltip window (`create_tooltips`), for the tool of the
    /// new-tab button, which is a rectangle of the tab strip.
    static TOOLTIP: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

/// The id of the new-tab button's tool on the tab strip (D-4).
const NEW_TAB_TOOL: usize = 1;
/// `TTM_NEWTOOLRECTW`.
const TTM_NEWTOOLRECTW: u32 = 0x0434;

/// Adds the tooltip of the "Open file in new tab" button (D-4, UI-56): a
/// rectangle tool of the tab strip `strip`, moved by [`move_new_tab_tool`]
/// as the tabs change. Without the tooltip window nothing happens.
pub(super) fn add_new_tab_tool(strip: HWND) {
    let tooltip = TOOLTIP.with(std::cell::Cell::get);
    if tooltip == 0 {
        return;
    }
    let mut text = wide("Open file in new tab (Ctrl+T)");
    let info = TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_SUBCLASS,
        hwnd: strip,
        uId: NEW_TAB_TOOL,
        lpszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    };
    // The tooltip copies the text during the call.
    send(
        HWND(tooltip as *mut std::ffi::c_void),
        TTM_ADDTOOLW,
        0,
        std::ptr::from_ref(&info) as isize,
    );
}

/// Moves the new-tab button's tool to `slot` (strip client pixels).
pub(super) fn move_new_tab_tool(strip: HWND, slot: &RECT) {
    let tooltip = TOOLTIP.with(std::cell::Cell::get);
    if tooltip == 0 {
        return;
    }
    let info = TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        hwnd: strip,
        uId: NEW_TAB_TOOL,
        rect: *slot,
        ..Default::default()
    };
    send(
        HWND(tooltip as *mut std::ffi::c_void),
        TTM_NEWTOOLRECTW,
        0,
        std::ptr::from_ref(&info) as isize,
    );
}

/// The .NET menu bar: File, View, Settings and Help. "Check for updates"
/// is grayed when `updates_enabled` is false (an MSIX/Store installation:
/// the package manager updates it).
pub(super) fn create_menu(parent: HWND, updates_enabled: bool) -> Option<HMENU> {
    // SAFETY: menus are created and attached on the UI thread; a menu
    // attached with SetMenu is destroyed with its window.
    unsafe {
        let bar = CreateMenu().ok()?;
        let file = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(
            file,
            MF_STRING,
            MENU_OPEN_FILE,
            w!("&Open Markdown file\tCtrl+O"),
        );
        let _ = AppendMenuW(
            file,
            MF_STRING,
            MENU_OPEN_FOLDER,
            w!("Open &repository\tCtrl+Shift+O"),
        );
        // Rust edition only (LIB-1): the library folders.
        let library = CreatePopupMenu().ok()?;
        super::chrome::append_library_items(library);
        let _ = AppendMenuW(file, MF_POPUP, library.0 as usize, w!("&Library folders"));
        let _ = AppendMenuW(file, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(file, MF_STRING, MENU_CLOSE_TAB, w!("&Close tab\tCtrl+W"));
        let _ = AppendMenuW(file, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            file,
            MF_STRING,
            super::chrome::MENU_DETAILS,
            w!("Document &details\u{2026}\tCtrl+I"),
        );
        // Rust edition only (COL-1): the check mark follows the active
        // document; both document items are grayed without one.
        let _ = AppendMenuW(file, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            file,
            MF_STRING,
            super::chrome::MENU_FAVORITE,
            w!("Fa&vorite document\tCtrl+D"),
        );
        let _ = AppendMenuW(
            file,
            MF_STRING,
            super::chrome::MENU_BOOKMARK,
            w!("&Bookmark this section\tCtrl+Shift+D"),
        );
        let _ = AppendMenuW(
            file,
            MF_STRING,
            super::chrome::MENU_COLLECTIONS,
            w!("Collection&s\u{2026}\tCtrl+L"),
        );
        let view = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(view, MF_STRING, MENU_TOGGLE_SIDEBAR, w!("Toggle &sidebar"));
        let _ = AppendMenuW(view, MF_STRING, MENU_FIND, w!("&Find in document\tCtrl+F"));
        // Rust edition only (FTS-7).
        let _ = AppendMenuW(
            view,
            MF_STRING,
            super::chrome::MENU_SEARCH_DOCUMENTS,
            w!("Search &documents...\tCtrl+Shift+F"),
        );
        let _ = AppendMenuW(view, MF_STRING, MENU_RELOAD, w!("&Reload document\tF5"));
        // Rust edition only (TDG-8); the check mark follows the setting.
        let _ = AppendMenuW(view, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            view,
            MF_STRING,
            MENU_TEXT_DIAGRAMS,
            w!("Render &text diagrams"),
        );
        // Rust edition only (SBS-1 to SBS-5): side-by-side reading; the
        // check marks follow the split.
        let _ = AppendMenuW(view, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            view,
            MF_STRING,
            super::split::MENU_SIDE_BY_SIDE,
            w!("Side &by side\tCtrl+\\"),
        );
        let _ = AppendMenuW(
            view,
            MF_STRING,
            super::split::MENU_OPEN_RIGHT,
            w!("Show this tab in the ri&ght pane\tCtrl+Shift+\\"),
        );
        let _ = AppendMenuW(
            view,
            MF_STRING | MF_GRAYED,
            super::split::MENU_SYNC_SCROLL,
            w!("Synchronize scro&lling"),
        );
        // Rust edition only (ZOOM-1): the interface zoom steps.
        let zoom = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(
            zoom,
            MF_STRING,
            super::chrome::MENU_ZOOM_IN,
            w!("Zoom &in\tCtrl+Shift+Plus"),
        );
        let _ = AppendMenuW(
            zoom,
            MF_STRING,
            super::chrome::MENU_ZOOM_OUT,
            w!("Zoom &out\tCtrl+Shift+Minus"),
        );
        let _ = AppendMenuW(
            zoom,
            MF_STRING,
            super::chrome::MENU_ZOOM_RESET,
            w!("&Reset to 100%\tCtrl+Shift+0"),
        );
        let _ = AppendMenuW(zoom, MF_SEPARATOR, 0, PCWSTR::null());
        for (position, text) in [
            w!("90%"),
            w!("100%"),
            w!("110%"),
            w!("125%"),
            w!("150%"),
            w!("175%"),
        ]
        .into_iter()
        .enumerate()
        {
            let _ = AppendMenuW(
                zoom,
                MF_STRING,
                super::chrome::MENU_ZOOM_STEP_FIRST + position,
                text,
            );
        }
        let _ = AppendMenuW(view, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(view, MF_POPUP, zoom.0 as usize, w!("Interface &zoom"));
        let settings = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(
            settings,
            MF_STRING,
            MENU_REMOTE_ASSETS,
            w!("Allow remote &images (network)"),
        );
        // Rust edition only (RP-7).
        let _ = AppendMenuW(
            settings,
            MF_STRING,
            MENU_PREFERENCES,
            w!("Reading &preferences..."),
        );
        // Rust edition only (RS-8); the check mark follows the choice.
        let _ = AppendMenuW(
            settings,
            MF_STRING,
            super::reading_state::MENU_RESTORE_TABS,
            w!("Restore open &tabs at start"),
        );
        let help = CreatePopupMenu().ok()?;
        // Rust edition only (HELP-1, HELP-2).
        let _ = AppendMenuW(
            help,
            MF_STRING,
            super::chrome::MENU_HANDBOOK,
            w!("&Handbook"),
        );
        let _ = AppendMenuW(
            help,
            MF_STRING,
            super::chrome::MENU_CONTEXT_HELP,
            w!("Help for this &screen\tF1"),
        );
        let _ = AppendMenuW(help, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(help, MF_STRING, MENU_HELP, w!("&Keyboard shortcuts"));
        let _ = AppendMenuW(
            help,
            MF_STRING,
            MENU_TROUBLESHOOTING,
            w!("&Troubleshooting and diagnostics"),
        );
        let _ = AppendMenuW(
            help,
            MF_STRING,
            MENU_SBOM,
            w!("Software &components (SBOM)"),
        );
        let _ = AppendMenuW(
            help,
            if updates_enabled {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            },
            MENU_CHECK_UPDATES,
            w!("Check for &updates"),
        );
        let _ = AppendMenuW(help, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(help, MF_STRING, MENU_ABOUT, w!("&About Marknexia"));
        for (popup, title) in [
            (file, w!("&File")),
            (view, w!("&View")),
            (settings, w!("&Settings")),
            (help, w!("&Help")),
        ] {
            let _ = AppendMenuW(bar, MF_POPUP, popup.0 as usize, title);
        }
        SetMenu(parent, Some(bar)).ok()?;
        Some(bar)
    }
}

/// What fits in the command bar (UI-8): the .NET `CompactWindow` state
/// collapses the wordmark and the Open and Folder labels and shows the
/// theme field's glyph only. In the wide layout the wordmark gives way
/// first when the bar is crowded; the labels stay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Plan {
    details: bool,
    labels: bool,
    theme_width: u32,
}

fn plan(compact: bool, width_dip: u32) -> Plan {
    if compact {
        return Plan {
            details: false,
            labels: false,
            theme_width: COMPACT_THEME_WIDTH,
        };
    }
    let left = PADDING + ICON_WIDTH + GAP + BRAND_SLOT + DIVIDER + 3 * ICON_WIDTH + 2 * GAP;
    let right = OPEN_BUTTON_WIDTH
        + GAP
        + BUTTONS[4].width
        + DIVIDER
        + ICON_WIDTH
        + GAP
        + THEME_WIDTH
        + PADDING;
    Plan {
        details: left + WORDMARK_WIDTH + GAP + right <= width_dip,
        labels: true,
        theme_width: THEME_WIDTH,
    }
}

/// Lays the toolbar out in the command bar row (spec 5.3, classic frame):
/// sidebar toggle, brand symbol and wordmark, a divider, Back, Forward and
/// Reload on the left; after a flexible gap, Open and Folder, a divider,
/// Find and the theme field on the right. `title_brand` is the brand's
/// place in the integrated frame's title band (spec 5.1, UI-40): the
/// symbol and the wordmark move there and the menu strip follows the
/// toggle.
pub(super) fn layout(
    controls: &ChromeControls,
    open: HWND,
    bar: PixelRect,
    dpi: u32,
    compact: bool,
    title_brand: Option<PixelRect>,
) {
    let plan = plan(compact, bar.width * 96 / dpi.max(1));
    let height = bar.height;
    let at = |x: u32, width: u32| PixelRect {
        x,
        y: bar.y,
        width,
        height,
    };
    let mut x = bar.x.saturating_add(dip(PADDING, dpi));
    let place = |x: &mut u32, window: HWND, width: u32, gap: u32| {
        let width = dip(width, dpi);
        set_bounds(window, at(*x, width));
        *x = x.saturating_add(width).saturating_add(dip(gap, dpi));
    };
    let toolbar = &controls.toolbar;
    place(&mut x, toolbar.toggle, ICON_WIDTH, GAP);
    // The brand symbol has no window: the shell window paints it here.
    let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(toolbar.toggle) };
    // The menu strip (spec 5.4, UI-36) takes the brand's place after the
    // toggle: "File View Settings Help", then the divider. The brand moves
    // to the title band with the integrated frame (phase 6b).
    let strip = super::menu_strip::shown();
    let brand = if strip {
        let width = super::menu_strip::layout(at(x, 0), dpi);
        x = x.saturating_add(width);
        at(x, 0)
    } else {
        let brand = at(x, dip(BRAND_SLOT, dpi));
        x = x.saturating_add(dip(BRAND_SLOT, dpi));
        brand
    };
    // The integrated frame: 12 DIPs in, the 20-DIP symbol (its 28-DIP
    // slot starts 4 DIPs before it), 8 DIPs, the wordmark (spec 5.1).
    let band_brand = title_brand.map(|band| PixelRect {
        x: band.x.saturating_add(dip(TITLE_PADDING - BRAND_INSET, dpi)),
        width: dip(BRAND_SLOT, dpi).min(band.width),
        ..band
    });
    let band_wordmark = title_brand.and_then(|band| {
        let left = dip(TITLE_PADDING + BRAND_SYMBOL + TITLE_SYMBOL_GAP, dpi);
        let width = dip(WORDMARK_WIDTH, dpi);
        (band.width >= left + width).then_some(PixelRect {
            x: band.x + left,
            width,
            ..band
        })
    });
    let brand = band_brand.unwrap_or(brand);
    let details = plan.details && !strip;
    show(toolbar.brand_name, details || band_wordmark.is_some());
    // The tagline leaves the bar (D-8, UI-11): About shows it.
    show(toolbar.brand_tagline, false);
    if let Some(wordmark) = band_wordmark {
        set_bounds(toolbar.brand_name, wordmark);
    } else if details {
        set_bounds(toolbar.brand_name, at(x, dip(WORDMARK_WIDTH, dpi)));
        x = x.saturating_add(dip(WORDMARK_WIDTH + GAP, dpi));
    }
    let first_divider = at(x, dip(DIVIDER, dpi));
    x = x.saturating_add(dip(DIVIDER, dpi));
    place(&mut x, toolbar.back, ICON_WIDTH, GAP);
    place(&mut x, toolbar.forward, ICON_WIDTH, GAP);
    place(&mut x, toolbar.reload, ICON_WIDTH, 0);
    // The right group, laid from the bar's right end; it never overlaps
    // the left group.
    let left_end = x;
    let mut right = bar.right().saturating_sub(dip(PADDING, dpi));
    let mut take = |width: u32, gap: u32| {
        let width = dip(width, dpi);
        right = right.saturating_sub(width).max(left_end);
        let rect = at(right, width);
        right = right.saturating_sub(dip(gap, dpi)).max(left_end);
        rect
    };
    let theme = take(plan.theme_width, GAP);
    let find = take(BUTTONS[5].width, 0);
    let second_divider = take(DIVIDER, 0);
    let (open_width, folder_width) = if plan.labels {
        (OPEN_BUTTON_WIDTH, BUTTONS[4].width)
    } else {
        (ICON_WIDTH, ICON_WIDTH)
    };
    let folder = take(folder_width, GAP);
    let open_rect = take(open_width, 0);
    set_bounds(open, open_rect);
    set_bounds(toolbar.folder, folder);
    set_bounds(toolbar.find, find);
    set_bounds(
        toolbar.theme,
        PixelRect {
            // The drop-down list extends below the selection field: room
            // for every theme (five with RP-1) without a scroll bar.
            height: height.saturating_mul(6),
            ..theme
        },
    );
    // The glyph in the field replaces the separate label; the label stays
    // (hidden) as the combo box's name source for older MSAA clients.
    show(toolbar.theme_label, false);
    if let Ok(parent) = parent {
        set_brand(
            parent,
            brand,
            [first_divider, second_divider].map(|slot| divider_line(slot, dpi)),
            dpi,
        );
    }
    // The selection field and list items meet the 44-DIP target; the item
    // height excludes the field's borders (3 pixels each side).
    let field = isize::try_from(height.saturating_sub(6)).unwrap_or(0);
    send(toolbar.theme, CB_SETITEMHEIGHT, usize::MAX, field);
    send(
        toolbar.theme,
        CB_SETITEMHEIGHT,
        0,
        isize::try_from(height).unwrap_or(0),
    );
}

/// The visible line of a divider `slot`: one hairline (at least one pixel,
/// whole pixels at higher scales) 20 DIPs high, centred.
fn divider_line(slot: PixelRect, dpi: u32) -> PixelRect {
    let width = (dpi / 96).max(1);
    let height = dip(DIVIDER_HEIGHT, dpi).min(slot.height);
    PixelRect {
        x: slot.x + (slot.width.saturating_sub(width)) / 2,
        y: slot.y + (slot.height - height) / 2,
        width,
        height,
    }
}

/// Glyph font for button faces at `dpi` (.NET `FontIcon`, 16 DIPs:
/// Segoe Fluent Icons, else Segoe MDL2 Assets).
pub(super) fn glyph_font(dpi: u32) -> HFONT {
    style::font(style::icon_face(), 16, FW_NORMAL, dpi)
}

/// Body text font for chrome controls at `dpi`: the system UI face at the
/// WinUI body size (14 DIPs).
pub(super) fn text_font(dpi: u32) -> HFONT {
    style::font(style::text_face(), 14, FW_NORMAL, dpi)
}

/// `body_strong` (14 DIPs SemiBold): the document name in the header.
pub(super) fn strong_font(dpi: u32) -> HFONT {
    style::font(style::text_face(), 14, FW_SEMIBOLD, dpi)
}

/// Caption font (12 DIPs, normal weight): the status bar, the find count,
/// the folder line of a recent file.
pub(super) fn caption_font(dpi: u32) -> HFONT {
    style::font(style::text_face(), 12, FW_NORMAL, dpi)
}

/// Section heading font (.NET `DocumentMapHeader`: 11 DIPs SemiBold; 12
/// here, the smallest size the Variable face renders crisply).
pub(super) fn heading_font(dpi: u32) -> HFONT {
    style::font(style::text_face(), 12, FW_SEMIBOLD, dpi)
}

/// The brand fonts: the wordmark (`type_scale::WORDMARK`: Segoe UI
/// Variable Display, 14 DIPs, SemiBold; UI-9) and the tagline (10 DIPs;
/// the tagline control stays hidden, UI-11).
pub(super) fn brand_fonts(dpi: u32) -> (HFONT, HFONT) {
    let token = type_scale::WORDMARK;
    let face = if style::text_face() == TypeFace::Text.names().0 {
        token.face.names().0
    } else {
        style::text_face()
    };
    (
        style::font(
            face,
            token.size,
            windows::Win32::Graphics::Gdi::FONT_WEIGHT(token.weight),
            dpi,
        ),
        style::font(style::text_face(), 10, FW_NORMAL, dpi),
    )
}

/// The brand image `size` pixels square, from the embedded PNG (an icon
/// resource may hold PNG data). `None` if it could not be decoded. The
/// caller destroys it.
pub(super) fn brand_icon(size: u32) -> Option<HICON> {
    let source = if size <= 64 {
        BRAND_PNG_64
    } else {
        BRAND_PNG_128
    };
    let size = i32::try_from(size).ok()?;
    // SAFETY: reads the embedded bytes during the call; the caller owns
    // and destroys the returned icon.
    unsafe { CreateIconFromResourceEx(source, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }.ok()
}

/// The brand symbol (.NET `BrandIcon`) and the command-bar dividers,
/// painted by the shell window itself: no child window and no UI
/// Automation element, so "Marknexia" is exposed once, by the wordmark
/// text. The fallback icon is destroyed on drop.
struct Brand {
    window: HWND,
    /// The 28-DIP slot after the sidebar toggle.
    rect: PixelRect,
    dividers: [PixelRect; 2],
    dpi: u32,
    icon: Option<HICON>,
}

impl Drop for Brand {
    fn drop(&mut self) {
        if let Some(icon) = self.icon.take() {
            // SAFETY: the icon was created for this struct and is no longer
            // painted (painting borrows the slot).
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

// Kept outside the shell state: painting never borrows it.
thread_local! {
    static BRAND: RefCell<Option<Brand>> = const { RefCell::new(None) };
}

fn invalidate(window: HWND, rect: PixelRect) {
    let area = to_rect(rect);
    // SAFETY: repaint request for this thread's window; the background is
    // erased first.
    let _ = unsafe { InvalidateRect(Some(window), Some(&area), true) };
}

fn to_rect(rect: PixelRect) -> RECT {
    RECT {
        left: i32::try_from(rect.x).unwrap_or(i32::MAX),
        top: i32::try_from(rect.y).unwrap_or(i32::MAX),
        right: i32::try_from(rect.right()).unwrap_or(i32::MAX),
        bottom: i32::try_from(rect.bottom()).unwrap_or(i32::MAX),
    }
}

/// The symbol's square (pixels) in the brand slot `rect` at `dpi`: 20
/// DIPs, 4 DIPs into the slot, centred in the bar's height.
fn symbol_rect(rect: PixelRect, dpi: u32) -> RECT {
    let size = dip(BRAND_SYMBOL, dpi).min(rect.height).min(rect.width);
    let left = rect.x + dip(BRAND_INSET, dpi).min(rect.width - size);
    let top = rect.y + (rect.height - size) / 2;
    to_rect(PixelRect {
        x: left,
        y: top,
        width: size,
        height: size,
    })
}

/// `layout`: the brand slot and the divider lines in `window` at `dpi`. A
/// DPI change makes a new fallback icon; the old and new places repaint.
fn set_brand(window: HWND, rect: PixelRect, dividers: [PixelRect; 2], dpi: u32) {
    let previous = BRAND.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return None;
        };
        let previous = slot.as_ref().map(|brand| (brand.rect, brand.dividers));
        match slot.as_mut() {
            Some(brand) if brand.dpi == dpi => {
                brand.window = window;
                brand.rect = rect;
                brand.dividers = dividers;
            }
            _ => {
                *slot = Some(Brand {
                    window,
                    rect,
                    dividers,
                    dpi,
                    icon: brand_icon(dip(BRAND_SYMBOL, dpi)),
                });
            }
        }
        previous
    });
    if previous != Some((rect, dividers)) {
        if let Some((rect, dividers)) = previous {
            invalidate(window, rect);
            dividers
                .into_iter()
                .for_each(|line| invalidate(window, line));
        }
        invalidate(window, rect);
        dividers
            .into_iter()
            .for_each(|line| invalidate(window, line));
    }
}

/// `WM_PAINT` of the shell window: the brand symbol and the dividers on
/// the background that `WM_ERASEBKGND` painted (the deck, or the system
/// window color in high contrast). `theme` is `None` while the state is
/// busy: the symbol then shows the fallback icon.
///
/// The symbol (UI-9) is vector data drawn through Direct2D, sharp at every
/// DPI. When Direct2D is not available the embedded PNG is drawn at the
/// symbol size. High contrast draws the same figures with GDI in system
/// colours only: the tile outline and the "M" in WindowText, the thread in
/// Highlight.
pub(super) fn paint_brand(window: HWND, theme: Option<EffectiveTheme>) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    BRAND.with(|slot| {
        let Ok(slot) = slot.try_borrow() else {
            return;
        };
        let Some(brand) = slot.as_ref().filter(|brand| brand.window == window) else {
            return;
        };
        let high_contrast = theme == Some(EffectiveTheme::HighContrast);
        let colors = theme.map(crate::theme::palette);
        if let Some(colors) = colors {
            let line = native_color(if high_contrast {
                ColorSpec::System(SystemColorRole::WindowText)
            } else {
                colors.hairline
            });
            for divider in brand.dividers {
                if divider.width > 0 && divider.height > 0 {
                    fill(dc, &to_rect(divider), line);
                }
            }
        }
        let symbol = symbol_rect(brand.rect, brand.dpi);
        if symbol.right <= symbol.left {
            return;
        }
        if high_contrast {
            paint_symbol_high_contrast(dc, &symbol);
            return;
        }
        // The Mica band (phase 6c, UI-45): the symbol with alpha on glass.
        if theme.is_some_and(render2d::enabled)
            && super::caption::band_is_mica()
            && render2d::paint_glass(dc, &symbol, brand.dpi, |canvas| canvas.symbol(&symbol))
        {
            return;
        }
        if let (Some(theme), Some(colors)) = (theme, colors)
            && render2d::enabled(theme)
            && render2d::paint(dc, &symbol, brand.dpi, |canvas| {
                canvas.fill(&symbol, native_color(colors.deck));
                canvas.symbol(&symbol);
            })
        {
            return;
        }
        let Some(icon) = brand.icon else {
            return;
        };
        let size = symbol.right - symbol.left;
        // SAFETY: the paint DC is valid until EndPaint; the icon is alive
        // while the slot is borrowed.
        let _ = unsafe {
            DrawIconEx(
                dc,
                symbol.left,
                symbol.top,
                icon,
                size,
                size,
                0,
                None,
                DI_NORMAL,
            )
        };
    });
    // The integrated frame's caption buttons on the title band (UI-39).
    super::caption::paint(window, dc, theme);
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(window, &paint) };
}

/// The symbol in high contrast (GDI, system colours only): the tile as a
/// one-pixel WindowText outline, the "M" filled with WindowText, the
/// thread line and nodes in Highlight.
fn paint_symbol_high_contrast(dc: windows::Win32::Graphics::Gdi::HDC, rect: &RECT) {
    use render2d::symbol;
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            CreatePen, CreateSolidBrush, DeleteObject, Ellipse, GetStockObject, NULL_BRUSH,
            PS_SOLID, Polygon, RoundRect,
        },
    };
    let text = native_color(ColorSpec::System(SystemColorRole::WindowText));
    let highlight = native_color(ColorSpec::System(SystemColorRole::Highlight));
    let size = (rect.right - rect.left) as f32;
    let (left, top) = (rect.left as f32, rect.top as f32);
    let point = |at: (f32, f32)| {
        let (x, y) = symbol::map(at, left, top, size);
        POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        }
    };
    let scale = size / (symbol::TILE[2] - symbol::TILE[0]);
    // SAFETY: GDI objects are made, selected, restored and deleted here on
    // the paint DC of this WM_PAINT.
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, text);
        let previous_pen = SelectObject(dc, HGDIOBJ(pen.0));
        let previous_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let corner = (symbol::TILE[4] * scale * 2.0).round() as i32;
        let _ = RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            corner,
            corner,
        );
        let brush = CreateSolidBrush(text);
        SelectObject(dc, HGDIOBJ(brush.0));
        let m: Vec<POINT> = symbol::M.iter().map(|at| point(*at)).collect();
        let _ = Polygon(dc, &m);
        let thread_pen = CreatePen(PS_SOLID, 1, highlight);
        let thread_brush = CreateSolidBrush(highlight);
        SelectObject(dc, HGDIOBJ(thread_pen.0));
        SelectObject(dc, HGDIOBJ(thread_brush.0));
        let [from, to, y, width] = symbol::LINE;
        let start = point((from, y - width / 2.0));
        let end = point((to, y + width / 2.0));
        let _ = windows::Win32::Graphics::Gdi::Rectangle(
            dc,
            start.x,
            start.y,
            end.x,
            end.y.max(start.y + 1),
        );
        let radius = (symbol::NODE_RADIUS * scale).round().max(1.0) as i32;
        for node in symbol::NODES {
            let centre = point(node);
            let _ = Ellipse(
                dc,
                centre.x - radius,
                centre.y - radius,
                centre.x + radius + 1,
                centre.y + radius + 1,
            );
        }
        SelectObject(dc, previous_pen);
        SelectObject(dc, previous_brush);
        for object in [pen.0, brush.0, thread_pen.0, thread_brush.0] {
            let _ = DeleteObject(HGDIOBJ(object));
        }
    }
}

/// `WM_DESTROY`: destroys the brand icon.
pub(super) fn clear_brand() {
    let brand = BRAND.with(|slot| slot.try_borrow_mut().ok().and_then(|mut slot| slot.take()));
    drop(brand);
}
/// The glyph box and the label box (pixels) of a button in `rect` with the
/// face `face`. An icon button centres its glyph in the whole target. A
/// labelled button (spec 5.3: 12-DIP padding, the glyph, 8 DIPs, the
/// label) has a 16-DIP glyph box 12 DIPs into the face, then 8 DIPs, then
/// the label up to 8 DIPs before the face's right edge.
pub(super) fn button_areas(
    rect: &RECT,
    face: &RECT,
    labelled: bool,
    dpi: u32,
) -> (RECT, Option<RECT>) {
    if !labelled {
        return (*rect, None);
    }
    let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap_or(0);
    let glyph = RECT {
        left: face.left + px(12),
        right: face.left + px(12) + px(16),
        ..*rect
    };
    let text = RECT {
        left: glyph.right + px(8),
        right: face.right - px(8),
        ..*rect
    };
    (glyph, Some(text))
}

/// The face of a button in its target `rect` (spec 5.3): 32 DIPs high,
/// centred; an icon button 36 DIPs wide, a labelled button the target's
/// width less 2 DIPs each side. Never larger than the target.
pub(super) fn face_rect(rect: &RECT, labelled: bool, dpi: u32) -> RECT {
    let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap_or(0);
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let face_width = if labelled {
        width - 2 * px(2)
    } else {
        px(ICON_FACE_WIDTH).min(width - 2 * px(2))
    }
    .max(0);
    let face_height = px(FACE_HEIGHT).min(height - 2 * px(2)).max(0);
    let left = rect.left + (width - face_width) / 2;
    let top = rect.top + (height - face_height) / 2;
    RECT {
        left,
        top,
        right: left + face_width,
        bottom: top + face_height,
    }
}

/// The focus ring rectangle of a `face` in its target `rect`: 1 DIP outside
/// the face plus the 2-DIP ring, kept inside the target.
fn ring_rect(face: &RECT, rect: &RECT, dpi: u32) -> RECT {
    let outset = i32::try_from(dip(1 + crate::theme::metrics::FOCUS_RING, dpi)).unwrap_or(3);
    RECT {
        left: (face.left - outset).max(rect.left),
        top: (face.top - outset).max(rect.top),
        right: (face.right + outset).min(rect.right),
        bottom: (face.bottom + outset).min(rect.bottom),
    }
}

/// Paints an owner-drawn chrome button (toolbar, sidebar row action,
/// diagnostics close): a WinUI-like face inside the 44-DIP target. A
/// labelled button has a subtle filled, bordered face; an icon button is
/// flat until hovered. `background` is the surface behind the button.
/// High contrast uses ButtonFace, ButtonText, Highlight and GrayText only.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_button(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    background: ColorSpec,
    glyph: char,
    label: Option<&str>,
    fonts: (HFONT, HFONT),
    dpi: u32,
) {
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
    let hot = !disabled && style::hot(item.hwndItem).is_some();
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap_or(0);
    let dc = item.hDC;
    let rect = item.rcItem;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    // The face sits centred inside the 44-DIP target (spec 5.3), rounded by
    // `radius::BUTTON` (6 DIPs).
    let face_rect = face_rect(&rect, label.is_some(), dpi);
    let radius = px(crate::theme::radius::BUTTON);
    let ring = ring_rect(&face_rect, &rect, dpi);
    let (face, border, text) = if high_contrast {
        use ColorSpec::System;
        use SystemColorRole as S;
        if pressed {
            (Some(System(S::Highlight)), None, System(S::HighlightText))
        } else if disabled {
            (
                None,
                label.map(|_| System(S::GrayText)),
                System(S::GrayText),
            )
        } else if hot {
            (None, Some(System(S::Highlight)), System(S::ButtonText))
        } else {
            (
                None,
                label.map(|_| System(S::ButtonText)),
                System(S::ButtonText),
            )
        }
    } else if disabled {
        (
            label.map(|_| colors.sheet),
            label.map(|_| colors.hairline),
            colors.text_tertiary,
        )
    } else if pressed {
        (
            Some(colors.deck_pressed),
            label.map(|_| colors.hairline),
            colors.text_secondary,
        )
    } else if hot {
        (
            Some(if label.is_some() {
                colors.sheet_subtle
            } else {
                colors.deck_hover
            }),
            label.map(|_| colors.hairline),
            colors.text,
        )
    } else {
        (
            label.map(|_| colors.sheet),
            label.map(|_| colors.hairline),
            colors.text,
        )
    };
    let backdrop = if high_contrast {
        ColorSpec::System(SystemColorRole::ButtonFace)
    } else {
        background
    };
    // The hover fade (UI-58): while it runs, the face is between its rest
    // and hover colours. No fade in high contrast, pressed or disabled.
    let face: Option<windows::Win32::Foundation::COLORREF> = match style::hover_fade(item.hwndItem)
    {
        Some(amount) if !high_contrast && !pressed && !disabled => {
            let rest = native_color(label.map_or(background, |_| colors.sheet));
            let hover = native_color(if label.is_some() {
                colors.sheet_subtle
            } else {
                colors.deck_hover
            });
            Some(super::tab_look::mix(rest, hover, amount))
        }
        _ => face.map(native_color),
    };
    let (glyph_area, text_area) = button_areas(&rect, &face_rect, label.is_some(), dpi);
    // Direct2D (UI-7): antialiased faces with the theme radius, DirectWrite
    // text, and a `primary` focus ring. Falls back to GDI below.
    if render2d::enabled(theme)
        && render2d::paint(dc, &rect, dpi, |canvas| {
            let radius = canvas.px(crate::theme::radius::BUTTON);
            canvas.fill(&rect, native_color(backdrop));
            if let Some(face) = face {
                canvas.fill_round(&face_rect, face, radius);
            }
            if let Some(border) = border {
                canvas.stroke_round(&face_rect, native_color(border), radius, 1);
            }
            let text = native_color(text);
            canvas.glyph(glyph, &glyph_area, text, type_scale::ICON.size);
            if let (Some(label), Some(text_area)) = (label, text_area) {
                canvas.text(
                    label,
                    &text_area,
                    text,
                    Font::new(type_scale::BODY, Align::Leading),
                );
            }
            if focus {
                canvas.focus_ring(&ring, native_color(colors.primary), radius + px(3));
            }
        })
    {
        return;
    }
    fill(dc, &rect, native_color(backdrop));
    if let Some(face) = face {
        style::fill_round(dc, &face_rect, face, radius);
    }
    if let Some(border) = border {
        style::frame_round(dc, &face_rect, native_color(border), radius);
    }
    // SAFETY: the DC and rectangle come from WM_DRAWITEM and are valid for
    // this message; the previous font is selected back.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, native_color(text));
        let previous = SelectObject(dc, HGDIOBJ(fonts.0.0));
        let mut glyph_text: Vec<u16> = glyph.to_string().encode_utf16().collect();
        let mut glyph_area = glyph_area;
        super::style::draw_text(
            dc,
            &mut glyph_text,
            &mut glyph_area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        if let (Some(label), Some(mut text_area)) = (label, text_area) {
            SelectObject(dc, HGDIOBJ(fonts.1.0));
            let mut label: Vec<u16> = label.encode_utf16().collect();
            super::style::draw_text(
                dc,
                &mut label,
                &mut text_area,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
        SelectObject(dc, previous);
    }
    if focus {
        // A 2-pixel focus ring, as the WinUI focus visual.
        let ring = native_color(if high_contrast {
            ColorSpec::System(SystemColorRole::ButtonText)
        } else {
            colors.text
        });
        style::frame_round(dc, &style::inset(&face_rect, -1, -1), ring, radius + 1);
        style::frame_round(dc, &face_rect, ring, radius);
    }
}

/// Repaints the one-pixel line at the bottom of a button that spans a bar
/// with a bottom line (the command bar, the find bar), so the line stays
/// continuous under the buttons: the border color, WindowText in high
/// contrast (as the shell window paints it).
pub(super) fn bar_line(item: &DRAWITEMSTRUCT, theme: EffectiveTheme, colors: Palette) {
    let line = if theme == EffectiveTheme::HighContrast {
        ColorSpec::System(SystemColorRole::WindowText)
    } else {
        colors.hairline
    };
    let rect = item.rcItem;
    fill(
        item.hDC,
        &RECT {
            top: rect.bottom - 1,
            ..rect
        },
        native_color(line),
    );
}

/// The Segoe Fluent Icons glyph of a theme choice (spec 5.3): half circle
/// for System, sun for the light themes, moon for the dark ones.
#[must_use]
pub(super) fn theme_glyph(choice: crate::theme::ThemePreference) -> char {
    use crate::theme::ThemePreference as T;
    match choice {
        T::System => '\u{E793}',
        T::Light | T::Sepia => '\u{E706}',
        T::Dark | T::Dusk => '\u{E708}',
    }
}

/// The theme choice shown in list position `index`.
fn theme_choice(index: usize) -> Option<crate::theme::ThemePreference> {
    crate::theme::ThemePreference::ALL.get(index).copied()
}

/// The text of list item `index` of the theme combo box `combo`.
fn theme_text(combo: HWND, index: usize) -> String {
    const CB_GETLBTEXT: u32 = 0x0148;
    const CB_GETLBTEXTLEN: u32 = 0x0149;
    let length = usize::try_from(send(combo, CB_GETLBTEXTLEN, index, 0).0).unwrap_or(0);
    let mut buffer = vec![0_u16; length + 1];
    let copied = send(combo, CB_GETLBTEXT, index, buffer.as_mut_ptr() as isize).0;
    buffer.truncate(usize::try_from(copied).unwrap_or(0));
    String::from_utf16_lossy(&buffer)
}

/// The boxes (pixels) of the theme field's content in its `face`: the
/// glyph, the value and the chevron (spec 5.3). In the compact layout the
/// glyph alone is centred in the face.
pub(super) fn theme_field_areas(
    face: &RECT,
    compact: bool,
    dpi: u32,
) -> (RECT, Option<(RECT, RECT)>) {
    let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap_or(0);
    if compact {
        return (*face, None);
    }
    let glyph = RECT {
        left: face.left + px(8),
        right: face.left + px(8) + px(16),
        ..*face
    };
    let chevron = RECT {
        left: face.right - px(8) - px(12),
        right: face.right - px(8),
        ..*face
    };
    let label = RECT {
        left: glyph.right + px(8),
        right: chevron.left - px(4),
        ..*face
    };
    (glyph, Some((label, chevron)))
}

/// Paints one drop-down item of the theme selector (the field paints in
/// [`paint_theme_field`]): the theme glyph, the name and, on the current
/// choice, the `primary` check mark `E73E`; a hovered row is `deck_hover`
/// on the `sheet` list. High contrast uses Highlight / HighlightText and
/// Window / WindowText with GDI text. A field request (when the default
/// paint runs, high contrast or a busy state) draws the value with the
/// glyph.
pub(super) fn draw_theme_item(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    font: HFONT,
    dpi: u32,
    compact: bool,
) {
    const CB_GETCURSEL: u32 = 0x0147;
    const ODS_COMBOBOXEDIT: u32 = 0x1000;
    let field = item.itemState.0 & ODS_COMBOBOXEDIT != 0;
    let selected = !field && item.itemState.0 & ODS_SELECTED.0 != 0;
    let high_contrast = theme == EffectiveTheme::HighContrast;
    let (background, text) = {
        use ColorSpec::System;
        use SystemColorRole as S;
        match (high_contrast, selected) {
            (true, true) => (System(S::Highlight), System(S::HighlightText)),
            (true, false) => (System(S::Window), System(S::WindowText)),
            (false, true) => (colors.deck_hover, colors.text),
            (false, false) if field => (colors.deck, colors.text),
            (false, false) => (colors.sheet, colors.text),
        }
    };
    let dc = item.hDC;
    let rect = item.rcItem;
    let index = usize::try_from(item.itemID as i32).ok();
    let value = index
        .map(|index| theme_text(item.hwndItem, index))
        .unwrap_or_default();
    let glyph = index.and_then(theme_choice).map(theme_glyph);
    let current = !field
        && index.is_some_and(|index| {
            usize::try_from(send(item.hwndItem, CB_GETCURSEL, 0, 0).0).ok() == Some(index)
        });
    let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap_or(0);
    let glyph_box = RECT {
        left: rect.left + px(12),
        right: rect.left + px(28),
        ..rect
    };
    let check_box = RECT {
        left: rect.right - px(28),
        right: rect.right - px(12),
        ..rect
    };
    let label_box = RECT {
        left: glyph_box.right + px(8),
        right: check_box.left - px(4),
        ..rect
    };
    let shown = if field && compact {
        String::new()
    } else {
        value
    };
    let focus =
        !field && item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    // Direct2D (UI-7, UI-8): DirectWrite text and Fluent glyphs; a
    // drop-down item's focus is a `primary` ring. Falls back to GDI below.
    if render2d::enabled(theme)
        && render2d::paint(dc, &rect, dpi, |canvas| {
            let color = native_color(text);
            canvas.fill(&rect, native_color(background));
            if let Some(glyph) = glyph {
                canvas.glyph(glyph, &glyph_box, color, type_scale::ICON.size);
            }
            canvas.text(
                &shown,
                &label_box,
                color,
                Font::new(type_scale::BODY, Align::Leading),
            );
            if current {
                canvas.glyph(
                    '\u{E73E}',
                    &check_box,
                    native_color(colors.primary),
                    type_scale::ICON.size,
                );
            }
            if focus {
                let radius = canvas.px(crate::theme::radius::CONTROL);
                canvas.focus_ring(&rect, native_color(colors.primary), radius);
            }
        })
    {
        return;
    }
    fill(dc, &rect, native_color(background));
    let mut area = RECT {
        left: rect.left + px(10),
        ..rect
    };
    let mut wide_text: Vec<u16> = shown.encode_utf16().collect();
    if current {
        wide_text.extend(" \u{2713}".encode_utf16());
    }
    // SAFETY: the DC is valid for WM_DRAWITEM; the previous font is
    // selected back.
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, native_color(text));
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        super::style::draw_text(
            dc,
            &mut wide_text,
            &mut area,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(dc, previous);
        if focus {
            let _ = DrawFocusRect(dc, &rect);
        }
    }
}

/// Subclass id of the theme field's own paint (UI-8).
const THEME_FIELD_SUBCLASS: usize = 0x4D58_0A02;

/// Paints the theme combo box's selection field itself (UI-8): no system
/// frame or arrow; a face 32 DIPs high with the theme glyph, the value and
/// the chevron `E70D` (spec 5.3). High contrast, a busy state or a missing
/// Direct2D engine keep the system paint (with the owner-drawn field).
pub(super) fn own_theme_field(combo: HWND) {
    // SAFETY: subclasses a control of this thread; the procedure is
    // removed at WM_NCDESTROY.
    let _ = unsafe {
        windows::Win32::UI::Shell::SetWindowSubclass(
            combo,
            Some(theme_field_proc),
            THEME_FIELD_SUBCLASS,
            0,
        )
    };
}

/// What the theme field paint reads from the shell: theme, palette, DPI
/// and the compact layout. `None` while the state is busy.
fn theme_field_inputs(combo: HWND) -> Option<(EffectiveTheme, Palette, u32, bool)> {
    let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(combo) }.ok()?;
    // SAFETY: the parent is this thread's shell window; the helper returns
    // a scoped strong reference and no borrow.
    let state = unsafe { super::app_state_handle(parent) }?;
    let state = state.try_borrow().ok()?;
    Some((
        state.theme,
        crate::theme::palette(state.theme),
        state.dpi,
        state.chrome.compact == Some(true),
    ))
}

unsafe extern "system" fn theme_field_proc(
    window: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::{
        Foundation::LRESULT,
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass},
            WindowsAndMessaging::{WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT},
        },
    };
    const WM_MOUSELEAVE: u32 = 0x02A3;
    let owned = || theme_field_inputs(window).filter(|(theme, ..)| render2d::enabled(*theme));
    match message {
        WM_PAINT => {
            if let Some(inputs) = owned()
                && paint_theme_field(window, inputs)
            {
                return LRESULT(0);
            }
            // SAFETY: the default paint of this subclassed control.
            unsafe { DefSubclassProc(window, message, wparam, lparam) }
        }
        WM_ERASEBKGND if owned().is_some() => LRESULT(1),
        WM_NCDESTROY => {
            // SAFETY: removes this procedure from its own control.
            let _ = unsafe {
                RemoveWindowSubclass(window, Some(theme_field_proc), THEME_FIELD_SUBCLASS)
            };
            // SAFETY: as above.
            unsafe { DefSubclassProc(window, message, wparam, lparam) }
        }
        _ => {
            // SAFETY: the default handling of this subclassed control.
            let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
            // The combo box repaints its field for these itself; paint the
            // owned field over it again.
            const CB_SETCURSEL: u32 = 0x014E;
            const CB_SHOWDROPDOWN: u32 = 0x014F;
            const WM_UPDATEUISTATE: u32 = 0x0128;
            use windows::Win32::UI::WindowsAndMessaging::{
                WM_CAPTURECHANGED, WM_CHAR, WM_ENABLE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
                WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SETFOCUS, WM_SYSKEYDOWN,
            };
            if matches!(
                message,
                WM_SETFOCUS
                    | WM_KILLFOCUS
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_KEYDOWN
                    | WM_KEYUP
                    | WM_SYSKEYDOWN
                    | WM_CHAR
                    | WM_ENABLE
                    | WM_CAPTURECHANGED
                    | WM_MOUSELEAVE
                    | WM_UPDATEUISTATE
                    | CB_SETCURSEL
                    | CB_SHOWDROPDOWN
            ) {
                // SAFETY: repaint request for this thread's own control.
                let _ = unsafe { InvalidateRect(Some(window), None, false) };
            }
            result
        }
    }
}

/// `WM_PAINT` of the owned theme field: the deck, a face that is
/// `deck_hover` while hovered and `deck_pressed` while the list is open,
/// the glyph, the value, the chevron and a `primary` focus ring with
/// keyboard cues. `false` when Direct2D could not paint (the caller then
/// runs the system paint).
fn paint_theme_field(window: HWND, inputs: (EffectiveTheme, Palette, u32, bool)) -> bool {
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::GetClientRect,
    };
    const CB_GETCURSEL: u32 = 0x0147;
    const CB_GETDROPPEDSTATE: u32 = 0x0157;
    const WM_QUERYUISTATE: u32 = 0x0129;
    const UISF_HIDEFOCUS: isize = 1;
    let (theme, colors, dpi, compact) = inputs;
    let mut client = RECT::default();
    // SAFETY: reads this thread's own control.
    if unsafe { GetClientRect(window, &mut client) }.is_err() {
        return false;
    }
    let index = usize::try_from(send(window, CB_GETCURSEL, 0, 0).0).ok();
    let value = index
        .map(|index| theme_text(window, index))
        .unwrap_or_default();
    let glyph = index.and_then(theme_choice).map(theme_glyph);
    let dropped = send(window, CB_GETDROPPEDSTATE, 0, 0).0 != 0;
    let hot = style::hot(window).is_some();
    // SAFETY: plain focus query on this thread.
    let focus = unsafe { GetFocus() } == window
        && send(window, WM_QUERYUISTATE, 0, 0).0 & UISF_HIDEFOCUS == 0;
    let face = face_rect(&client, true, dpi);
    let fill_color = if dropped {
        Some(colors.deck_pressed)
    } else if hot {
        Some(colors.deck_hover)
    } else {
        None
    };
    let (glyph_box, rest) = theme_field_areas(&face, compact, dpi);
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this control's WM_PAINT.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    let drawn = render2d::paint(dc, &client, dpi, |canvas| {
        let radius = canvas.px(crate::theme::radius::BUTTON);
        let text = native_color(colors.text);
        canvas.fill(&client, native_color(colors.deck));
        if let Some(fill_color) = fill_color {
            canvas.fill_round(&face, native_color(fill_color), radius);
        }
        if let Some(glyph) = glyph {
            canvas.glyph(glyph, &glyph_box, text, type_scale::ICON.size);
        }
        if let Some((label, chevron)) = rest {
            canvas.text(
                &value,
                &label,
                text,
                Font::new(type_scale::BODY, Align::Leading),
            );
            canvas.glyph(
                '\u{E70D}',
                &chevron,
                native_color(colors.text_secondary),
                type_scale::ICON_SMALL.size,
            );
        }
        if focus {
            let ring = ring_rect(&face, &client, dpi);
            canvas.focus_ring(&ring, native_color(colors.primary), radius + canvas.px(3));
        }
    });
    if !drawn {
        // The system paint follows: the whole field repaints.
        // SAFETY: repaint request for this thread's own control.
        let _ = unsafe { InvalidateRect(Some(window), None, true) };
    }
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(window, &paint) };
    let _ = theme;
    drawn
}

/// Glyph and label for an owner-drawn toolbar button id, including the
/// Open button (`ShellControls::command`). `compact` drops the labels.
pub(super) fn button_face(id: usize, compact: bool) -> Option<(char, Option<&'static str>)> {
    let face = if id == COMMAND_OPEN_ID {
        Some(OPEN_FACE)
    } else {
        BUTTONS
            .iter()
            .find(|button| button.id == id)
            .map(|button| (button.glyph, button.label))
    };
    face.map(|(glyph, label)| (glyph, label.filter(|_| !compact)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_collapses_the_wordmark_labels_and_theme_value() {
        let compact = plan(true, 600);
        assert!(!compact.details && !compact.labels);
        // The theme field shows its glyph only (UI-8; was 86).
        assert_eq!(compact.theme_width, 44);
        let wide = plan(false, 1200);
        assert!(wide.details && wide.labels);
        // Glyph, value and chevron (UI-8; was 150 with "Theme: ").
        assert_eq!(wide.theme_width, 120);
    }

    #[test]
    fn a_crowded_wide_bar_drops_the_wordmark_and_keeps_the_labels() {
        // Every wide bar (720 DIPs and more, the compact breakpoint) has
        // room for the whole bar.
        for width in 720..=2000 {
            assert_eq!(
                plan(false, width),
                Plan {
                    details: true,
                    labels: true,
                    theme_width: 120
                },
                "width={width}"
            );
        }
        // Narrower than that (interface zoom): the wordmark goes first and
        // never returns while the bar shrinks; labels and the field stay.
        let mut previous = plan(false, 720);
        let mut dropped = false;
        for width in (300..720).rev() {
            let current = plan(false, width);
            assert!(current.labels);
            assert_eq!(current.theme_width, 120);
            assert!(previous.details || !current.details);
            dropped |= !current.details;
            previous = current;
        }
        assert!(dropped);
    }

    #[test]
    fn button_faces_and_content_boxes_scale_with_the_dpi() {
        // An icon button: a 36 x 32 face centred in the 44 x 44 target; the
        // glyph is centred in the whole target.
        let target = RECT {
            left: 100,
            top: 0,
            right: 144,
            bottom: 44,
        };
        let face = face_rect(&target, false, 96);
        assert_eq!(
            (face.left, face.top, face.right, face.bottom),
            (104, 6, 140, 38)
        );
        assert_eq!(button_areas(&target, &face, false, 96), (target, None));
        // The focus ring stays inside the target, 1 DIP outside the face.
        let ring = ring_rect(&face, &target, 96);
        assert_eq!(
            (ring.left, ring.top, ring.right, ring.bottom),
            (101, 3, 143, 41)
        );
        // A labelled button at 100%, 150% and 200%: face 2 DIPs inside the
        // target's sides and 32 DIPs high; glyph box 12 DIPs into the face
        // and 16 wide, then 8 DIPs, label to 8 DIPs before the face's right
        // edge; both span the target's height.
        for (dpi, glyph_box, text_box) in [
            (96, (14, 30), (38, 190)),
            (144, (21, 45), (57, 185)),
            (192, (28, 60), (76, 180)),
        ] {
            let px = |value: u32| i32::try_from(dip(value, dpi)).unwrap();
            let target = RECT {
                left: 0,
                top: 0,
                right: 200,
                bottom: px(44),
            };
            let face = face_rect(&target, true, dpi);
            assert_eq!(face.bottom - face.top, px(32), "dpi={dpi}");
            assert_eq!((face.left, face.right), (px(2), 200 - px(2)), "dpi={dpi}");
            let (glyph, text) = button_areas(&target, &face, true, dpi);
            let text = text.expect("a labelled button has a label box");
            assert_eq!((glyph.left, glyph.right), glyph_box, "dpi={dpi}");
            assert_eq!((text.left, text.right), text_box, "dpi={dpi}");
            assert_eq!((glyph.top, glyph.bottom), (target.top, target.bottom));
            assert_eq!((text.top, text.bottom), (target.top, target.bottom));
        }
        // A target smaller than the face keeps the face inside it.
        let small = RECT {
            left: 0,
            top: 0,
            right: 24,
            bottom: 24,
        };
        let face = face_rect(&small, false, 96);
        assert!(face.left >= 0 && face.right <= 24 && face.top >= 0 && face.bottom <= 24);
    }

    #[test]
    fn the_theme_field_shows_glyph_value_and_chevron() {
        use crate::theme::ThemePreference as T;
        assert_eq!(theme_glyph(T::System), '\u{E793}');
        assert_eq!(theme_glyph(T::Light), '\u{E706}');
        assert_eq!(theme_glyph(T::Dark), '\u{E708}');
        let face = RECT {
            left: 2,
            top: 6,
            right: 118,
            bottom: 38,
        };
        let (glyph, rest) = theme_field_areas(&face, false, 96);
        let (label, chevron) = rest.expect("the wide field has a value");
        assert_eq!((glyph.left, glyph.right), (10, 26));
        assert_eq!((label.left, label.right), (34, 94));
        assert_eq!((chevron.left, chevron.right), (98, 110));
        let (glyph, rest) = theme_field_areas(&face, true, 96);
        assert_eq!(glyph, face);
        assert!(rest.is_none());
    }

    #[test]
    fn the_brand_symbol_and_dividers_sit_on_the_four_dip_grid() {
        for dpi in [96, 120, 144, 192] {
            let slot = PixelRect {
                x: dip(56, dpi),
                y: 0,
                width: dip(28, dpi),
                height: dip(44, dpi),
            };
            let symbol = symbol_rect(slot, dpi);
            let size = i32::try_from(dip(20, dpi)).unwrap();
            assert_eq!(symbol.right - symbol.left, size, "dpi={dpi}");
            assert_eq!(symbol.bottom - symbol.top, size, "dpi={dpi}");
            assert_eq!(
                symbol.left,
                i32::try_from(dip(56, dpi) + dip(4, dpi)).unwrap()
            );
            let line = divider_line(
                PixelRect {
                    x: 0,
                    y: 0,
                    width: dip(8, dpi),
                    height: dip(44, dpi),
                },
                dpi,
            );
            assert_eq!(line.width, (dpi / 96).max(1));
            assert_eq!(line.height, dip(20, dpi));
        }
    }

    #[test]
    fn the_open_button_face_follows_dotnet() {
        assert_eq!(
            button_face(COMMAND_OPEN_ID, false),
            Some(('\u{E8E5}', Some("Open")))
        );
        assert_eq!(button_face(COMMAND_OPEN_ID, true), Some(('\u{E8E5}', None)));
        assert_eq!(button_face(ID_OPEN_FOLDER, true), Some(('\u{ED25}', None)));
        assert_eq!(button_face(ID_BACK, false), Some(('\u{E72B}', None)));
    }
}
