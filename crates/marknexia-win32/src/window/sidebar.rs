//! The sidebar (.NET `MainSplitView.Pane`): a view selector, a heading, the
//! document outline, the repository tree and the recent files, and the
//! resize handle. Every control is a native comctl32/user32 control, so UI
//! Automation comes from the platform proxies.
//!
//! Every function that sends a message to a control is called without an
//! `AppState` borrow: controls notify the parent window synchronously.

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, ClientToScreen, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
            DT_SINGLELINE, DT_VCENTER, EndPaint, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
            ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        UI::{
            Controls::{
                DRAWITEMSTRUCT, HTREEITEM, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, TCITEMW,
                TVI_LAST, TVI_ROOT, TVIF_CHILDREN, TVIF_PARAM, TVIF_TEXT, TVINSERTSTRUCTW,
                TVINSERTSTRUCTW_0, TVITEMEXW_CHILDREN, TVITEMW,
            },
            Input::KeyboardAndMouse::{GetFocus, ReleaseCapture, SetCapture},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DefWindowProcW, GetClientRect, GetCursorPos, GetParent, IDC_SIZEWE, LoadCursorW,
                RegisterClassW, SetCursor, WINDOW_STYLE, WM_CAPTURECHANGED, WM_ERASEBKGND,
                WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY,
                WM_PAINT, WM_SETCURSOR, WM_SETFOCUS, WNDCLASSW, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};

use super::{
    WindowError, app_state_handle, child_style,
    chrome::{
        self, ID_COPY_ANCHOR, ID_FILTER, ID_FILTER_LABEL, ID_OUTLINE, ID_OUTLINE_LABEL, ID_RECENT,
        ID_RECENT_LABEL, ID_REVEAL, ID_SIDEBAR_HEADER, ID_SPLITTER, ID_TREE, ID_TREE_LABEL,
        SidebarControls, dip, send, set_bounds, wide,
    },
    create_child, fill, native_color, render2d, style,
};
use crate::{
    chrome_model::{OutlineEntry, SidebarMode, TreeNode, sidebar_resize_key},
    layout::PixelRect,
    theme::{ColorSpec, EffectiveTheme, Palette, SystemColorRole, TypeToken},
    tree_filter::FilterEntry,
};

pub(super) const SPLITTER_CLASS: PCWSTR = w!("MarknexiaRustSplitter");

const TCS_FIXEDWIDTH: u32 = 0x0400;
const TCS_FOCUSONBUTTONDOWN: u32 = 0x1000;
const TCIF_TEXT: u32 = 0x1;
const TCM_INSERTITEMW: u32 = 0x133E;
const TCM_SETCURSEL: u32 = 0x130C;
const TCM_SETITEMSIZE: u32 = 0x1329;
const SS_NOPREFIX: u32 = 0x80;
const SS_CENTERIMAGE: u32 = 0x200;
const LBS_NOTIFY: u32 = 0x1;
const LBS_OWNERDRAWFIXED: u32 = 0x10;
const LBS_HASSTRINGS: u32 = 0x40;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;
const WS_VSCROLL: u32 = 0x0020_0000;
const TVS_HASBUTTONS: u32 = 0x1;
const TVS_LINESATROOT: u32 = 0x4;
const TVS_SHOWSELALWAYS: u32 = 0x20;
const LB_ADDSTRING: u32 = 0x0180;
const LB_RESETCONTENT: u32 = 0x0184;
const LB_GETCURSEL: u32 = 0x0188;
const LB_GETTEXT: u32 = 0x0189;
const LB_GETTEXTLEN: u32 = 0x018A;
const LB_GETCOUNT: u32 = 0x018B;
const LB_SETITEMDATA: u32 = 0x019A;
const LB_SETITEMHEIGHT: u32 = 0x01A0;
const TVM_INSERTITEMW: u32 = 0x1132;
const TVM_DELETEITEM: u32 = 0x1101;
const TVM_EXPAND: u32 = 0x1102;
const TVM_SETITEMHEIGHT: u32 = 0x111B;
const TVM_GETNEXTITEM: u32 = 0x110A;
const TVM_GETITEMW: u32 = 0x113E;
const TVM_HITTEST: u32 = 0x1111;
const TVM_SELECTITEM: u32 = 0x110B;
const TVM_GETITEMRECT: u32 = 0x1104;
const TVM_ENSUREVISIBLE: u32 = 0x1114;
const TVE_EXPAND: usize = 0x2;
const TVGN_ROOT: usize = 0x0;
const TVGN_NEXT: usize = 0x1;
const TVGN_CHILD: usize = 0x4;
const TVGN_CARET: usize = 0x9;
const WM_SETREDRAW: u32 = 0x000B;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETCUEBANNER: u32 = 0x1501;
const ES_AUTOHSCROLL: u32 = 0x80;
/// The filter box holds at most this many UTF-16 units.
const FILTER_LIMIT: usize = 256;
/// The filter row above the tree: a 32-DIP field with 4 DIPs above and
/// below (spec 5.5, the P3 find-field look).
const FILTER_ROW: u32 = 40;
const FILTER_BOX: u32 = 32;
/// The search glyph's slot at the field's left, and the borderless edit's
/// height inside the field (as the find field, UI-16).
const FILTER_GLYPH: u32 = 28;
const FILTER_EDIT: u32 = 20;
/// The sidebar's padding left and right (spec 5.5), in DIPs.
const PANE_PADDING: u32 = 8;
/// `TVHT_ONITEMICON | TVHT_ONITEMLABEL | TVHT_ONITEMSTATEICON`.
const TVHT_ONITEM: u32 = 0x46;
/// `TVHT_ONITEMRIGHT`: the row right of the label. The rows are painted
/// as full-width pills with the name inside (`draw_tree_item`), so a click
/// anywhere on the pill counts as a click on the item.
const TVHT_ONITEMRIGHT: u32 = 0x20;
/// Height of the heading row above the list, in DIPs (spec 5.5, D-3): it
/// holds the row action button, 44 DIPs wide and as high as the row.
const HEADER_HEIGHT: u32 = 36;
/// The left inset of the heading, in DIPs (the pane padding and 8).
const TEXT_INSET: u32 = 16;
/// Sidebar list and tree rows (spec 3.7, owner decision D-3; were 44 for
/// the lists and 32 for the tree).
const LIST_ROW: u32 = crate::theme::metrics::LIST_ROW;
/// Recent files: two lines, name over folder (spec 5.5).
const RECENT_ROW: u32 = crate::theme::metrics::LIST_ROW_TWO_LINE;
/// The tree's indent step (spec 5.5; was 12).
const TREE_INDENT: u32 = 16;
/// Row pills: inset 4 DIPs from the list edge and 2 from the row edge.
const PILL_INSET_X: u32 = 4;
const PILL_INSET_Y: u32 = 2;
/// The outline's reading thread: its centre line, 20 DIPs in; the text
/// starts 36 DIPs in, 14 more per heading level (spec 5.5).
const THREAD_X: u32 = 20;
const OUTLINE_TEXT: u32 = 36;
/// The halo around the current heading's node.
const NODE_HALO: u32 = 3;
/// The segmented view selector's track height (spec 5.5).
const SEGMENT_TRACK: u32 = 32;
/// Space between the track edge and a segment.
const SEGMENT_INSET: u32 = 2;
const TVS_FULLROWSELECT: u32 = 0x1000;
const TVS_TRACKSELECT: u32 = 0x200;
/// No horizontal scrolling: long names end in an ellipsis instead.
const TVS_NOHSCROLL: u32 = 0x8000;
const TVM_SETINDENT: u32 = 0x1107;
const TVM_SETEXTENDEDSTYLE: u32 = 0x112C;
const TVS_EX_DOUBLEBUFFER: isize = 0x4;
/// Hides the expand chevrons while the pointer is outside the tree. Not
/// used: the WinUI `TreeView` of .NET always shows them, and with it the
/// chevrons vanished as soon as the pointer moved to the document (for
/// example to follow a link), which looked like a lost tree.
#[cfg(test)]
const TVS_EX_FADEINOUTEXPANDOS: isize = 0x40;
const TREE_EXTENDED: isize = TVS_EX_DOUBLEBUFFER;
const BS_OWNERDRAW: u32 = 0x0B;

/// The view selector (.NET `SidebarModeSelector`, a two-tab `TabView`; the
/// third tab is CHROME-1). It is the `ShellControls::sidebar` control, so F6
/// focus lands on it. Named "Sidebar view" as in .NET.
pub(super) fn create_mode_selector(parent: HWND, instance: HINSTANCE) -> Result<HWND, WindowError> {
    use windows::Win32::UI::Controls::{
        ICC_STANDARD_CLASSES, ICC_TAB_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX,
        InitCommonControlsEx,
    };
    let classes = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES | ICC_TAB_CLASSES | ICC_TREEVIEW_CLASSES,
    };
    // SAFETY: registers the comctl32 classes used by the sidebar before any
    // of them is created; the struct is a live local.
    let _ = unsafe { InitCommonControlsEx(&classes) };
    let selector = create_child(
        parent,
        instance,
        w!("SysTabControl32"),
        w!("Sidebar view"),
        WINDOW_STYLE(
            WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | TCS_FIXEDWIDTH | TCS_FOCUSONBUTTONDOWN,
        ),
        1003,
    )?;
    for (index, mode) in SidebarMode::ALL.iter().enumerate() {
        let mut text = wide(mode.label());
        let item = TCITEMW {
            mask: windows::Win32::UI::Controls::TCITEMHEADERA_MASK(TCIF_TEXT),
            pszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        };
        send(
            selector,
            TCM_INSERTITEMW,
            index,
            std::ptr::from_ref(&item) as isize,
        );
    }
    Ok(selector)
}

pub(super) fn create(parent: HWND, instance: HINSTANCE) -> Result<SidebarControls, WindowError> {
    let header = create_child(
        parent,
        instance,
        w!("STATIC"),
        w!("Document Map"),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_NOPREFIX | SS_CENTERIMAGE),
        ID_SIDEBAR_HEADER as isize,
    )?;
    // The UIA and MSAA proxies name a list box or tree view from the
    // static label just before it in z-order (`chrome::order_controls`).
    // These zero-size labels carry the .NET `AutomationProperties.Name`;
    // the visible heading keeps the .NET heading text ("Document Map").
    let label = |text: PCWSTR, id: usize| {
        create_child(
            parent,
            instance,
            w!("STATIC"),
            text,
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_NOPREFIX),
            id as isize,
        )
    };
    let outline_label = label(w!("Document outline"), ID_OUTLINE_LABEL)?;
    let tree_label = label(w!("Repository files"), ID_TREE_LABEL)?;
    let recent_label = label(w!("Recent Markdown files"), ID_RECENT_LABEL)?;
    let list_style = WS_CHILD.0 | WS_TABSTOP.0 | WS_VSCROLL | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT;
    let outline = create_child(
        parent,
        instance,
        w!("LISTBOX"),
        w!("Document outline"),
        WINDOW_STYLE(list_style | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS),
        ID_OUTLINE as isize,
    )?;
    let tree = create_child(
        parent,
        instance,
        w!("SysTreeView32"),
        w!("Repository files"),
        WINDOW_STYLE(
            // Chevrons, no lines, full-row hover and selection. The rows
            // are painted by `draw_tree_item` (NM_CUSTOMDRAW); the control
            // keeps the items, keys, hit testing and UI Automation.
            WS_CHILD.0
                | WS_TABSTOP.0
                | TVS_HASBUTTONS
                | TVS_LINESATROOT
                | TVS_SHOWSELALWAYS
                | TVS_FULLROWSELECT
                | TVS_TRACKSELECT
                | TVS_NOHSCROLL,
        ),
        ID_TREE as isize,
    )?;
    let recent = create_child(
        parent,
        instance,
        w!("LISTBOX"),
        w!("Recent Markdown files"),
        // Owner-drawn (name above folder); the item text, which names the
        // UI Automation item, stays the full path.
        WINDOW_STYLE(list_style | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS),
        ID_RECENT as isize,
    )?;
    send(
        tree,
        TVM_SETEXTENDEDSTYLE,
        TREE_EXTENDED as usize,
        TREE_EXTENDED,
    );
    // The .NET row buttons (CHROME-3), one per view: each acts on the
    // selected row of its list. Shown with their view by `layout`.
    let action = |name: PCWSTR, id: usize| {
        create_child(
            parent,
            instance,
            w!("BUTTON"),
            name,
            WINDOW_STYLE(child_style(BS_OWNERDRAW).0 & !WS_VISIBLE.0),
            id as isize,
        )
    };
    let copy_anchor = action(w!("Copy heading anchor"), ID_COPY_ANCHOR)?;
    let reveal = action(w!("Reveal in File Explorer"), ID_REVEAL)?;
    let splitter = create_child(
        parent,
        instance,
        SPLITTER_CLASS,
        w!("Resize sidebar"),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0),
        ID_SPLITTER as isize,
    )?;
    // The splitter shows its line under the pointer (`paint_splitter`).
    style::track_hover(splitter, style::HoverKind::Button);
    // The filter box above the repository tree. Shown by `layout` in the
    // repository view only. It is an EDIT, so UI Automation reports an Edit
    // named "Filter repository files" (`chrome::annotate_controls`).
    // The name comes from the zero-size label just before the box in z-order,
    // like the lists (`chrome::order_controls`); an annotation also sets it.
    let filter_label = label(w!("Filter repository files"), ID_FILTER_LABEL)?;
    // Borderless: the shell window paints the field frame and the search
    // glyph around it (`paint_filter_field`), as for the find box.
    let filter = create_child(
        parent,
        instance,
        w!("EDIT"),
        w!(""),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL),
        ID_FILTER as isize,
    )?;
    let cue = wide("Filter files");
    send(filter, EM_SETLIMITTEXT, FILTER_LIMIT, 0);
    send(filter, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
    Ok(SidebarControls {
        header,
        outline_label,
        tree_label,
        recent_label,
        outline,
        tree,
        recent,
        copy_anchor,
        reveal,
        splitter,
        filter,
        filter_label,
    })
}

pub(super) fn register_splitter(instance: HINSTANCE) -> Result<(), WindowError> {
    // SAFETY: the class name is static and the cursor is a shared system
    // cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_SIZEWE) }.map_err(WindowError::Cursor)?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(splitter_proc),
        hInstance: instance,
        lpszClassName: SPLITTER_CLASS,
        hCursor: cursor,
        ..Default::default()
    };
    // SAFETY: registers a class whose procedure is defined below.
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(WindowError::Register(windows::core::Error::from_thread()));
    }
    Ok(())
}

/// Lays the sidebar out: selector (44 DIPs), heading, the current view's
/// list; the splitter on the right edge. Only the current view is visible.
pub(super) fn layout(
    selector: HWND,
    controls: &SidebarControls,
    sidebar: PixelRect,
    splitter: PixelRect,
    mode: SidebarMode,
    dpi: u32,
) {
    let width = sidebar.width.saturating_sub(splitter.width);
    let target = dip(crate::theme::metrics::CHROME_TARGET, dpi);
    let padding = dip(PANE_PADDING, dpi).min(width / 2);
    let inner_x = sidebar.x.saturating_add(padding);
    let inner_width = width.saturating_sub(padding.saturating_mul(2));
    // The tab items keep the 44-DIP target; the painted segmented track
    // (`paint_selector`) is centred in them. The selector sits inside the
    // pane padding (spec 5.5).
    let selector_height = sidebar.height.min(target.saturating_add(dip(4, dpi)));
    set_bounds(
        selector,
        PixelRect {
            x: inner_x,
            y: sidebar.y,
            width: inner_width,
            height: selector_height,
        },
    );
    // Equal segments across the track, always inside the control, so its
    // scroll arrows never appear.
    let item_width = selector_item_width(inner_width, dpi);
    send(
        selector,
        TCM_SETITEMSIZE,
        0,
        make_lparam(item_width, target),
    );
    let header_height = sidebar
        .height
        .saturating_sub(selector_height)
        .min(dip(HEADER_HEIGHT, dpi));
    let header_inset = dip(TEXT_INSET, dpi).min(width);
    // The row action button sits at the right end of the heading row,
    // inside the pane, on the pane color: 44 DIPs wide and as high as the
    // 36-DIP row (spec 5.5, D-3).
    let action = target.min(width);
    let action_rect = PixelRect {
        x: sidebar
            .x
            .saturating_add(width.saturating_sub(action).saturating_sub(dip(4, dpi))),
        y: sidebar.y.saturating_add(selector_height),
        width: action,
        height: header_height,
    };
    set_bounds(
        controls.header,
        PixelRect {
            x: sidebar.x.saturating_add(header_inset),
            y: sidebar.y.saturating_add(selector_height),
            width: action_rect
                .x
                .saturating_sub(sidebar.x.saturating_add(header_inset)),
            height: header_height,
        },
    );
    for (window, view) in [
        (controls.copy_anchor, SidebarMode::Outline),
        (controls.reveal, SidebarMode::Repository),
    ] {
        set_bounds(window, action_rect);
        chrome::show(
            window,
            view == mode && sidebar.width > 0 && action > 0 && header_height > 0,
        );
    }
    // The filter row sits between the heading and the tree.
    let filter_visible = mode == SidebarMode::Repository && sidebar.width > 0;
    let filter_height = if filter_visible {
        dip(FILTER_ROW, dpi).min(
            sidebar
                .height
                .saturating_sub(selector_height.saturating_add(header_height)),
        )
    } else {
        0
    };
    let filter = filter_geometry(
        PixelRect {
            x: inner_x,
            y: sidebar
                .y
                .saturating_add(selector_height)
                .saturating_add(header_height),
            width: inner_width,
            height: filter_height,
        },
        dpi,
    );
    set_bounds(controls.filter, filter.edit);
    let filter_shown = filter_visible && filter.edit.height > 0 && filter.edit.width > 0;
    chrome::show(controls.filter, filter_shown);
    set_filter_frame(
        selector,
        FilterFrame {
            field: if filter_shown {
                filter.field
            } else {
                PixelRect::default()
            },
            glyph: filter.glyph,
            edit: controls.filter.0 as isize,
            dpi,
        },
    );
    let list_top = selector_height
        .saturating_add(header_height)
        .saturating_add(filter_height);
    let list = PixelRect {
        x: sidebar.x,
        y: sidebar.y.saturating_add(list_top),
        width,
        height: sidebar.height.saturating_sub(list_top),
    };
    for (window, view) in [
        (controls.outline, SidebarMode::Outline),
        (controls.tree, SidebarMode::Repository),
        (controls.recent, SidebarMode::Recent),
    ] {
        set_bounds(window, list);
        chrome::show(window, view == mode && sidebar.width > 0);
    }
    set_bounds(controls.splitter, splitter);
    chrome::show(controls.splitter, splitter.width > 0);
    // Outline and tree rows are 36 DIPs (D-3; were 44 and 32), recent
    // files 52 (two lines).
    let row = isize::try_from(dip(LIST_ROW, dpi)).unwrap_or(36);
    send(controls.outline, LB_SETITEMHEIGHT, 0, row);
    send(
        controls.recent,
        LB_SETITEMHEIGHT,
        0,
        isize::try_from(dip(RECENT_ROW, dpi)).unwrap_or(52),
    );
    send(
        controls.tree,
        TVM_SETITEMHEIGHT,
        dip(LIST_ROW, dpi) as usize,
        0,
    );
    send(
        controls.tree,
        TVM_SETINDENT,
        dip(TREE_INDENT, dpi) as usize,
        0,
    );
}

/// The filter row's parts (spec 5.5, as the find field of UI-16): the
/// 32-DIP field centred in `row`, the search glyph's 28-DIP slot at its
/// left, and the borderless 20-DIP edit after the glyph, 8 DIPs short of
/// the field's right edge.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct FilterGeometry {
    pub field: PixelRect,
    pub glyph: PixelRect,
    pub edit: PixelRect,
}

pub(super) fn filter_geometry(row: PixelRect, dpi: u32) -> FilterGeometry {
    let height = dip(FILTER_BOX, dpi).min(row.height);
    let field = PixelRect {
        x: row.x,
        y: row.y.saturating_add(row.height.saturating_sub(height) / 2),
        width: row.width,
        height,
    };
    let glyph = PixelRect {
        width: dip(FILTER_GLYPH, dpi).min(field.width),
        ..field
    };
    let edit_height = dip(FILTER_EDIT, dpi).min(field.height);
    let edit = PixelRect {
        x: glyph.right(),
        y: field
            .y
            .saturating_add(field.height.saturating_sub(edit_height) / 2),
        width: field
            .width
            .saturating_sub(glyph.width)
            .saturating_sub(dip(8, dpi)),
        height: edit_height,
    };
    FilterGeometry { field, glyph, edit }
}

/// Where the shell window paints the filter field (`paint_filter_field`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct FilterFrame {
    /// Empty while the field is hidden.
    field: PixelRect,
    glyph: PixelRect,
    /// The filter edit (2050), whose focus the frame shows.
    edit: isize,
    dpi: u32,
}

thread_local! {
    static FILTER_FRAME: std::cell::Cell<FilterFrame> = std::cell::Cell::new(FilterFrame::default());
    /// The heading the reader is in, per outline list (list handle, row).
    static OUTLINE_CURRENT: std::cell::RefCell<Vec<(isize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps the filter frame for the shell's paint; repaints the old and the
/// new frame when it moved, appeared or went away.
fn set_filter_frame(selector: HWND, frame: FilterFrame) {
    let previous = FILTER_FRAME.with(|cell| cell.replace(frame));
    if previous == frame {
        return;
    }
    // SAFETY: the parent is the shell window on this thread.
    let Ok(parent) = (unsafe { GetParent(selector) }) else {
        return;
    };
    for field in [previous.field, frame.field] {
        if field.width > 0 && field.height > 0 {
            let rect = pixel_rect(field);
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(parent), Some(&rect), true) };
        }
    }
}

/// The filter field of the last layout, while it is shown (the shell
/// repaints it when the filter box gains or loses the focus).
pub(super) fn filter_field() -> Option<PixelRect> {
    let field = FILTER_FRAME.with(std::cell::Cell::get).field;
    (field.width > 0 && field.height > 0).then_some(field)
}

fn pixel_rect(rect: PixelRect) -> RECT {
    RECT {
        left: i32::try_from(rect.x).unwrap_or(i32::MAX),
        top: i32::try_from(rect.y).unwrap_or(i32::MAX),
        right: i32::try_from(rect.right()).unwrap_or(i32::MAX),
        bottom: i32::try_from(rect.bottom()).unwrap_or(i32::MAX),
    }
}

/// The filter field (spec 5.5 with the find field's look, UI-16): a
/// 32-DIP frame on the sheet colour with `radius::CONTROL` corners and a
/// one-pixel `stroke_strong` border (a 2-DIP `primary` ring while the box
/// has the focus), and the search glyph `E721` in `text_secondary` before
/// the box. Painted by the shell window over the sidebar (`WM_ERASEBKGND`).
/// High contrast: Window, a WindowText border, a 2-DIP Highlight border
/// with the focus.
pub(super) fn paint_filter_field(
    dc: windows::Win32::Graphics::Gdi::HDC,
    theme: EffectiveTheme,
    colors: Palette,
    glyph_font: Option<HFONT>,
) {
    use crate::theme::{radius, type_scale};
    let frame = FILTER_FRAME.with(std::cell::Cell::get);
    if frame.field.width == 0 || frame.field.height == 0 {
        return;
    }
    let dpi = frame.dpi.max(96);
    // SAFETY: reads this thread's focus window.
    let focused = frame.edit != 0 && unsafe { GetFocus() }.0 as isize == frame.edit;
    let field = pixel_rect(frame.field);
    let glyph = pixel_rect(frame.glyph);
    let radius = render2d::px(radius::CONTROL, dpi);
    let ring = render2d::px(crate::theme::metrics::FOCUS_RING, dpi);
    let tones = RowTones::new(theme, colors);
    let (fill_color, border, width, glyph_color) = if tones.high_contrast {
        (
            tones.background_sheet,
            if focused { tones.focus } else { tones.stroke },
            if focused { ring } else { 1 },
            tones.text,
        )
    } else {
        (
            colors.sheet,
            if focused {
                colors.primary
            } else {
                colors.stroke_strong
            },
            if focused { ring } else { 1 },
            colors.text_secondary,
        )
    };
    let fonts = RowFonts {
        glyph: glyph_font.unwrap_or_default(),
        ..RowFonts::default()
    };
    paint_with(dc, &field, theme, dpi, fonts, &|pen| {
        pen.fill(&field, fill_color);
        pen.stroke_round(&field, border, radius, width);
        pen.glyph(
            '\u{E721}',
            &glyph,
            glyph_color,
            type_scale::ICON_SMALL.size + 2,
        );
    });
}

/// Room the tab control keeps beside its items (a 2-pixel lead and the
/// selected tab's 2-pixel inflation on each side), in DIPs, with margin.
const SELECTOR_SLACK: u32 = 8;

/// The width of each of the three view items in a selector `width` pixels
/// wide at `dpi`: equal shares of the pane less [`SELECTOR_SLACK`], so the
/// items always fit and the native up-down scroll control never shows
/// (owner check 2026-11-07: "Recer" and arrows at the default pane width).
pub(super) fn selector_item_width(width: u32, dpi: u32) -> u32 {
    width.saturating_sub(dip(SELECTOR_SLACK, dpi)) / 3
}

fn make_lparam(low: u32, high: u32) -> isize {
    ((high & 0xffff) << 16 | (low & 0xffff)) as isize
}

pub(super) fn select_mode(selector: HWND, mode: SidebarMode) {
    send(selector, TCM_SETCURSEL, mode.index(), 0);
}

/// Replaces the outline items. Item data holds the indent in DIPs.
pub(super) fn fill_outline(list: HWND, entries: &[OutlineEntry]) {
    send(list, LB_RESETCONTENT, 0, 0);
    for entry in entries {
        let text = wide(&entry.text);
        let index = send(list, LB_ADDSTRING, 0, text.as_ptr() as isize).0;
        if let Ok(index) = usize::try_from(index) {
            send(list, LB_SETITEMDATA, index, entry.indent_dip() as isize);
        }
    }
}

pub(super) fn fill_recent(list: HWND, paths: &[String]) {
    send(list, LB_RESETCONTENT, 0, 0);
    for path in paths {
        let text = wide(path);
        send(list, LB_ADDSTRING, 0, text.as_ptr() as isize);
    }
}

/// The selected list index, if any.
pub(super) fn list_selection(list: HWND) -> Option<usize> {
    usize::try_from(send(list, LB_GETCURSEL, 0, 0).0).ok()
}

/// Clears the tree and inserts the root with its children expanded, as
/// .NET `BuildTreeNode(tree, isRoot: true)` does. Deeper folders are filled
/// on expansion ([`insert_children`]).
pub(super) fn fill_tree(
    tree: HWND,
    generation: u32,
    root: Option<(&TreeNode, Vec<(usize, &TreeNode)>)>,
) {
    send(tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
    let Some((root, children)) = root else {
        return;
    };
    let root_item = insert_item(
        tree,
        TVI_ROOT,
        generation,
        0,
        &root.name,
        !root.children.is_empty(),
    );
    if root_item.0 == 0 {
        return;
    }
    for (index, child) in children {
        insert_node(tree, root_item, generation, index, child);
    }
    send(tree, TVM_EXPAND, TVE_EXPAND, root_item.0);
}

/// Clears the tree and inserts the library folders as separate top-level
/// items, each expanded. The hidden container (arena node 0) has no item.
/// Deeper folders are filled on expansion ([`insert_children`]).
pub(super) fn fill_library_tree(tree: HWND, generation: u32, roots: Vec<(usize, &TreeNode)>) {
    send(tree, WM_SETREDRAW, 0, 0);
    send(tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
    let items: Vec<HTREEITEM> = roots
        .into_iter()
        .map(|(index, node)| insert_node(tree, TVI_ROOT, generation, index, node))
        .collect();
    for item in items.iter().filter(|item| item.0 != 0) {
        send(tree, TVM_EXPAND, TVE_EXPAND, item.0);
    }
    if let Some(first) = items.first().filter(|item| item.0 != 0) {
        send(tree, TVM_ENSUREVISIBLE, 0, first.0);
    }
    send(tree, WM_SETREDRAW, 1, 0);
    // SAFETY: repaint request for a control of this thread.
    let _ = unsafe { InvalidateRect(Some(tree), None, true) };
}

/// Replaces the tree with a filtered one: the entries, already in tree
/// order, all inserted with their folders expanded. Redrawing stays off
/// while the items go in, so a few thousand items cost one repaint.
/// `hide_root` leaves out entry 0, the hidden container of a library tree:
/// its children become top-level items.
pub(super) fn fill_filtered_tree(
    tree: HWND,
    generation: u32,
    entries: &[FilterEntry],
    hide_root: bool,
) {
    send(tree, WM_SETREDRAW, 0, 0);
    send(tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
    let mut items: Vec<HTREEITEM> = Vec::with_capacity(entries.len());
    for (position, entry) in entries.iter().enumerate() {
        if hide_root && position == 0 {
            // Placeholder: children of the container sit at the top level.
            items.push(TVI_ROOT);
            continue;
        }
        let parent = entry
            .parent
            .and_then(|position| items.get(position).copied())
            .unwrap_or(TVI_ROOT);
        items.push(insert_item(
            tree,
            parent,
            generation,
            entry.index,
            &entry.name,
            entry.has_children,
        ));
    }
    for (position, (entry, item)) in entries.iter().zip(&items).enumerate() {
        let hidden = hide_root && position == 0;
        if entry.has_children && item.0 != 0 && !hidden {
            send(tree, TVM_EXPAND, TVE_EXPAND, item.0);
        }
    }
    // The view starts at the top.
    if let Some(first) = items
        .iter()
        .skip(usize::from(hide_root))
        .find(|item| item.0 != 0)
    {
        send(tree, TVM_ENSUREVISIBLE, 0, first.0);
    }
    send(tree, WM_SETREDRAW, 1, 0);
    // SAFETY: repaint request for a control of this thread.
    let _ = unsafe { InvalidateRect(Some(tree), None, true) };
}

/// Expands the folders along `chain` (arena indices from a top-level item
/// down) and selects the last one, so it shows in the tree. Folders fill on
/// expansion through the control's own notification. `false` when an item
/// of the chain is not in the control. A library tree has several top-level
/// items; the first of the chain is looked for among them.
pub(super) fn reveal_chain(tree: HWND, generation: u32, chain: &[usize]) -> bool {
    let mut item = HTREEITEM(send(tree, TVM_GETNEXTITEM, TVGN_ROOT, 0).0);
    if item.0 == 0 {
        return false;
    }
    if let Some(first) = chain.first() {
        while item.0 != 0 && tree_item_index(tree, item) != Some((generation, *first)) {
            item = HTREEITEM(send(tree, TVM_GETNEXTITEM, TVGN_NEXT, item.0).0);
        }
        if item.0 == 0 {
            return false;
        }
    }
    for (position, index) in chain.iter().enumerate() {
        if position > 0 {
            let mut child = HTREEITEM(send(tree, TVM_GETNEXTITEM, TVGN_CHILD, item.0).0);
            while child.0 != 0 && tree_item_index(tree, child) != Some((generation, *index)) {
                child = HTREEITEM(send(tree, TVM_GETNEXTITEM, TVGN_NEXT, child.0).0);
            }
            if child.0 == 0 {
                return false;
            }
            item = child;
        } else if tree_item_index(tree, item) != Some((generation, *index)) {
            return false;
        }
        if position + 1 < chain.len() {
            send(tree, TVM_EXPAND, TVE_EXPAND, item.0);
        }
    }
    send(tree, TVM_SELECTITEM, TVGN_CARET, item.0);
    send(tree, TVM_ENSUREVISIBLE, 0, item.0);
    true
}

/// Inserts the children of an expanding folder.
pub(super) fn insert_children(
    tree: HWND,
    parent: HTREEITEM,
    generation: u32,
    children: Vec<(usize, &TreeNode)>,
) {
    for (index, child) in children {
        insert_node(tree, parent, generation, index, child);
    }
}

/// An item's lParam: the tree generation in the high 32 bits and the arena
/// index in the low 32 bits, so an item of an earlier tree is recognized.
fn encode_tree_item(generation: u32, index: usize) -> LPARAM {
    let index = u32::try_from(index).unwrap_or(u32::MAX);
    LPARAM(((u64::from(generation) << 32) | u64::from(index)) as isize)
}

/// The (generation, arena index) stored by [`encode_tree_item`].
pub(super) fn decode_tree_item(data: LPARAM) -> (u32, usize) {
    let value = data.0 as u64;
    ((value >> 32) as u32, (value & 0xFFFF_FFFF) as usize)
}

fn insert_node(
    tree: HWND,
    parent: HTREEITEM,
    generation: u32,
    index: usize,
    node: &TreeNode,
) -> HTREEITEM {
    insert_item(
        tree,
        parent,
        generation,
        index,
        &node.name,
        !node.children.is_empty(),
    )
}

fn insert_item(
    tree: HWND,
    parent: HTREEITEM,
    generation: u32,
    index: usize,
    name: &str,
    has_children: bool,
) -> HTREEITEM {
    let mut text = wide(name);
    let insert = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: TVI_LAST,
        Anonymous: TVINSERTSTRUCTW_0 {
            item: TVITEMW {
                mask: TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN,
                pszText: PWSTR(text.as_mut_ptr()),
                cChildren: TVITEMEXW_CHILDREN(i32::from(has_children)),
                lParam: encode_tree_item(generation, index),
                ..Default::default()
            },
        },
    };
    let item = send(
        tree,
        TVM_INSERTITEMW,
        0,
        std::ptr::from_ref(&insert) as isize,
    );
    HTREEITEM(item.0)
}

/// The (generation, arena index) stored in a tree item.
pub(super) fn tree_item_index(tree: HWND, item: HTREEITEM) -> Option<(u32, usize)> {
    if item.0 == 0 {
        return None;
    }
    let mut query = TVITEMW {
        mask: TVIF_PARAM,
        hItem: item,
        ..Default::default()
    };
    let found = send(
        tree,
        TVM_GETITEMW,
        0,
        std::ptr::from_mut(&mut query) as isize,
    )
    .0 != 0;
    found.then(|| decode_tree_item(query.lParam))
}

/// Selects the item at the screen point `x`, `y` (a right click) and
/// returns it. `None` when the point is not on an item.
pub(super) fn select_item_at_screen_point(tree: HWND, x: i32, y: i32) -> Option<HTREEITEM> {
    #[repr(C)]
    struct HitTest {
        point: POINT,
        flags: u32,
        item: isize,
    }
    let mut point = POINT { x, y };
    // SAFETY: plain point conversion for a window on this thread.
    if !unsafe { ScreenToClient(tree, &mut point) }.as_bool() {
        return None;
    }
    let mut hit = HitTest {
        point,
        flags: 0,
        item: 0,
    };
    send(tree, TVM_HITTEST, 0, std::ptr::from_mut(&mut hit) as isize);
    if hit.item == 0 || hit.flags & (TVHT_ONITEM | TVHT_ONITEMRIGHT) == 0 {
        return None;
    }
    send(tree, TVM_SELECTITEM, TVGN_CARET, hit.item);
    Some(HTREEITEM(hit.item))
}

/// Where the context menu of the keyboard opens: the lower left corner of the
/// selected item's label, in screen coordinates.
pub(super) fn selected_item_screen_point(tree: HWND) -> Option<(i32, i32)> {
    let item = tree_selection(tree);
    if item.0 == 0 {
        return None;
    }
    // TVM_GETITEMRECT takes the item handle in the first bytes of the RECT.
    let mut buffer = [0_isize; 2];
    buffer[0] = item.0;
    if send(tree, TVM_GETITEMRECT, 1, buffer.as_mut_ptr() as isize).0 == 0 {
        return None;
    }
    let left = buffer[0] as i32;
    let bottom = (buffer[1] >> 32) as i32;
    let mut point = POINT { x: left, y: bottom };
    // SAFETY: plain point conversion for a window on this thread.
    unsafe { ClientToScreen(tree, &mut point) }
        .as_bool()
        .then_some((point.x, point.y))
}

pub(super) fn tree_selection(tree: HWND) -> HTREEITEM {
    HTREEITEM(send(tree, TVM_GETNEXTITEM, TVGN_CARET, 0).0)
}

/// The item under the cursor when it was clicked on its label or icon (not
/// its expand button).
pub(super) fn tree_item_at_cursor(tree: HWND) -> HTREEITEM {
    #[repr(C)]
    struct HitTest {
        point: POINT,
        flags: u32,
        item: isize,
    }
    let mut point = POINT::default();
    // SAFETY: plain point conversion for a window on this thread.
    if unsafe { GetCursorPos(&mut point) }.is_err()
        || !unsafe { ScreenToClient(tree, &mut point) }.as_bool()
    {
        return HTREEITEM(0);
    }
    let mut hit = HitTest {
        point,
        flags: 0,
        item: 0,
    };
    send(tree, TVM_HITTEST, 0, std::ptr::from_mut(&mut hit) as isize);
    if hit.flags & (TVHT_ONITEM | TVHT_ONITEMRIGHT) != 0 {
        HTREEITEM(hit.item)
    } else {
        HTREEITEM(0)
    }
}

/// The text of list item `index`, from the list box (`LBS_HASSTRINGS`).
fn list_text(list: HWND, index: usize) -> Vec<u16> {
    let length = send(list, LB_GETTEXTLEN, index, 0).0;
    let Ok(length) = usize::try_from(length) else {
        return Vec::new();
    };
    let mut text = vec![0_u16; length + 1];
    let copied = send(list, LB_GETTEXT, index, text.as_mut_ptr() as isize).0;
    text.truncate(usize::try_from(copied).unwrap_or(0));
    text
}

// ---------------------------------------------------------------------------
// Row painting (UI revamp P4, spec 5.5): Direct2D with a GDI fallback; high
// contrast paints with GDI and system colours only.
// ---------------------------------------------------------------------------

/// The GDI fonts of the fallback paint (`chrome::ChromeState::row_fonts`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RowFonts {
    /// `body`, 14 DIPs.
    pub text: HFONT,
    /// `body_strong`, 14 DIPs SemiBold.
    pub strong: HFONT,
    /// `caption`, 12 DIPs.
    pub caption: HFONT,
    /// `section`, 12 DIPs SemiBold.
    pub heading: HFONT,
    /// Icons, 16 DIPs.
    pub glyph: HFONT,
}

/// The sidebar's colours by role. High contrast maps every role to a
/// system colour (spec 3.5): Window, WindowText, Highlight, HighlightText.
#[derive(Clone, Copy, Debug)]
pub(super) struct RowTones {
    pub high_contrast: bool,
    /// The pane (deck).
    pub background: ColorSpec,
    /// The sheet: the filter field and the current node's halo.
    pub background_sheet: ColorSpec,
    pub text: ColorSpec,
    pub muted: ColorSpec,
    /// The hover pill (high contrast: a one-pixel Highlight frame).
    pub hover: ColorSpec,
    pub selection: ColorSpec,
    pub selection_text: ColorSpec,
    /// The outline's current row: a brand-blue tint over the deck (UI-31;
    /// high contrast: Highlight).
    pub current: ColorSpec,
    /// The selected tree row's bar and the splitter's line.
    pub primary: ColorSpec,
    /// The keyboard focus ring.
    pub focus: ColorSpec,
    /// The reading thread where the reader has been.
    pub thread: ColorSpec,
    /// The thread line ahead of the reader.
    pub line_ahead: ColorSpec,
    /// Control strokes and the nodes ahead of the reader.
    pub stroke: ColorSpec,
    /// The segmented selector's track and its pressed segment.
    pub track: ColorSpec,
    pub pressed: ColorSpec,
    /// The selected segment (E2: `raised` with a `hairline` stroke).
    pub raised: ColorSpec,
    pub hairline: ColorSpec,
    /// "Unavailable" after a library folder's name.
    pub warning: ColorSpec,
}

impl RowTones {
    pub(super) fn new(theme: EffectiveTheme, colors: Palette) -> Self {
        use ColorSpec::System;
        use SystemColorRole as S;
        if theme == EffectiveTheme::HighContrast {
            Self {
                high_contrast: true,
                background: System(S::Window),
                background_sheet: System(S::Window),
                text: System(S::WindowText),
                muted: System(S::WindowText),
                hover: System(S::Highlight),
                selection: System(S::Highlight),
                selection_text: System(S::HighlightText),
                current: crate::theme::current_row_tint(theme),
                primary: System(S::Highlight),
                focus: System(S::WindowText),
                thread: System(S::Highlight),
                line_ahead: System(S::WindowText),
                stroke: System(S::WindowText),
                track: System(S::Window),
                pressed: System(S::Window),
                raised: System(S::Highlight),
                hairline: System(S::WindowText),
                warning: System(S::WindowText),
            }
        } else {
            Self {
                high_contrast: false,
                background: colors.deck,
                background_sheet: colors.sheet,
                text: colors.text,
                muted: colors.text_secondary,
                hover: colors.deck_hover,
                selection: colors.selection,
                selection_text: colors.text,
                current: crate::theme::current_row_tint(theme),
                primary: colors.primary,
                focus: colors.primary,
                thread: colors.thread,
                line_ahead: colors.hairline,
                stroke: colors.stroke_strong,
                track: colors.deck_hover,
                pressed: colors.deck_pressed,
                raised: colors.raised,
                hairline: colors.hairline,
                warning: colors.warning,
            }
        }
    }
}

/// One set of drawing calls for both paths: the Direct2D canvas and GDI.
trait Pen {
    fn fill(&mut self, rect: &RECT, color: ColorSpec);
    fn fill_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32);
    /// A `width`-pixel outline inside `rect`.
    fn stroke_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32, width: i32);
    /// One line, vertically centred, ellipsis at the end.
    fn text(&mut self, text: &str, rect: &RECT, color: ColorSpec, token: TypeToken, center: bool);
    fn glyph(&mut self, glyph: char, rect: &RECT, color: ColorSpec, size: u32);
}

impl Pen for render2d::Canvas<'_> {
    fn fill(&mut self, rect: &RECT, color: ColorSpec) {
        render2d::Canvas::fill(self, rect, native_color(color));
    }

    fn fill_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32) {
        render2d::Canvas::fill_round(self, rect, native_color(color), radius);
    }

    fn stroke_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32, width: i32) {
        render2d::Canvas::stroke_round(self, rect, native_color(color), radius, width);
    }

    fn text(&mut self, text: &str, rect: &RECT, color: ColorSpec, token: TypeToken, center: bool) {
        let align = if center {
            render2d::Align::Center
        } else {
            render2d::Align::Leading
        };
        render2d::Canvas::text(
            self,
            text,
            rect,
            native_color(color),
            render2d::Font::new(token, align),
        );
    }

    fn glyph(&mut self, glyph: char, rect: &RECT, color: ColorSpec, size: u32) {
        render2d::Canvas::glyph(self, glyph, rect, native_color(color), size);
    }
}

/// The GDI path: the fallback when Direct2D is unavailable, and high
/// contrast (system colours, no blended edges).
struct Gdi {
    dc: windows::Win32::Graphics::Gdi::HDC,
    fonts: RowFonts,
}

impl Gdi {
    fn font(&self, token: TypeToken) -> HFONT {
        use crate::theme::type_scale;
        if token == type_scale::BODY_STRONG {
            self.fonts.strong
        } else if token == type_scale::CAPTION {
            self.fonts.caption
        } else if token == type_scale::SECTION {
            self.fonts.heading
        } else {
            self.fonts.text
        }
    }

    fn draw(&self, text: &str, rect: &RECT, color: ColorSpec, font: HFONT, center: bool) {
        if text.is_empty() || font.is_invalid() {
            return;
        }
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut area = *rect;
        let align = if center { DT_CENTER } else { DT_LEFT };
        // SAFETY: the DC belongs to the caller's paint; the previous font
        // is selected back.
        unsafe {
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, native_color(color));
            let previous = SelectObject(self.dc, HGDIOBJ(font.0));
            style::draw_text(
                self.dc,
                &mut wide,
                &mut area,
                align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(self.dc, previous);
        }
    }
}

impl Pen for Gdi {
    fn fill(&mut self, rect: &RECT, color: ColorSpec) {
        fill(self.dc, rect, native_color(color));
    }

    fn fill_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32) {
        style::fill_round(self.dc, rect, native_color(color), radius);
    }

    fn stroke_round(&mut self, rect: &RECT, color: ColorSpec, radius: i32, width: i32) {
        for step in 0..width.max(1) {
            style::frame_round(
                self.dc,
                &style::inset(rect, step, step),
                native_color(color),
                radius,
            );
        }
    }

    fn text(&mut self, text: &str, rect: &RECT, color: ColorSpec, token: TypeToken, center: bool) {
        self.draw(text, rect, color, self.font(token), center);
    }

    fn glyph(&mut self, glyph: char, rect: &RECT, color: ColorSpec, _size: u32) {
        let text = glyph.to_string();
        self.draw(&text, rect, color, self.fonts.glyph, true);
    }
}

/// Paints `bounds` of `dc` with `draw`: through Direct2D outside high
/// contrast, else (and when Direct2D fails) with GDI.
fn paint_with(
    dc: windows::Win32::Graphics::Gdi::HDC,
    bounds: &RECT,
    theme: EffectiveTheme,
    dpi: u32,
    fonts: RowFonts,
    draw: &dyn Fn(&mut dyn Pen),
) {
    let painted = render2d::enabled(theme)
        && render2d::paint(dc, bounds, dpi, |canvas| {
            draw(canvas);
        });
    if !painted {
        draw(&mut Gdi { dc, fonts });
    }
}

/// The pill of a row: inset 4 DIPs from the list edge and 2 from the row
/// edge.
fn row_pill(rect: &RECT, dpi: u32) -> RECT {
    style::inset(
        rect,
        render2d::px(PILL_INSET_X, dpi),
        render2d::px(PILL_INSET_Y, dpi),
    )
}

/// The square of a circle of `diameter` pixels centred at `centre`.
fn circle(centre: (i32, i32), diameter: i32) -> RECT {
    let diameter = diameter.max(2);
    let left = centre.0 - diameter / 2;
    let top = centre.1 - diameter / 2;
    RECT {
        left,
        top,
        right: left + diameter,
        bottom: top + diameter,
    }
}

/// The row base shared by the lists and the tree: the pane colour, then a
/// `selection` pill (`radius::BUTTON`) for a marked row or a `deck_hover`
/// pill under the pointer (high contrast: a Highlight pill, or a one-pixel
/// Highlight frame for hover).
fn paint_row_base(
    pen: &mut dyn Pen,
    rect: &RECT,
    tones: RowTones,
    marked: bool,
    hot: bool,
    dpi: u32,
) {
    let pill = row_pill(rect, dpi);
    let radius = render2d::px(crate::theme::radius::BUTTON, dpi);
    pen.fill(rect, tones.background);
    if marked {
        pen.fill_round(&pill, tones.selection, radius);
    } else if hot {
        if tones.high_contrast {
            pen.stroke_round(&pill, tones.hover, radius, 1);
        } else {
            pen.fill_round(&pill, tones.hover, radius);
        }
    }
}

/// The 2-DIP keyboard focus ring around a row pill.
fn paint_focus(pen: &mut dyn Pen, rect: &RECT, tones: RowTones, dpi: u32) {
    let pill = row_pill(rect, dpi);
    pen.stroke_round(
        &pill,
        tones.focus,
        render2d::px(crate::theme::radius::BUTTON, dpi),
        render2d::px(crate::theme::metrics::FOCUS_RING, dpi),
    );
}

/// Where the reader is, for one outline row: before the current heading,
/// on it, or ahead of it (no scroll report yet: everything is ahead).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NodeState {
    Read,
    Current,
    Ahead,
}

pub(super) fn node_state(index: usize, current: Option<usize>) -> NodeState {
    match current {
        Some(current) if index < current => NodeState::Read,
        Some(current) if index == current => NodeState::Current,
        _ => NodeState::Ahead,
    }
}

/// The node of a heading `level` in DIPs (spec 5.5): level 1 a 10-DIP
/// ring, level 2 an 8-DIP ring, deeper levels a 6-DIP dot. The current
/// heading's node is 10 DIPs at every level.
pub(super) fn node_diameter(level: u32, state: NodeState) -> u32 {
    match (state, level) {
        (NodeState::Current, _) | (_, 0 | 1) => 10,
        (_, 2) => 8,
        _ => 6,
    }
}

/// A node is filled with the thread colour up to and including the
/// current heading; every node ahead of the reader is a hollow
/// `stroke_strong` ring, at every level (UI-31).
pub(super) fn node_filled(state: NodeState) -> bool {
    state != NodeState::Ahead
}

/// The thread line's two halves in a row: (above the node, below it) are
/// drawn, and in the thread colour (`true`) or ahead (`false`). The first
/// row has no upper half and the last no lower half.
pub(super) fn thread_halves(
    index: usize,
    count: usize,
    current: Option<usize>,
) -> (Option<bool>, Option<bool>) {
    let reached = |row: usize| current.is_some_and(|current| row <= current);
    let above = (index > 0).then(|| reached(index));
    let below = (index + 1 < count).then(|| current.is_some_and(|current| index < current));
    (above, below)
}

/// The heading level of an outline row from its item data (the indent in
/// DIPs, 14 per level).
pub(super) fn outline_level(indent: u32) -> u32 {
    indent / 14 + 1
}

/// Marks `current` as the heading the reader is in for `list`, and repaints
/// the list when it changed (UI-20, the reading thread).
pub(super) fn set_outline_current(list: HWND, current: Option<usize>) {
    let key = list.0 as isize;
    let changed = OUTLINE_CURRENT.with(|cell| {
        let Ok(mut rows) = cell.try_borrow_mut() else {
            return false;
        };
        let position = rows.iter().position(|(candidate, _)| *candidate == key);
        let previous = position.map(|index| rows[index].1);
        match (position, current) {
            (Some(index), Some(row)) => rows[index].1 = row,
            (Some(index), None) => {
                rows.remove(index);
            }
            (None, Some(row)) => rows.push((key, row)),
            (None, None) => {}
        }
        previous != current
    });
    if changed {
        // SAFETY: repaint request for a control of this thread.
        let _ = unsafe { InvalidateRect(Some(list), None, false) };
    }
}

fn outline_current(list: HWND) -> Option<usize> {
    let key = list.0 as isize;
    OUTLINE_CURRENT.with(|cell| {
        cell.try_borrow().ok().and_then(|rows| {
            rows.iter()
                .find(|(candidate, _)| *candidate == key)
                .map(|(_, row)| *row)
        })
    })
}

/// Paints one outline row as a stop on the reading thread (spec 5.5,
/// UI-20): a 2-DIP vertical line 20 DIPs in through every row, a node per
/// heading, the line and nodes up to and including the current heading
/// filled in the thread colour, the current heading as a 10-DIP node with
/// a 3-DIP halo, its text in `body_strong` and its row a brand-tint pill
/// (UI-31); the rest a `hairline` line and hollow `stroke_strong` rings
/// (10, 8 and 6 DIPs for levels 1, 2 and deeper). The text
/// starts 36 DIPs in, 14 more per level, with an ellipsis at the end;
/// levels 3 and deeper in `text_secondary`. Hover: a `deck_hover` pill;
/// the list's selection on another row: a `selection` pill; keyboard
/// focus: the 2-DIP `primary` ring. High contrast: Highlight pills with
/// HighlightText text and marks, no tint.
pub(super) fn draw_outline_item(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    fonts: RowFonts,
    dpi: u32,
) {
    use crate::theme::type_scale;
    let tones = RowTones::new(theme, colors);
    let rect = item.rcItem;
    let Ok(index) = usize::try_from(item.itemID as i32) else {
        fill(item.hDC, &rect, native_color(tones.background));
        return;
    };
    let list = item.hwndItem;
    let text = String::from_utf16_lossy(&list_text(list, index));
    let count = usize::try_from(send(list, LB_GETCOUNT, 0, 0).0).unwrap_or(index + 1);
    let current = outline_current(list).filter(|current| *current < count);
    let indent = u32::try_from(item.itemData).unwrap_or(0);
    let level = outline_level(indent);
    let state = node_state(index, current);
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    // The current heading's row is a brand-tint pill (UI-31); the list's
    // selection elsewhere keeps the `selection` pill. High contrast fills
    // both with Highlight (no tint) and draws on them in HighlightText.
    let is_current = state == NodeState::Current;
    let marked = selected || is_current;
    let row_tones = if is_current {
        RowTones {
            selection: tones.current,
            ..tones
        }
    } else {
        tones
    };
    let hot = i32::try_from(item.itemID).ok() == style::hot(list);
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let (above, below) = thread_halves(index, count, current);
    let px = |value: u32| render2d::px(value, dpi);
    let centre = (rect.left + px(THREAD_X), (rect.top + rect.bottom) / 2);
    let line_width = px(crate::theme::metrics::THREAD_WIDTH).max(1);
    let line_left = centre.0 - line_width / 2;
    // On a Highlight pill (high contrast) the marks take HighlightText.
    let on_pill = |color: ColorSpec| {
        if tones.high_contrast && marked {
            tones.selection_text
        } else {
            color
        }
    };
    let line_color = |read: bool| on_pill(if read { tones.thread } else { tones.line_ahead });
    let pill_color = if marked {
        row_tones.selection
    } else {
        tones.background
    };
    let diameter = px(node_diameter(level, state));
    let ring = px(2).max(1);
    let foreground = if marked {
        tones.selection_text
    } else if level >= 3 {
        tones.muted
    } else {
        tones.text
    };
    let token = if state == NodeState::Current {
        type_scale::BODY_STRONG
    } else {
        type_scale::BODY
    };
    let text_rect = RECT {
        left: rect.left + px(OUTLINE_TEXT + indent),
        right: rect.right - px(8),
        ..rect
    };
    let draw = |pen: &mut dyn Pen| {
        paint_row_base(pen, &rect, row_tones, marked, hot, dpi);
        for (half, top, bottom) in [(above, rect.top, centre.1), (below, centre.1, rect.bottom)] {
            if let Some(read) = half {
                pen.fill(
                    &RECT {
                        left: line_left,
                        top,
                        right: line_left + line_width,
                        bottom,
                    },
                    line_color(read),
                );
            }
        }
        let node = circle(centre, diameter);
        if state == NodeState::Current {
            // The halo takes the pill colour: it parts the node from the
            // line on the tint (and on Highlight in high contrast).
            let halo = circle(centre, diameter + 2 * px(NODE_HALO));
            pen.fill_round(&halo, pill_color, halo_radius(&halo));
        }
        if node_filled(state) {
            pen.fill_round(&node, on_pill(tones.thread), halo_radius(&node));
        } else {
            // A hollow ring at every level: the row colour hides the line
            // inside it. The 6-DIP node of level 3 and deeper gets a
            // one-DIP stroke so that its hole stays open.
            let width = if level <= 2 { ring } else { px(1).max(1) };
            pen.fill_round(&node, pill_color, halo_radius(&node));
            pen.stroke_round(&node, on_pill(tones.stroke), halo_radius(&node), width);
        }
        pen.text(&text, &text_rect, foreground, token, false);
        if focus {
            paint_focus(pen, &rect, tones, dpi);
        }
    };
    paint_with(item.hDC, &rect, theme, dpi, fonts, &draw);
}

fn halo_radius(rect: &RECT) -> i32 {
    (rect.right - rect.left) / 2
}

/// Paints one recent file (spec 5.5, UI-23): 52 DIPs, the clock glyph
/// `E823` at the left, the file name (`body`) over its folder (`caption`,
/// `text_secondary`, shortened in the middle). The item text, which is
/// also its accessible name, stays the full path.
pub(super) fn draw_recent_item(
    item: &DRAWITEMSTRUCT,
    theme: EffectiveTheme,
    colors: Palette,
    fonts: RowFonts,
    dpi: u32,
) {
    use crate::theme::type_scale;
    let tones = RowTones::new(theme, colors);
    let rect = item.rcItem;
    let Ok(index) = usize::try_from(item.itemID as i32) else {
        fill(item.hDC, &rect, native_color(tones.background));
        return;
    };
    let list = item.hwndItem;
    let path = String::from_utf16_lossy(&list_text(list, index));
    let (name, folder) = recent_parts(&path);
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    let hot = i32::try_from(item.itemID).ok() == style::hot(list);
    let focus = item.itemState.0 & ODS_FOCUS.0 != 0 && item.itemState.0 & ODS_NOFOCUSRECT.0 == 0;
    let px = |value: u32| render2d::px(value, dpi);
    let middle = (rect.top + rect.bottom) / 2;
    let left = rect.left + px(40);
    let right = rect.right - px(8);
    let glyph = RECT {
        left: rect.left + px(12),
        right: rect.left + px(32),
        ..rect
    };
    let name_rect = RECT {
        left,
        top: middle - px(18),
        right,
        bottom: middle + px(2),
    };
    let folder_rect = RECT {
        left,
        top: middle + px(2),
        right,
        bottom: middle + px(18),
    };
    let folder = middle_ellipsis(&folder, right - left, |text| {
        measure(item.hDC, fonts.caption, text)
    });
    let (text, muted) = if selected {
        (tones.selection_text, tones.selection_text)
    } else {
        (tones.text, tones.muted)
    };
    let draw = |pen: &mut dyn Pen| {
        paint_row_base(pen, &rect, tones, selected, hot, dpi);
        pen.glyph('\u{E823}', &glyph, muted, type_scale::ICON.size);
        pen.text(&name, &name_rect, text, type_scale::BODY, false);
        pen.text(&folder, &folder_rect, muted, type_scale::CAPTION, false);
        if focus {
            paint_focus(pen, &rect, tones, dpi);
        }
    };
    paint_with(item.hDC, &rect, theme, dpi, fonts, &draw);
}

/// The chevron of a tree row: right (`E76C`) for a closed folder, down
/// (`E70D`) for an open one, none for a file. Always drawn (in
/// `text_secondary`), never only under the pointer.
pub(super) fn tree_chevron(has_children: bool, expanded: bool) -> Option<char> {
    match (has_children, expanded) {
        (false, _) => None,
        (true, false) => Some('\u{E76C}'),
        (true, true) => Some('\u{E70D}'),
    }
}

/// A library folder's row (`TreeArena::from_library`) names its state
/// after the folder name: "name (unavailable)" or "name (scanning…)". The
/// row shows the name and the state apart, the state capitalised
/// ("Unavailable" in the warning colour); the item text, its accessible
/// name, is unchanged.
pub(super) fn split_root_state(name: &str) -> (&str, Option<RootState>) {
    for (suffix, state) in [
        (" (unavailable)", RootState::Unavailable),
        (" (scanning\u{2026})", RootState::Scanning),
    ] {
        if let Some(folder) = name.strip_suffix(suffix) {
            return (folder, Some(state));
        }
    }
    (name, None)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RootState {
    Unavailable,
    Scanning,
}

impl RootState {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unavailable => "Unavailable",
            Self::Scanning => "Scanning\u{2026}",
        }
    }
}

/// Paints one repository tree row from `NM_CUSTOMDRAW` (spec 5.5, UI-22);
/// the caller returns `CDRF_SKIPDEFAULT`. 36-DIP rows, a 16-DIP indent
/// step; the chevron (`E76C` / `E70D`, 12 DIPs, `text_secondary`) in the
/// row's indent slot, where the control's expand button is hit; the folder
/// glyph `E8B7` or the Markdown file glyph `E8A5` (16 DIPs,
/// `text_secondary`); the name in `body` with an ellipsis at the end
/// (top-level folders in `body_strong`; a library folder's state after its
/// name in `caption`, "Unavailable" in `warning`). Selected: a `selection`
/// pill with a 3-DIP `primary` bar at its left; hover: a `deck_hover`
/// pill; keyboard focus (with keyboard cues): the 2-DIP `primary` ring.
/// The tree view stays the UI Automation provider: names, states and
/// patterns come from its items.
pub(super) fn draw_tree_item(
    draw: &windows::Win32::UI::Controls::NMTVCUSTOMDRAW,
    theme: EffectiveTheme,
    colors: Palette,
    fonts: RowFonts,
    dpi: u32,
) {
    use crate::theme::type_scale;
    const TVIF_STATE: u32 = 0x8;
    const TVIS_SELECTED: u32 = 0x2;
    const TVIS_EXPANDED: u32 = 0x20;
    const CDIS_FOCUS: u32 = 0x10;
    const CDIS_HOT: u32 = 0x40;
    let tree = draw.nmcd.hdr.hwndFrom;
    let dc = draw.nmcd.hdc;
    let rect = draw.nmcd.rc;
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let mut buffer = [0_u16; 1024];
    let mut query = TVITEMW {
        mask: TVIF_TEXT | TVIF_CHILDREN | windows::Win32::UI::Controls::TVITEM_MASK(TVIF_STATE),
        hItem: HTREEITEM(draw.nmcd.dwItemSpec as isize),
        stateMask: windows::Win32::UI::Controls::TREE_VIEW_ITEM_STATE_FLAGS(
            TVIS_SELECTED | TVIS_EXPANDED,
        ),
        pszText: PWSTR(buffer.as_mut_ptr()),
        cchTextMax: buffer.len() as i32,
        ..Default::default()
    };
    if send(
        tree,
        TVM_GETITEMW,
        0,
        std::ptr::from_mut(&mut query) as isize,
    )
    .0 == 0
    {
        return;
    }
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    let name = String::from_utf16_lossy(&buffer[..length]);
    let level = u32::try_from(draw.iLevel).unwrap_or(0);
    let has_children = query.cChildren.0 != 0;
    let expanded = query.state.0 & TVIS_EXPANDED != 0;
    let selected = query.state.0 & TVIS_SELECTED != 0;
    let hot = draw.nmcd.uItemState.0 & CDIS_HOT != 0;
    let focus = draw.nmcd.uItemState.0 & CDIS_FOCUS != 0 && keyboard_cues(tree);
    let tones = RowTones::new(theme, colors);
    let px = |value: u32| render2d::px(value, dpi);
    let pill = row_pill(&rect, dpi);
    // The control hits its expand button in the indent slot of the row's
    // level; the chevron is drawn there.
    let indent = px(TREE_INDENT);
    let slot_left = rect.left + indent.saturating_mul(i32::try_from(level).unwrap_or(0));
    let chevron_rect = RECT {
        left: slot_left,
        right: slot_left + indent,
        ..rect
    };
    let glyph_rect = RECT {
        left: chevron_rect.right,
        right: chevron_rect.right + px(20),
        ..rect
    };
    let text_left = glyph_rect.right + px(6);
    let text_right = (pill.right - px(8)).max(text_left);
    let top_level = level == 0;
    let (label, root_state) = if top_level {
        split_root_state(&name)
    } else {
        (name.as_str(), None)
    };
    let name_font = if top_level { fonts.strong } else { fonts.text };
    let name_token = if top_level {
        type_scale::BODY_STRONG
    } else {
        type_scale::BODY
    };
    // The state follows the name; the name gives way first.
    let state_width = root_state.map_or(0, |state| measure(dc, fonts.caption, state.label()));
    let gap = px(8);
    let room = text_right - text_left;
    let name_width = if root_state.is_some() {
        measure(dc, name_font, label).min((room - state_width - gap).max(0))
    } else {
        room
    };
    let name_rect = RECT {
        left: text_left,
        right: text_left + name_width,
        ..rect
    };
    let state_rect = RECT {
        left: name_rect.right + gap,
        right: (name_rect.right + gap + state_width).min(text_right),
        ..rect
    };
    let (text, muted) = if selected && tones.high_contrast {
        (tones.selection_text, tones.selection_text)
    } else if selected {
        (tones.selection_text, tones.muted)
    } else {
        (tones.text, tones.muted)
    };
    let chevron = tree_chevron(has_children, expanded);
    let folder = has_children || top_level;
    let draw_row = |pen: &mut dyn Pen| {
        paint_row_base(pen, &rect, tones, selected, hot, dpi);
        if selected {
            let bar_height = px(16).min(pill.bottom - pill.top);
            let top = pill.top + (pill.bottom - pill.top - bar_height) / 2;
            pen.fill_round(
                &RECT {
                    left: pill.left,
                    top,
                    right: pill.left + px(3),
                    bottom: top + bar_height,
                },
                if tones.high_contrast {
                    tones.selection_text
                } else {
                    tones.primary
                },
                px(1),
            );
        }
        if let Some(chevron) = chevron {
            pen.glyph(chevron, &chevron_rect, muted, type_scale::ICON_SMALL.size);
        }
        pen.glyph(
            if folder { '\u{E8B7}' } else { '\u{E8A5}' },
            &glyph_rect,
            muted,
            type_scale::ICON.size,
        );
        pen.text(label, &name_rect, text, name_token, false);
        if let Some(state) = root_state {
            let tone = match (state, tones.high_contrast, selected) {
                (_, true, _) => text,
                (RootState::Unavailable, false, _) => tones.warning,
                (RootState::Scanning, false, _) => muted,
            };
            pen.text(state.label(), &state_rect, tone, type_scale::CAPTION, false);
        }
        if focus {
            paint_focus(pen, &rect, tones, dpi);
        }
    };
    paint_with(dc, &rect, theme, dpi, fonts, &draw_row);
}

/// The width of `text` in `font` on `dc`, in pixels (0 without a font).
fn measure(dc: windows::Win32::Graphics::Gdi::HDC, font: HFONT, text: &str) -> i32 {
    use windows::Win32::{Foundation::SIZE, Graphics::Gdi::GetTextExtentPoint32W};
    if text.is_empty() || font.is_invalid() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    // SAFETY: the DC belongs to the caller's paint; the previous font is
    // selected back.
    unsafe {
        let previous = SelectObject(dc, HGDIOBJ(font.0));
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, previous);
    }
    size.cx
}

/// `text` shortened in the middle with "…" until `measure` says it fits
/// `room` (a folder path keeps its start and, longer, its end). Unchanged
/// when it fits.
pub(super) fn middle_ellipsis(text: &str, room: i32, measure: impl Fn(&str) -> i32) -> String {
    if measure(text) <= room {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let compose = |keep: usize| -> String {
        let head = keep / 3;
        let tail = keep - head;
        chars[..head]
            .iter()
            .chain(std::iter::once(&'\u{2026}'))
            .chain(&chars[chars.len() - tail..])
            .collect()
    };
    // The longest shortening that fits (at least the ellipsis alone).
    let (mut low, mut high) = (0, chars.len().saturating_sub(1));
    while low < high {
        let middle = (low + high).div_ceil(2);
        if measure(&compose(middle)) <= room {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    compose(low)
}

/// A recent file's name and its folder (the full path when it has no
/// separator).
pub(super) fn recent_parts(path: &str) -> (String, String) {
    match path.rfind(['\\', '/']) {
        Some(split) if split + 1 < path.len() => {
            let folder = &path[..split];
            // A drive root keeps its separator ("C:\").
            let folder = if folder.ends_with(':') {
                format!("{folder}\\")
            } else {
                folder.to_owned()
            };
            (path[split + 1..].to_owned(), folder)
        }
        _ => (path.to_owned(), String::new()),
    }
}

/// Gives the view selector its flat pivot look (`paint_selector`) and
/// hover tracking. The control stays a native tab control: selection,
/// keys and the UI Automation tab items are the platform's.
pub(super) fn flatten_selector(selector: HWND) {
    // SAFETY: subclasses a control of this thread; removed at WM_NCDESTROY.
    let _ = unsafe { SetWindowSubclass(selector, Some(selector_proc), SELECTOR_SUBCLASS, 0) };
    style::track_hover(selector, style::HoverKind::Tabs);
}

const SELECTOR_SUBCLASS: usize = 0x4D58_5356;

unsafe extern "system" fn selector_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            if !paint_selector(hwnd) {
                // SAFETY: default painting when the state is busy.
                return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            // SAFETY: default processing, then a repaint request.
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            result
        }
        WM_NCDESTROY => {
            // SAFETY: removes this procedure from its own window.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(selector_proc), SELECTOR_SUBCLASS) };
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        // SAFETY: default processing of the subclassed control.
        _ => unsafe { DefSubclassProc(hwnd, message, wparam, lparam) },
    }
}

/// Paints the view selector as a segmented control (spec 5.5, UI-21): on
/// the pane colour, a 32-DIP `deck_hover` track (`radius::BUTTON`) across
/// the three tab items, centred in their 44-DIP height; the selected
/// segment `raised` with a `hairline` stroke and a one-pixel lower stroke
/// of `text` at 8 % (E2), its label `body_strong` `text`; the other labels
/// `body` `text_secondary` (`text` under the pointer, on a `deck_pressed`
/// segment); the 2-DIP `primary` focus ring around the selected segment
/// while the selector has the focus and keyboard cues are on. High
/// contrast (GDI): a Window track with a one-pixel WindowText frame, the
/// selected segment a 2-DIP Highlight frame with its label in WindowText
/// (no fill, so the chrome stays on Window), hover a one-pixel Highlight
/// frame, the focus ring WindowText. Returns false (nothing painted) while the
/// shell state is busy.
fn paint_selector(hwnd: HWND) -> bool {
    use crate::theme::{radius, type_scale};
    const TCM_GETITEMCOUNT: u32 = 0x1304;
    const TCM_GETITEMRECT: u32 = 0x130A;
    const TCM_GETCURSEL: u32 = 0x130B;
    // SAFETY: the parent is the shell window on this thread.
    let Some(state) = (unsafe { GetParent(hwnd) })
        .ok()
        .and_then(|parent| unsafe { app_state_handle(parent) })
    else {
        return false;
    };
    let Some((theme, colors, fonts, dpi)) = state.try_borrow().ok().and_then(|state| {
        let fonts = state.chrome.row_fonts()?;
        Some((state.theme, super::palette(state.theme), fonts, state.dpi))
    }) else {
        return false;
    };
    drop(state);
    let tones = RowTones::new(theme, colors);
    let px = |value: u32| render2d::px(value, dpi);
    // Control queries first: no paint DC is open while messages are sent.
    let count = usize::try_from(send(hwnd, TCM_GETITEMCOUNT, 0, 0).0).unwrap_or(0);
    let selected = usize::try_from(send(hwnd, TCM_GETCURSEL, 0, 0).0).ok();
    let items: Vec<RECT> = (0..count)
        .map(|index| {
            let mut rect = RECT::default();
            send(
                hwnd,
                TCM_GETITEMRECT,
                index,
                std::ptr::from_mut(&mut rect) as isize,
            );
            rect
        })
        .collect();
    let cues = keyboard_cues(hwnd);
    // SAFETY: reads this thread's focus window.
    let focused = unsafe { GetFocus() } == hwnd;
    let hot = style::hot(hwnd);
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    let mut client = RECT::default();
    // SAFETY: plain query of this thread's window.
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let track = segment_track(&items, &client, dpi);
    // Each label in its full form, else the short one ("Recent") when the
    // segment is too narrow; the tab item text, its UIA name, stays the
    // full one. Measured with the SemiBold face, the widest of the two.
    let labels: Vec<(RECT, &'static str)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, rect)| {
            let mode = SidebarMode::from_index(index)?;
            let segment = segment_rect(rect, &track, dpi);
            let room = (segment.right - segment.left - px(8)).max(0);
            let label = [mode.label(), mode.short_label()]
                .into_iter()
                .find(|label| measure(dc, fonts.strong, label) <= room)
                .unwrap_or(mode.short_label());
            Some((segment, label))
        })
        .collect();
    let track_radius = px(radius::BUTTON);
    let segment_radius = px(radius::CONTROL);
    // The segment slide (spec 3.9 `normal`, UI-58): the selected face
    // moves from the previous segment to the new one. Without motion it is
    // drawn on the new one at once.
    let previous = SELECTOR_SHOWN.with(|shown| shown.replace(selected));
    if let (Some(from), Some(to)) = (previous, selected)
        && from != to
    {
        let start = super::anim::value(hwnd, SEGMENT_SLIDE_KEY).unwrap_or(from as f32);
        super::anim::start(
            hwnd,
            SEGMENT_SLIDE_KEY,
            start,
            to as f32,
            crate::theme::motion::NORMAL,
            crate::theme::motion::DECELERATE,
            super::anim::allowed(),
        );
    }
    let selected_face = selected.and_then(|index| {
        let rect = labels.get(index)?.0;
        let Some(position) = super::anim::value(hwnd, SEGMENT_SLIDE_KEY) else {
            return Some(rect);
        };
        Some(
            slide_rect(
                &labels.iter().map(|(rect, _)| *rect).collect::<Vec<_>>(),
                position,
            )
            .unwrap_or(rect),
        )
    });
    let draw = |pen: &mut dyn Pen| {
        pen.fill(&client, tones.background);
        if track.right <= track.left {
            return;
        }
        if tones.high_contrast {
            pen.stroke_round(&track, tones.stroke, track_radius, 1);
        } else {
            pen.fill_round(&track, tones.track, track_radius);
        }
        // The selected face first (it may be between two segments while
        // it slides), then each segment's hover face and label.
        if let Some(face) = selected_face.as_ref() {
            if tones.high_contrast {
                // A 2-DIP Highlight frame, no fill: the chrome stays on
                // Window (the high-contrast gate).
                pen.stroke_round(face, tones.primary, segment_radius, px(2));
            } else {
                pen.fill_round(face, tones.raised, segment_radius);
                pen.stroke_round(face, tones.hairline, segment_radius, 1);
                // E2: the one-pixel lower stroke at 8 % text.
                pen.fill(
                    &RECT {
                        left: face.left + segment_radius,
                        right: face.right - segment_radius,
                        top: face.bottom - 1,
                        bottom: face.bottom,
                    },
                    colors.raised.mix(colors.text, 8),
                );
            }
        }
        for (index, (segment, label)) in labels.iter().enumerate() {
            let is_selected = selected == Some(index);
            let is_hot = hot == i32::try_from(index).ok() && !is_selected;
            let color = if is_selected {
                tones.text
            } else if is_hot {
                if tones.high_contrast {
                    pen.stroke_round(segment, tones.hover, segment_radius, 1);
                } else {
                    pen.fill_round(segment, tones.pressed, segment_radius);
                }
                tones.text
            } else {
                tones.muted
            };
            let token = if is_selected {
                type_scale::BODY_STRONG
            } else {
                type_scale::BODY
            };
            pen.text(label, segment, color, token, true);
            if is_selected && focused && cues {
                pen.stroke_round(
                    &style::inset(segment, -px(1), -px(1)),
                    tones.focus,
                    segment_radius + px(1),
                    px(crate::theme::metrics::FOCUS_RING),
                );
            }
        }
    };
    paint_with(dc, &client, theme, dpi, fonts, &draw);
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(hwnd, &paint) };
    true
}

/// The key of the selector's segment slide in its animation clock.
const SEGMENT_SLIDE_KEY: u64 = 2;

thread_local! {
    /// The selected segment last painted (the slide's start).
    static SELECTOR_SHOWN: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The rectangle at fractional segment `position` between the segments
/// `rects` (0.0 the first, 1.5 halfway between the second and the third):
/// each edge moves linearly. `None` without segments.
pub(super) fn slide_rect(rects: &[RECT], position: f32) -> Option<RECT> {
    let last = rects.len().checked_sub(1)?;
    let position = position.clamp(0.0, last as f32);
    let lower = (position.floor() as usize).min(last);
    let upper = (lower + 1).min(last);
    let amount = position - lower as f32;
    let (a, b) = (rects[lower], rects[upper]);
    let mix = |from: i32, to: i32| (from as f32 + (to - from) as f32 * amount).round() as i32;
    Some(RECT {
        left: mix(a.left, b.left),
        top: mix(a.top, b.top),
        right: mix(a.right, b.right),
        bottom: mix(a.bottom, b.bottom),
    })
}

/// Whether `window` shows keyboard cues (focus rings): `WM_QUERYUISTATE`
/// without `UISF_HIDEFOCUS`.
fn keyboard_cues(window: HWND) -> bool {
    const WM_QUERYUISTATE: u32 = 0x0129;
    const UISF_HIDEFOCUS: isize = 0x1;
    send(window, WM_QUERYUISTATE, 0, 0).0 & UISF_HIDEFOCUS == 0
}

/// The selector's track: from the first item's left to the last item's
/// right, [`SEGMENT_TRACK`] DIPs high, centred on the items' row, inside
/// `client`. Empty without items.
pub(super) fn segment_track(items: &[RECT], client: &RECT, dpi: u32) -> RECT {
    let (Some(first), Some(last)) = (items.first(), items.last()) else {
        return RECT::default();
    };
    let height = render2d::px(SEGMENT_TRACK, dpi).min(client.bottom - client.top);
    let centre = (first.top + first.bottom) / 2;
    let top = (centre - height / 2).max(client.top);
    RECT {
        left: first.left.max(client.left),
        top,
        right: last.right.min(client.right),
        bottom: (top + height).min(client.bottom),
    }
}

/// One segment: the tab item's span inside the track, inset by
/// [`SEGMENT_INSET`] DIPs.
pub(super) fn segment_rect(item: &RECT, track: &RECT, dpi: u32) -> RECT {
    let inset = render2d::px(SEGMENT_INSET, dpi);
    RECT {
        left: item.left.max(track.left) + inset,
        top: track.top + inset,
        right: item.right.min(track.right) - inset,
        bottom: track.bottom - inset,
    }
}

/// The resize handle (.NET `SidebarResizeHandle`): drag with the pointer,
/// or focus it and use Left/Right (16 DIPs), Home (narrowest) and End
/// (widest). The width is saved when a drag ends and after each key.
unsafe extern "system" fn splitter_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the parent is the shell window on this thread; the handle
    // helper returns a scoped strong reference and no borrow.
    let parent = unsafe { GetParent(hwnd) }.ok();
    match message {
        WM_LBUTTONDOWN => {
            // SAFETY: capture for this thread's own window.
            unsafe {
                SetCapture(hwnd);
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
            }
            if let Some(parent) = parent {
                chrome::begin_sidebar_drag(parent);
            }
            // The line shows while dragging.
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(parent) = parent {
                chrome::drag_sidebar(parent);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: releases this thread's capture; WM_CAPTURECHANGED
            // finishes the drag.
            let _ = unsafe { ReleaseCapture() };
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Some(parent) = parent {
                chrome::end_sidebar_drag(parent);
            }
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // SAFETY: shared system cursor.
            if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_SIZEWE) } {
                unsafe { SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        WM_KEYDOWN => match (parent, sidebar_resize_key(wparam.0 as u16)) {
            (Some(parent), Some(step)) => {
                chrome::resize_sidebar_by_key(parent, step);
                LRESULT(0)
            }
            // SAFETY: default handling for this window.
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        },
        WM_SETFOCUS | WM_KILLFOCUS => {
            // SAFETY: repaint request for this thread's own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
            LRESULT(0)
        }
        WM_PAINT => {
            paint_splitter(hwnd, parent);
            LRESULT(0)
        }
        // SAFETY: default handling for this window.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The splitter (spec 5.5, UI-24): invisible at rest (the pane colour);
/// under the pointer and while dragging a 2-DIP `primary` line in its
/// middle; with the keyboard focus the same line, plus the 2-DIP focus ring
/// while keyboard cues are on. High contrast: Window, a Highlight line and
/// a WindowText ring.
fn paint_splitter(hwnd: HWND, parent: Option<HWND>) {
    let colors = parent
        // SAFETY: as in `splitter_proc`.
        .and_then(|parent| unsafe { app_state_handle(parent) })
        .and_then(|state| {
            state
                .try_borrow()
                .ok()
                .map(|state| (state.theme, super::palette(state.theme), state.dpi))
        });
    // SAFETY: reads this thread's focus and capture windows.
    let (focused, dragging) = unsafe {
        (
            GetFocus() == hwnd,
            windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == hwnd,
        )
    };
    let hot = style::hot(hwnd).is_some();
    let cues = focused && keyboard_cues(hwnd);
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair for this window's WM_PAINT.
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    let mut client = RECT::default();
    if let (Some((theme, colors, dpi)), Ok(())) =
        (colors, unsafe { GetClientRect(hwnd, &mut client) })
    {
        let tones = RowTones::new(theme, colors);
        let line = splitter_line(&client, dpi);
        let ring = render2d::px(crate::theme::metrics::FOCUS_RING, dpi);
        let draw = |pen: &mut dyn Pen| {
            pen.fill(&client, tones.background);
            if hot || dragging || focused {
                pen.fill(&line, tones.primary);
            }
            if cues {
                pen.stroke_round(&client, tones.focus, render2d::px(2, dpi), ring);
            }
        };
        paint_with(dc, &client, theme, dpi, RowFonts::default(), &draw);
    }
    // SAFETY: ends the paint started above.
    let _ = unsafe { EndPaint(hwnd, &paint) };
}

/// The splitter's 2-DIP line, centred in `client`.
pub(super) fn splitter_line(client: &RECT, dpi: u32) -> RECT {
    let width = render2d::px(crate::theme::metrics::THREAD_WIDTH, dpi)
        .max(1)
        .min(client.right - client.left);
    let left = client.left + (client.right - client.left - width) / 2;
    RECT {
        left,
        right: left + width,
        ..*client
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Dip;

    const SCALES: [u32; 5] = [96, 120, 144, 168, 192];

    /// UI-58: the selected face slides between segments; at whole
    /// positions it is exactly a segment, and it never leaves the track.
    #[test]
    fn the_segment_slide_moves_each_edge_between_segments() {
        let segment = |left: i32| RECT {
            left,
            top: 4,
            right: left + 80,
            bottom: 36,
        };
        let rects = [segment(0), segment(80), segment(160)];
        assert_eq!(slide_rect(&rects, 0.0), Some(rects[0]));
        assert_eq!(slide_rect(&rects, 2.0), Some(rects[2]));
        assert_eq!(slide_rect(&rects, 0.5), Some(segment(40)));
        assert_eq!(slide_rect(&rects, 1.25), Some(segment(100)));
        assert_eq!(slide_rect(&rects, -3.0), Some(rects[0]));
        assert_eq!(slide_rect(&rects, 9.0), Some(rects[2]));
        assert_eq!(slide_rect(&[], 1.0), None);
    }

    /// The three view items always fit inside the selector, at 100, 150
    /// and 200 % and every pane width (the 220-DIP minimum, the 240-DIP
    /// compact pane without a splitter, the 280-DIP default, the 520-DIP
    /// maximum), so the tab control never shows its scroll arrows. The
    /// selector sits inside the 8-DIP pane padding (UI-21) next to the
    /// 8-DIP splitter (UI-24).
    #[test]
    fn the_view_items_always_fit_the_pane() {
        for dpi in SCALES {
            for (pane, splitter) in [(220, true), (240, false), (280, true), (520, true)] {
                let splitter = if splitter {
                    Dip::SPLITTER_WIDTH.to_pixels(dpi)
                } else {
                    0
                };
                let width =
                    Dip(pane).to_pixels(dpi) - splitter - 2 * Dip(PANE_PADDING).to_pixels(dpi);
                let item = selector_item_width(width, dpi);
                // A 2-pixel lead and 2 pixels of selected-tab inflation on
                // each side are the most the control adds.
                assert!(3 * item + 6 <= width, "{pane} DIPs at {dpi} DPI");
                // Equal shares: nothing wasted beyond the slack.
                assert!(width - 3 * item <= dip(SELECTOR_SLACK, dpi) + 3);
                // Every segment keeps room for a label of at least the
                // short form's width at 14 DIPs (about 60 DIPs).
                let segment = segment_rect(
                    &RECT {
                        left: 2,
                        top: 0,
                        right: 2 + item as i32,
                        bottom: Dip(44).to_pixels(dpi) as i32,
                    },
                    &RECT {
                        left: 2,
                        top: Dip(6).to_pixels(dpi) as i32,
                        right: 2 + 3 * item as i32,
                        bottom: Dip(38).to_pixels(dpi) as i32,
                    },
                    dpi,
                );
                assert!(
                    segment.right - segment.left >= Dip(54).to_pixels(dpi) as i32,
                    "{pane} DIPs at {dpi} DPI"
                );
            }
        }
    }

    /// The chevrons stay visible when the pointer leaves the tree, as in
    /// the .NET `TreeView`: the control never fades them, and the rows
    /// draw the glyph chevrons (`E76C` closed, `E70D` open) for every
    /// folder, with no pointer state in the choice (UI-22).
    #[test]
    fn tree_chevrons_never_fade_out() {
        assert_eq!(TREE_EXTENDED & TVS_EX_FADEINOUTEXPANDOS, 0);
        assert_ne!(TREE_EXTENDED & TVS_EX_DOUBLEBUFFER, 0);
        assert_eq!(tree_chevron(true, false), Some('\u{E76C}'));
        assert_eq!(tree_chevron(true, true), Some('\u{E70D}'));
        assert_eq!(tree_chevron(false, false), None);
        assert_eq!(tree_chevron(false, true), None);
    }

    /// The segmented track spans the items, is 32 DIPs high and centred
    /// on the 44-DIP items; the segments sit 2 DIPs inside it.
    #[test]
    fn the_segment_track_is_centred_on_the_items() {
        for dpi in SCALES {
            let px = |value: u32| Dip(value).to_pixels(dpi) as i32;
            let items = [
                RECT {
                    left: 2,
                    top: 0,
                    right: px(80),
                    bottom: px(44),
                },
                RECT {
                    left: px(80),
                    top: 0,
                    right: px(160),
                    bottom: px(44),
                },
                RECT {
                    left: px(160),
                    top: 0,
                    right: px(240),
                    bottom: px(44),
                },
            ];
            let client = RECT {
                left: 0,
                top: 0,
                right: px(250),
                bottom: px(48),
            };
            let track = segment_track(&items, &client, dpi);
            assert_eq!(track.left, 2);
            assert_eq!(track.right, px(240));
            assert_eq!(track.bottom - track.top, px(32), "dpi={dpi}");
            assert!(((track.top + track.bottom) / 2 - px(44) / 2).abs() <= 1);
            let segment = segment_rect(&items[1], &track, dpi);
            assert_eq!(segment.left, px(80) + px(2));
            assert_eq!(segment.right, px(160) - px(2));
            assert_eq!(segment.top, track.top + px(2));
            assert_eq!(segment.bottom, track.bottom - px(2));
        }
        assert_eq!(segment_track(&[], &RECT::default(), 96), RECT::default());
    }

    /// The filter field is 32 DIPs high, centred in its 40-DIP row, with
    /// the 28-DIP glyph slot first and the 20-DIP edit after it, inside
    /// the field (UI-22, the find field's geometry).
    #[test]
    fn the_filter_field_holds_the_glyph_and_the_edit() {
        for dpi in SCALES {
            let px = |value: u32| Dip(value).to_pixels(dpi);
            let row = PixelRect {
                x: px(8),
                y: px(100),
                width: px(264),
                height: px(FILTER_ROW),
            };
            let parts = filter_geometry(row, dpi);
            assert_eq!(parts.field.height, px(32), "dpi={dpi}");
            assert_eq!(parts.field.x, row.x);
            assert_eq!(parts.field.width, row.width);
            assert_eq!(parts.field.y, row.y + (row.height - px(32)) / 2);
            assert_eq!(parts.glyph.width, px(28));
            assert_eq!(parts.glyph.x, parts.field.x);
            assert_eq!(parts.edit.x, parts.glyph.right());
            assert_eq!(parts.edit.height, px(20));
            assert!(parts.edit.y > parts.field.y);
            assert!(parts.edit.bottom() < parts.field.bottom());
            assert!(parts.edit.right() < parts.field.right());
        }
        // A hidden row (height 0) gives an empty field and edit.
        let hidden = filter_geometry(
            PixelRect {
                x: 8,
                y: 8,
                width: 200,
                height: 0,
            },
            96,
        );
        assert_eq!(hidden.field.height, 0);
        assert_eq!(hidden.edit.height, 0);
    }

    /// The reading thread: rows before the current heading are read, the
    /// current one is marked, the rest are ahead; the line reaches the
    /// current node and stops there; no report means nothing is read.
    #[test]
    fn the_reading_thread_follows_the_current_heading() {
        assert_eq!(node_state(0, Some(2)), NodeState::Read);
        assert_eq!(node_state(2, Some(2)), NodeState::Current);
        assert_eq!(node_state(3, Some(2)), NodeState::Ahead);
        assert_eq!(node_state(0, None), NodeState::Ahead);
        // First row: no upper half; last row: no lower half.
        assert_eq!(thread_halves(0, 5, Some(2)), (None, Some(true)));
        assert_eq!(thread_halves(2, 5, Some(2)), (Some(true), Some(false)));
        assert_eq!(thread_halves(3, 5, Some(2)), (Some(false), Some(false)));
        assert_eq!(thread_halves(4, 5, Some(2)), (Some(false), None));
        assert_eq!(thread_halves(0, 1, Some(0)), (None, None));
        assert_eq!(thread_halves(1, 3, None), (Some(false), Some(false)));
        // Nodes: rings of 10 and 8 for levels 1 and 2, a 6-DIP dot below;
        // the current heading's node is 10 at every level.
        assert_eq!(node_diameter(1, NodeState::Ahead), 10);
        assert_eq!(node_diameter(2, NodeState::Read), 8);
        assert_eq!(node_diameter(4, NodeState::Ahead), 6);
        assert_eq!(node_diameter(4, NodeState::Current), 10);
        // UI-31: filled up to and including the current heading, hollow
        // rings after it.
        assert!(node_filled(NodeState::Read));
        assert!(node_filled(NodeState::Current));
        assert!(!node_filled(NodeState::Ahead));
        // The item data is the .NET indent: 14 DIPs per level.
        for level in 1_u8..=6 {
            let entry = OutlineEntry {
                text: String::new(),
                slug: String::new(),
                level,
            };
            assert_eq!(outline_level(entry.indent_dip()), u32::from(level));
        }
    }

    /// A folder path that does not fit loses its middle, keeps its start
    /// and its end, and never exceeds the room.
    #[test]
    fn long_folders_are_shortened_in_the_middle() {
        let count = |text: &str| i32::try_from(text.chars().count()).unwrap();
        let path = r"C:\Users\reader\Documents\projects\marknexia\docs";
        assert_eq!(middle_ellipsis(path, 100, count), path);
        let short = middle_ellipsis(path, 20, count);
        assert_eq!(count(&short), 20);
        assert!(short.contains('\u{2026}'));
        assert!(short.starts_with(r"C:\Us"));
        assert!(short.ends_with(r"xia\docs"));
        // No room: the ellipsis alone.
        assert_eq!(middle_ellipsis(path, 0, count), "\u{2026}");
    }

    /// A library folder's state is shown apart from its name; the item
    /// text (its accessible name) carries both.
    #[test]
    fn library_root_states_split_from_the_name() {
        assert_eq!(
            split_root_state("not-there (unavailable)"),
            ("not-there", Some(RootState::Unavailable))
        );
        assert_eq!(
            split_root_state("notes (scanning\u{2026})"),
            ("notes", Some(RootState::Scanning))
        );
        assert_eq!(split_root_state("docs"), ("docs", None));
        assert_eq!(RootState::Unavailable.label(), "Unavailable");
    }

    /// The splitter's line is 2 DIPs, centred in the 8-DIP hit area.
    #[test]
    fn the_splitter_line_is_centred() {
        assert_eq!(crate::theme::metrics::SPLITTER_HIT, 8);
        assert_eq!(Dip::SPLITTER_WIDTH.0, 8);
        for dpi in SCALES {
            let width = Dip::SPLITTER_WIDTH.to_pixels(dpi) as i32;
            let client = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: 100,
            };
            let line = splitter_line(&client, dpi);
            assert_eq!(line.right - line.left, Dip(2).to_pixels(dpi) as i32);
            assert!((line.left - (width - line.right)).abs() <= 1, "dpi={dpi}");
            assert_eq!((line.top, line.bottom), (0, 100));
        }
    }
}
