//! UI Automation semantics shared by the native providers and static tests.

use crate::tabs::{TabId, TabStore};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessibleRole {
    TabControl,
    TabItem,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccessibleElement {
    name: String,
    role: AccessibleRole,
    tab_id: Option<TabId>,
    selected: bool,
}

impl AccessibleElement {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub const fn role(&self) -> AccessibleRole {
        self.role
    }

    #[must_use]
    pub const fn is_selected(&self) -> bool {
        self.selected
    }
}

pub struct AccessibilityTree {
    root: AccessibleElement,
    children: Vec<AccessibleElement>,
    connected: bool,
}

impl AccessibilityTree {
    #[must_use]
    pub fn from_tabs(tabs: &TabStore) -> Self {
        Self {
            root: AccessibleElement {
                name: "Document tabs".into(),
                role: AccessibleRole::TabControl,
                tab_id: None,
                selected: false,
            },
            children: tabs
                .tabs()
                .iter()
                .map(|tab| AccessibleElement {
                    name: tab.title().into(),
                    role: AccessibleRole::TabItem,
                    tab_id: Some(tab.id()),
                    selected: tabs.active_id() == Some(tab.id()),
                })
                .collect(),
            connected: true,
        }
    }

    #[must_use]
    pub fn root(&self) -> &AccessibleElement {
        &self.root
    }

    #[must_use]
    pub fn children(&self) -> &[AccessibleElement] {
        if self.connected { &self.children } else { &[] }
    }

    #[must_use]
    pub fn selected_tab(&self) -> Option<TabId> {
        self.connected.then(|| {
            self.children
                .iter()
                .find(|child| child.selected)
                .and_then(|child| child.tab_id)
        })?
    }

    pub fn select(&self, tabs: &mut TabStore, tab_id: TabId) -> bool {
        self.connected && tabs.select(tab_id)
    }

    pub fn disconnect(&mut self) {
        self.connected = false;
        self.children.clear();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutomationSmokeContract {
    pub root_control_type: &'static str,
    pub child_control_type: &'static str,
    pub requires_selection_pattern: bool,
    pub requires_active_view_change: bool,
    pub rejects_default_hwnd_proxy: bool,
}

pub const AUTOMATION_SMOKE_CONTRACT: AutomationSmokeContract = AutomationSmokeContract {
    root_control_type: "TabControl",
    child_control_type: "TabItem",
    requires_selection_pattern: true,
    requires_active_view_change: true,
    rejects_default_hwnd_proxy: true,
};

/// Equal-width tab slots shared by painting, hit testing, and UIA bounds so
/// every surface agrees on where a tab is. The last slot absorbs remainders.
#[must_use]
pub fn tab_slot(total_width: i32, count: usize, index: usize) -> Option<(i32, i32)> {
    if count == 0 || index >= count {
        return None;
    }
    let total = total_width.max(0);
    let width = total / count as i32;
    let left = width * index as i32;
    let right = if index + 1 == count {
        total
    } else {
        left + width
    };
    Some((left, right))
}

/// The width that `count` tabs occupy in a strip `total_width` pixels wide
/// when no tab may be wider than `max_tab` pixels (`Dip::TAB_MAX_WIDTH` at
/// the current DPI). Pass the result to [`tab_slot`], [`tab_index_at`] and
/// [`hit_test_tab`] as their `total_width`: the tabs then sit at the start
/// of the strip, each at most `max_tab` wide, and shrink equally when they
/// do not fit. The rest of the strip is empty. Painting, hit testing and
/// the UIA bounds all use it, so they agree.
#[must_use]
pub fn tabs_extent(total_width: i32, count: usize, max_tab: i32) -> i32 {
    let total = total_width.max(0);
    let Ok(count) = i32::try_from(count) else {
        return total;
    };
    if count == 0 {
        return 0;
    }
    total.min(max_tab.max(1).saturating_mul(count))
}

/// The accessible name of the "Open file in new tab" button after the
/// last tab (UI revamp D-4, `compat/decisions/ui-revamp.md` UI-56).
pub const NEW_TAB_BUTTON_NAME: &str = "Open file in new tab";
/// Its automation id (it has no window of its own: it lives in the tab
/// strip, so the id is given here).
pub const NEW_TAB_AUTOMATION_ID: &str = "2079";

/// Like [`tabs_extent`], with `button` pixels kept free after the tabs for
/// the "Open file in new tab" button (D-4): the tabs shrink before the
/// button leaves the strip. Painting, hit testing and the UIA bounds use
/// this, so they agree.
#[must_use]
pub fn tab_row_extent(total_width: i32, count: usize, max_tab: i32, button: i32) -> i32 {
    tabs_extent(
        total_width.max(0).saturating_sub(button.max(0)),
        count,
        max_tab,
    )
}

/// The "Open file in new tab" button (D-4): `button` pixels wide (the
/// 44-DIP target) right after the last tab, or `None` when the strip is too
/// narrow for it.
#[must_use]
pub fn new_tab_slot(
    total_width: i32,
    count: usize,
    max_tab: i32,
    button: i32,
) -> Option<(i32, i32)> {
    let left = tab_row_extent(total_width, count, max_tab, button);
    let right = left.saturating_add(button);
    (button > 0 && right <= total_width.max(0)).then_some((left, right))
}

/// The close button of a tab slot `left..right` in a strip `height` pixels
/// high: a square of the strip height at the slot's right edge. It must be at
/// least `minimum` pixels (the 44-DIP target at the current DPI) and at most
/// half the slot width; otherwise the tab has no close button (it is hidden,
/// and offscreen in UIA). Painting, hit testing and the UIA close-button
/// bounds all use this, so they agree.
#[must_use]
pub fn close_button_slot(left: i32, right: i32, height: i32, minimum: i32) -> Option<(i32, i32)> {
    let width = right.saturating_sub(left);
    let size = height.max(0);
    (size > 0 && size >= minimum && size <= width / 2).then(|| (right - size, right))
}

/// Where a point in the tab strip falls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabHit {
    /// The tab body at this index: selects, or starts a drag.
    Body(usize),
    /// The close button of the tab at this index.
    Close(usize),
}

/// The tab slot that contains `x`. Points before the first slot map to the
/// first tab and points after the last slot to the last tab, as pointer
/// selection and drag reordering need.
#[must_use]
pub fn tab_index_at(total_width: i32, count: usize, x: i32) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(
        (0..count)
            .find(|index| tab_slot(total_width, count, *index).is_some_and(|(_, right)| x < right))
            .unwrap_or(count - 1),
    )
}

/// Hit-tests a point at `x` (strip coordinates) in a strip `height` high;
/// `minimum` is the smallest close button, as for [`close_button_slot`].
#[must_use]
pub fn hit_test_tab(
    total_width: i32,
    height: i32,
    minimum: i32,
    count: usize,
    x: i32,
) -> Option<TabHit> {
    if x < 0 || x >= total_width {
        // The empty strip after the last tab.
        return None;
    }
    let index = tab_index_at(total_width, count, x)?;
    let (left, right) = tab_slot(total_width, count, index)?;
    match close_button_slot(left, right, height, minimum) {
        Some((close_left, close_right)) if x >= close_left && x < close_right => {
            Some(TabHit::Close(index))
        }
        _ => Some(TabHit::Body(index)),
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Server-side UIA vtables and SAFEARRAY ownership stay here.
#[allow(non_snake_case)] // COM method names follow the UIA ABI.
#[allow(non_upper_case_globals)] // windows-rs names UIA enum constants in PascalCase.
pub mod native {
    use std::{
        cell::{Cell, RefCell},
        ffi::c_void,
        ptr,
        rc::{Rc, Weak},
    };

    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARIANT, VT_I4, VT_UNKNOWN},
        },
        UI::{
            Accessibility::{
                ExpandCollapseState, ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded,
                IExpandCollapseProvider, IExpandCollapseProvider_Impl, IInvokeProvider,
                IInvokeProvider_Impl, IRawElementProviderFragment, IRawElementProviderFragmentRoot,
                IRawElementProviderSimple, ISelectionItemProvider, ISelectionItemProvider_Impl,
                ISelectionProvider, ISelectionProvider_Impl, IToggleProvider, IToggleProvider_Impl,
                IValueProvider, IValueProvider_Impl, NavigateDirection,
                NavigateDirection_FirstChild, NavigateDirection_LastChild,
                NavigateDirection_NextSibling, NavigateDirection_Parent,
                NavigateDirection_PreviousSibling, ProviderOptions,
                ProviderOptions_ServerSideProvider, ProviderOptions_UseComThreading,
                StructureChangeType_ChildrenInvalidated, StructureChangeType_ChildrenReordered,
                ToggleState, ToggleState_Off, ToggleState_On, UIA_AcceleratorKeyPropertyId,
                UIA_AccessKeyPropertyId, UIA_AutomationFocusChangedEventId,
                UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
                UIA_E_ELEMENTNOTAVAILABLE, UIA_ExpandCollapseExpandCollapseStatePropertyId,
                UIA_ExpandCollapsePatternId, UIA_HasKeyboardFocusPropertyId,
                UIA_HelpTextPropertyId, UIA_InvokePatternId, UIA_IsControlElementPropertyId,
                UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
                UIA_IsOffscreenPropertyId, UIA_MenuBarControlTypeId, UIA_MenuItemControlTypeId,
                UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID,
                UIA_SelectionItem_ElementSelectedEventId, UIA_SelectionItemPatternId,
                UIA_SelectionPatternId, UIA_TabControlTypeId, UIA_TabItemControlTypeId,
                UIA_ThumbControlTypeId, UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId,
                UIA_ValuePatternId, UiaAppendRuntimeId, UiaClientsAreListening,
                UiaHostProviderFromHwnd, UiaRaiseAutomationEvent,
                UiaRaiseAutomationPropertyChangedEvent, UiaRaiseStructureChangedEvent, UiaRect,
                UiaReturnRawElementProvider, UiaRootObjectId,
            },
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::GetWindowRect,
        },
    };
    // `#[implement]` and `#[interface]` expand to `::windows_core` paths, so the
    // crate depends on windows-core directly.
    use windows_core::{
        BOOL, BSTR, Error, HRESULT, IUnknown, Interface, PCWSTR, Result, implement,
    };

    use super::{
        NEW_TAB_AUTOMATION_ID, NEW_TAB_BUTTON_NAME, close_button_slot, new_tab_slot,
        tab_row_extent, tab_slot,
    };
    use crate::{
        app::AppState,
        layout::{Dip, PixelRect},
        tabs::TabId,
    };

    const S_OK: HRESULT = HRESULT(0);
    const E_POINTER: HRESULT = HRESULT(0x8000_4003_u32 as i32);
    const E_FAIL: HRESULT = HRESULT(0x8000_4005_u32 as i32);
    const ELEMENT_NOT_AVAILABLE: HRESULT = HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32);
    /// `UIA_E_INVALIDOPERATION`: the request is valid but cannot run now.
    const INVALID_OPERATION: HRESULT = HRESULT(0x8013_1509_u32 as i32);

    use abi::{
        IRawElementProviderFragmentAbi, IRawElementProviderFragmentAbi_Impl,
        IRawElementProviderFragmentRootAbi, IRawElementProviderFragmentRootAbi_Impl,
        IRawElementProviderSimpleAbi, IRawElementProviderSimpleAbi_Impl,
    };

    mod abi {
        // The generated caller-side methods are never invoked from Rust.
        #![allow(dead_code)]

        use std::ffi::c_void;

        use windows::Win32::{
            System::{Com::SAFEARRAY, Variant::VARIANT},
            UI::Accessibility::{
                NavigateDirection, ProviderOptions, UIA_PATTERN_ID, UIA_PROPERTY_ID, UiaRect,
            },
        };
        use windows_core::{HRESULT, IUnknown, IUnknown_Vtbl, interface};

        // windows-rs 0.62.2 models the nullable UIA interface returns below as
        // non-null `Result<Interface>` values, and its generated error path returns
        // the error HRESULT without writing the out pointer. These ABI-exact local
        // declarations reuse the SDK IIDs and vtable order so every interface out
        // pointer is initialized before any HRESULT is returned, and successful
        // null is expressible without UB. As in UIAutomationCore.h, all three
        // interfaces derive directly from IUnknown; Fragment and FragmentRoot do
        // NOT extend IRawElementProviderSimple, so their slots start at 3.
        #[interface("d6dd68d1-86fd-4332-8666-9abedea2d24c")]
        pub unsafe trait IRawElementProviderSimpleAbi: IUnknown {
            unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT;
            unsafe fn GetPatternProvider(
                &self,
                pattern: UIA_PATTERN_ID,
                result: *mut *mut c_void,
            ) -> HRESULT;
            unsafe fn GetPropertyValue(
                &self,
                property: UIA_PROPERTY_ID,
                result: *mut VARIANT,
            ) -> HRESULT;
            unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT;
        }

        #[interface("f7063da8-8359-439c-9297-bbc5299a7d87")]
        pub unsafe trait IRawElementProviderFragmentAbi: IUnknown {
            unsafe fn Navigate(
                &self,
                direction: NavigateDirection,
                result: *mut *mut c_void,
            ) -> HRESULT;
            unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT;
            unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT;
            unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT;
            unsafe fn SetFocus(&self) -> HRESULT;
            unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT;
        }

        #[interface("620ce2a5-ab8f-40a9-86cb-de3c75599b58")]
        pub unsafe trait IRawElementProviderFragmentRootAbi: IUnknown {
            unsafe fn ElementProviderFromPoint(
                &self,
                x: f64,
                y: f64,
                result: *mut *mut c_void,
            ) -> HRESULT;
            unsafe fn GetFocus(&self, result: *mut *mut c_void) -> HRESULT;
        }
    }

    /// Every provider here lives on the shell's STA thread and reads
    /// `Rc<RefCell<_>>` state, which only that thread may touch. Without
    /// `UseComThreading`, UIA calls a server-side provider on its own worker
    /// threads; a Select arriving there borrowed the shell state while the
    /// window thread checked the WebView session out or back in, and the
    /// window thread then saw a borrow it never took (`RefCell already
    /// borrowed` in `take_session`/`restore_session`, CI runs 48849828182,
    /// 48866521602, 48920574620, 48925188948). With it, UIA marshals each
    /// call to this STA, so the `reentry` rules cover it.
    const PROVIDER_OPTIONS: ProviderOptions =
        ProviderOptions(ProviderOptions_ServerSideProvider.0 | ProviderOptions_UseComThreading.0);

    pub fn is_uia_root_request(lparam: LPARAM) -> bool {
        lparam.0 == UiaRootObjectId as isize
    }

    /// Shell selection for UIA. Returns true once portable state, the painted
    /// tab strip, and provider state agree; the WebView controller follows on
    /// the next message-loop turn (WebView2 rejects COM inside UIA's
    /// input-synchronous call) and a failed switch reverts the selection.
    pub type SelectTab = dyn Fn(TabId) -> bool;

    /// Shell close for UIA `Invoke` on a tab's close button. Returns true
    /// once the close is queued: it runs on the next message-loop turn,
    /// because closing calls WebView2, which rejects COM inside UIA's
    /// input-synchronous call. The shell then raises the structure event.
    pub type CloseTab = dyn Fn(TabId) -> bool;

    /// The accessible name of every tab close button (the WinUI
    /// `TabViewItem` close button name).
    pub const CLOSE_BUTTON_NAME: &str = "Close Tab";
    /// Runtime-ID suffix of a tab's close button.
    const CLOSE_BUTTON_PART: i32 = 1;

    /// Runtime-ID part of the "Open file in new tab" button (D-4).
    const NEW_TAB_PART: i32 = 2;
    /// The shell's command id that opens the file picker for a new tab
    /// (the Open button's `BN_CLICKED`, `window::COMMAND_OPEN_ID`): what
    /// Ctrl+T does.
    pub const NEW_TAB_COMMAND_ID: usize = 1001;

    thread_local! {
        /// Inside the focused tab strip, keyboard focus is on the "Open
        /// file in new tab" button (D-4) instead of the selected tab. Tab
        /// moves from the tabs to the button and on; the strip is one
        /// window, so this is the only record of it.
        static NEW_TAB_FOCUS: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether the strip's keyboard focus is on the new-tab button.
    #[must_use]
    pub fn new_tab_focused() -> bool {
        NEW_TAB_FOCUS.with(Cell::get)
    }

    /// Moves the strip's keyboard focus to (`true`) or away from the
    /// new-tab button. Returns whether it changed.
    pub fn set_new_tab_focused(focused: bool) -> bool {
        NEW_TAB_FOCUS.with(|cell| cell.replace(focused) != focused)
    }

    struct TabSnapshot {
        id: TabId,
        name: String,
        selected: bool,
    }

    struct ProviderState {
        hwnd: HWND,
        app: Weak<RefCell<AppState>>,
        select: Weak<SelectTab>,
        close: Weak<CloseTab>,
        bounds: Cell<PixelRect>,
        connected: Cell<bool>,
    }

    impl ProviderState {
        fn tabs(&self) -> Result<Vec<TabSnapshot>> {
            if !self.connected.get() {
                return Err(ELEMENT_NOT_AVAILABLE.into());
            }
            let app = self
                .app
                .upgrade()
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            // A panic here would unwind across the COM boundary, so a
            // conflicting borrow is reported as a retryable failure instead.
            let app = app.try_borrow().map_err(|_| Error::from(E_FAIL))?;
            let active = app.active_tab();
            Ok(app
                .tabs()
                .tabs()
                .iter()
                .map(|tab| TabSnapshot {
                    id: tab.id(),
                    name: tab.title().to_owned(),
                    selected: active == Some(tab.id()),
                })
                .collect())
        }

        fn host_rect(&self) -> Result<RECT> {
            let mut rect = RECT::default();
            unsafe { GetWindowRect(self.hwnd, &mut rect) }?;
            Ok(rect)
        }

        fn tab_rect(&self, tabs: &[TabSnapshot], id: TabId) -> Result<UiaRect> {
            let index = tabs
                .iter()
                .position(|tab| tab.id == id)
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            let host = self.host_rect()?;
            let dpi = crate::zoom::chrome_dpi(unsafe { GetDpiForWindow(self.hwnd) }.max(96));
            let extent = tab_row_extent(
                host.right - host.left,
                tabs.len(),
                Dip::TAB_MAX_WIDTH.to_pixels(dpi) as i32,
                Dip::INTERACTION_TARGET.to_pixels(dpi) as i32,
            );
            let (left, right) = tab_slot(extent, tabs.len(), index)
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            Ok(UiaRect {
                left: f64::from(host.left + left),
                top: f64::from(host.top),
                width: f64::from(right - left),
                height: f64::from((host.bottom - host.top).max(0)),
            })
        }

        /// The close button of tab `id`, in screen coordinates; empty (and
        /// offscreen) when the slot is too narrow for a 44-DIP button.
        fn close_rect(&self, tabs: &[TabSnapshot], id: TabId) -> Result<UiaRect> {
            let tab = self.tab_rect(tabs, id)?;
            let left = tab.left as i32;
            let right = left + tab.width as i32;
            let dpi = crate::zoom::chrome_dpi(unsafe { GetDpiForWindow(self.hwnd) }.max(96));
            let minimum = Dip::INTERACTION_TARGET.to_pixels(dpi) as i32;
            Ok(
                match close_button_slot(left, right, tab.height as i32, minimum) {
                    Some((close_left, close_right)) => UiaRect {
                        left: f64::from(close_left),
                        top: tab.top,
                        width: f64::from(close_right - close_left),
                        height: tab.height,
                    },
                    None => UiaRect::default(),
                },
            )
        }

        /// The "Open file in new tab" button (D-4), in screen coordinates;
        /// empty (and offscreen) when the strip is too narrow for it.
        fn new_tab_rect(&self, count: usize) -> Result<UiaRect> {
            let host = self.host_rect()?;
            let dpi = crate::zoom::chrome_dpi(unsafe { GetDpiForWindow(self.hwnd) }.max(96));
            Ok(
                match new_tab_slot(
                    host.right - host.left,
                    count,
                    Dip::TAB_MAX_WIDTH.to_pixels(dpi) as i32,
                    Dip::INTERACTION_TARGET.to_pixels(dpi) as i32,
                ) {
                    Some((left, right)) => UiaRect {
                        left: f64::from(host.left + left),
                        top: f64::from(host.top),
                        width: f64::from(right - left),
                        height: f64::from((host.bottom - host.top).max(0)),
                    },
                    None => UiaRect::default(),
                },
            )
        }

        /// Keyboard focus is on the "Open file in new tab" button: the
        /// strip owns focus and its focus is on the button, not the tabs.
        fn new_tab_has_focus(&self) -> bool {
            new_tab_focused() && self.has_focus()
        }

        /// Whether the strip owns keyboard focus. Read from the window's
        /// own GUI thread state, not from `GetFocus`: `GetFocus` answers
        /// only for the calling thread's input queue, and UIA may call a
        /// provider from another thread, where it reports no focus (the
        /// `uia-native-keyboard` gate saw the tab control focused with no
        /// focused tab).
        fn has_focus(&self) -> bool {
            use windows::Win32::UI::WindowsAndMessaging::{
                GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId,
            };
            let thread = unsafe { GetWindowThreadProcessId(self.hwnd, None) };
            if thread == 0 {
                return false;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() {
                return info.hwndFocus == self.hwnd;
            }
            let focused = unsafe { GetFocus() };
            focused == self.hwnd
        }
    }

    #[derive(Clone)]
    pub struct NativeAccessibility {
        state: Rc<ProviderState>,
    }

    impl NativeAccessibility {
        pub fn new(
            hwnd: HWND,
            app: Weak<RefCell<AppState>>,
            select: Weak<SelectTab>,
            close: Weak<CloseTab>,
        ) -> Self {
            Self {
                state: Rc::new(ProviderState {
                    hwnd,
                    app,
                    select,
                    close,
                    bounds: Cell::new(PixelRect::default()),
                    connected: Cell::new(true),
                }),
            }
        }

        /// Raise `ElementSelected` for the newly active tab. Called by the
        /// shell after a completed selection from any input source.
        pub fn notify_selected(&self, id: TabId) {
            if !self.state.connected.get() || !unsafe { UiaClientsAreListening() }.as_bool() {
                return;
            }
            let Ok(provider) = child_simple(&self.state, id) else {
                return;
            };
            let _ = unsafe {
                UiaRaiseAutomationEvent(&provider, UIA_SelectionItem_ElementSelectedEventId)
            };
            // Keyboard focus follows selection while the strip is focused
            // (and not on the new-tab button).
            if self.state.has_focus() && !new_tab_focused() {
                let _ = unsafe {
                    UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId)
                };
            }
        }

        /// The tab strip gained keyboard focus (Tab, Shift+Tab, F6 or a
        /// click): focus belongs to the selected tab, so UIA clients hear a
        /// focus change for that tab, not for the tab control (WinUI
        /// `TabView` focuses its selected item the same way).
        pub fn notify_focused(&self) {
            if !self.state.connected.get()
                || !self.state.has_focus()
                || !unsafe { UiaClientsAreListening() }.as_bool()
            {
                return;
            }
            if new_tab_focused() {
                // D-4: focus is on the "Open file in new tab" button.
                if let Ok(provider) = new_tab_simple(&self.state) {
                    let _ = unsafe {
                        UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId)
                    };
                }
                return;
            }
            let Some(selected) = self
                .state
                .tabs()
                .ok()
                .and_then(|tabs| tabs.into_iter().find(|tab| tab.selected))
            else {
                return;
            };
            let Ok(provider) = child_simple(&self.state, selected.id) else {
                return;
            };
            let _ =
                unsafe { UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId) };
        }

        /// Tell UIA clients the tab children changed (tab opened or closed).
        pub fn notify_children_changed(&self) {
            if !self.state.connected.get() || !unsafe { UiaClientsAreListening() }.as_bool() {
                return;
            }
            let Ok(root) = root_simple(&self.state) else {
                return;
            };
            // The HWND-hosted root has no runtime ID of its own.
            let _ = unsafe {
                UiaRaiseStructureChangedEvent(
                    &root,
                    StructureChangeType_ChildrenInvalidated,
                    ptr::null_mut(),
                    0,
                )
            };
        }

        /// Tell UIA clients the tab order changed (drag reorder).
        pub fn notify_children_reordered(&self) {
            if !self.state.connected.get() || !unsafe { UiaClientsAreListening() }.as_bool() {
                return;
            }
            let Ok(root) = root_simple(&self.state) else {
                return;
            };
            let _ = unsafe {
                UiaRaiseStructureChangedEvent(
                    &root,
                    StructureChangeType_ChildrenReordered,
                    ptr::null_mut(),
                    0,
                )
            };
        }

        /// Stop serving live data and release UIA's references to the root
        /// provider, as required before the tab-strip HWND is destroyed.
        pub fn disconnect(&mut self) {
            self.state.connected.set(false);
            let _ = unsafe {
                UiaReturnRawElementProvider(
                    self.state.hwnd,
                    WPARAM(0),
                    LPARAM(0),
                    None::<&IRawElementProviderSimple>,
                )
            };
        }

        pub fn update_tab_strip_bounds(&self, bounds: PixelRect) {
            self.state.bounds.set(bounds);
        }

        pub fn tab_strip_width(&self) -> u32 {
            self.state.bounds.get().width
        }

        /// # Safety
        /// Call only from the tab strip's `WM_GETOBJECT` handler with the
        /// message's own `wparam` and `lparam`.
        pub unsafe fn return_provider(&self, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if !self.state.connected.get() {
                return LRESULT(0);
            }
            let Ok(provider) = root_simple(&self.state) else {
                return LRESULT(0);
            };
            unsafe { UiaReturnRawElementProvider(self.state.hwnd, wparam, lparam, &provider) }
        }
    }

    /// Zero the interface out pointer first, then publish an owned reference
    /// only on success. Every nullable UIA return goes through here.
    unsafe fn write_interface<T: Interface>(
        result: *mut *mut c_void,
        value: Result<Option<T>>,
    ) -> HRESULT {
        if result.is_null() {
            return E_POINTER;
        }
        unsafe { result.write(ptr::null_mut()) };
        match value {
            Ok(Some(value)) => {
                unsafe { result.write(value.into_raw()) };
                S_OK
            }
            Ok(None) => S_OK,
            Err(error) => error.code(),
        }
    }

    /// Out VARIANTs are caller-owned uninitialized storage, so they are always
    /// initialized (to VT_EMPTY on failure) without dropping prior contents.
    unsafe fn write_variant(result: *mut VARIANT, value: Result<VARIANT>) -> HRESULT {
        if result.is_null() {
            return E_POINTER;
        }
        match value {
            Ok(value) => {
                unsafe { result.write(value) };
                S_OK
            }
            Err(error) => {
                unsafe { result.write(VARIANT::default()) };
                error.code()
            }
        }
    }

    unsafe fn write_rect(result: *mut UiaRect, value: Result<UiaRect>) -> HRESULT {
        if result.is_null() {
            return E_POINTER;
        }
        let (rect, code) = match value {
            Ok(rect) => (rect, S_OK),
            Err(error) => (UiaRect::default(), error.code()),
        };
        unsafe { result.write(rect) };
        code
    }

    /// Ownership of a non-null array transfers to the caller on success.
    unsafe fn write_safearray(
        result: *mut *mut SAFEARRAY,
        value: Result<*mut SAFEARRAY>,
    ) -> HRESULT {
        if result.is_null() {
            return E_POINTER;
        }
        unsafe { result.write(ptr::null_mut()) };
        match value {
            Ok(value) => {
                unsafe { result.write(value) };
                S_OK
            }
            Err(error) => error.code(),
        }
    }

    /// Builds a one-dimensional SAFEARRAY. On any element failure the array is
    /// destroyed here, so no partially filled array escapes.
    fn build_safearray<T>(
        kind: windows::Win32::System::Variant::VARENUM,
        values: &[T],
        element: impl Fn(&T) -> *const c_void,
    ) -> Result<*mut SAFEARRAY> {
        let count = u32::try_from(values.len()).map_err(|_| Error::from(E_FAIL))?;
        let array = unsafe { SafeArrayCreateVector(kind, 0, count) };
        if array.is_null() {
            return Err(E_FAIL.into());
        }
        for (index, value) in values.iter().enumerate() {
            let index = i32::try_from(index).map_err(|_| Error::from(E_FAIL))?;
            if let Err(error) = unsafe { SafeArrayPutElement(array, &index, element(value)) } {
                let _ = unsafe { SafeArrayDestroy(array) };
                return Err(error);
            }
        }
        Ok(array)
    }

    fn root_object(state: &Rc<ProviderState>) -> RootProvider {
        RootProvider {
            state: Rc::downgrade(state),
        }
    }

    fn tab_object(state: &Rc<ProviderState>, id: TabId) -> TabProvider {
        TabProvider {
            state: Rc::downgrade(state),
            id,
        }
    }

    // The local ABI interfaces share the SDK IIDs, so QueryInterface on our
    // own object always succeeds; the result is still propagated, not unwrapped.
    fn root_simple(state: &Rc<ProviderState>) -> Result<IRawElementProviderSimple> {
        let provider: IRawElementProviderSimpleAbi = root_object(state).into();
        provider.cast()
    }

    fn root_fragment(state: &Rc<ProviderState>) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = root_object(state).into();
        provider.cast()
    }

    fn root_fragment_root(state: &Rc<ProviderState>) -> Result<IRawElementProviderFragmentRoot> {
        let provider: IRawElementProviderFragmentRootAbi = root_object(state).into();
        provider.cast()
    }

    fn child_fragment(state: &Rc<ProviderState>, id: TabId) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = tab_object(state, id).into();
        provider.cast()
    }

    fn child_simple(state: &Rc<ProviderState>, id: TabId) -> Result<IRawElementProviderSimple> {
        let provider: IRawElementProviderSimpleAbi = tab_object(state, id).into();
        provider.cast()
    }

    fn new_tab_object(state: &Rc<ProviderState>) -> NewTabProvider {
        NewTabProvider {
            state: Rc::downgrade(state),
        }
    }

    fn new_tab_fragment(state: &Rc<ProviderState>) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = new_tab_object(state).into();
        provider.cast()
    }

    fn new_tab_simple(state: &Rc<ProviderState>) -> Result<IRawElementProviderSimple> {
        let provider: IRawElementProviderSimpleAbi = new_tab_object(state).into();
        provider.cast()
    }

    fn close_fragment(state: &Rc<ProviderState>, id: TabId) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = CloseButtonProvider {
            state: Rc::downgrade(state),
            id,
        }
        .into();
        provider.cast()
    }

    // Not agile: providers hold Rc/RefCell state and must stay on the STA.
    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        IRawElementProviderFragmentRootAbi,
        ISelectionProvider,
        Agile = false
    )]
    struct RootProvider {
        state: Weak<ProviderState>,
    }

    impl RootProvider_Impl {
        fn live(&self) -> Result<Rc<ProviderState>> {
            self.state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| ELEMENT_NOT_AVAILABLE.into())
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for RootProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                if pattern == UIA_SelectionPatternId {
                    let provider: ISelectionProvider = root_object(&state).into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().map(|state| {
                if property == UIA_NamePropertyId {
                    VARIANT::from("Document tabs")
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_TabControlTypeId.0)
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                    || property == UIA_IsKeyboardFocusablePropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    // With a selected tab, focus belongs to that child.
                    let focused = state.has_focus()
                        && state
                            .tabs()
                            .is_ok_and(|tabs| !tabs.iter().any(|tab| tab.selected));
                    VARIANT::from(focused)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|state| unsafe { UiaHostProviderFromHwnd(state.hwnd) }.map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for RootProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                let tabs = state.tabs()?;
                match direction {
                    // The tabs, then the new-tab button (D-4).
                    NavigateDirection_FirstChild => match tabs.first() {
                        Some(tab) => child_fragment(&state, tab.id).map(Some),
                        None => new_tab_fragment(&state).map(Some),
                    },
                    NavigateDirection_LastChild => new_tab_fragment(&state).map(Some),
                    // The HWND host provider supplies parent and siblings.
                    _ => Ok(None),
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            // An HWND-hosted fragment root returns NULL; UIA derives its
            // runtime ID from the host HWND.
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            // An HWND-hosted fragment root may return an empty rectangle; the
            // host provider supplies the HWND bounds.
            let value = self.live().map(|_| UiaRect::default());
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            match self.live() {
                Ok(state) => match unsafe { SetFocus(Some(state.hwnd)) } {
                    Ok(_) => S_OK,
                    Err(error) => error.code(),
                },
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|state| root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentRootAbi_Impl for RootProvider_Impl {
        unsafe fn ElementProviderFromPoint(
            &self,
            x: f64,
            y: f64,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                let tabs = state.tabs()?;
                let inside = |r: &UiaRect| {
                    x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height
                };
                if inside(&state.new_tab_rect(tabs.len())?) {
                    return new_tab_fragment(&state).map(Some);
                }
                for tab in &tabs {
                    if inside(&state.close_rect(&tabs, tab.id)?) {
                        return close_fragment(&state, tab.id).map(Some);
                    }
                    if inside(&state.tab_rect(&tabs, tab.id)?) {
                        return child_fragment(&state, tab.id).map(Some);
                    }
                }
                root_fragment(&state).map(Some)
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetFocus(&self, result: *mut *mut c_void) -> HRESULT {
            // Focus inside this fragment is the selected tab while the tab
            // strip owns keyboard focus; otherwise successful null.
            let value = self.live().and_then(|state| {
                if !state.has_focus() {
                    return Ok(None);
                }
                if new_tab_focused() {
                    return new_tab_fragment(&state).map(Some);
                }
                let tabs = state.tabs()?;
                tabs.iter()
                    .find(|tab| tab.selected)
                    .map(|tab| child_fragment(&state, tab.id))
                    .transpose()
            });
            unsafe { write_interface(result, value) }
        }
    }

    impl ISelectionProvider_Impl for RootProvider_Impl {
        fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
            let state = self.live()?;
            let selected = state
                .tabs()?
                .into_iter()
                .filter(|tab| tab.selected)
                .map(|tab| child_simple(&state, tab.id))
                .collect::<Result<Vec<_>>>()?;
            // UIA expects IRawElementProviderSimple pointers stored as
            // VT_UNKNOWN. SafeArrayPutElement AddRefs each element; the local
            // references are released when `selected` drops. An empty
            // selection is an empty array, never NULL.
            build_safearray(VT_UNKNOWN, &selected, |provider| provider.as_raw())
        }

        fn CanSelectMultiple(&self) -> Result<BOOL> {
            self.live().map(|_| false.into())
        }

        fn IsSelectionRequired(&self) -> Result<BOOL> {
            self.live().map(|_| true.into())
        }
    }

    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        ISelectionItemProvider,
        Agile = false
    )]
    struct TabProvider {
        state: Weak<ProviderState>,
        id: TabId,
    }

    impl TabProvider_Impl {
        /// Resolves the provider by immutable `TabId`; a closed tab or a
        /// disconnected shell reports `UIA_E_ELEMENTNOTAVAILABLE`.
        fn live(&self) -> Result<(Rc<ProviderState>, Vec<TabSnapshot>)> {
            let state = self
                .state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            let tabs = state.tabs()?;
            if tabs.iter().any(|tab| tab.id == self.id) {
                Ok((state, tabs))
            } else {
                Err(ELEMENT_NOT_AVAILABLE.into())
            }
        }

        fn index_in(&self, tabs: &[TabSnapshot]) -> Result<usize> {
            tabs.iter()
                .position(|tab| tab.id == self.id)
                .ok_or_else(|| ELEMENT_NOT_AVAILABLE.into())
        }

        fn select_now(&self) -> Result<()> {
            let (state, tabs) = self.live()?;
            if tabs.iter().any(|tab| tab.id == self.id && tab.selected) {
                return Ok(());
            }
            let select = state
                .select
                .upgrade()
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            // No provider borrow is held here: `tabs` is an owned snapshot.
            if select(self.id) {
                Ok(())
            } else {
                Err(INVALID_OPERATION.into())
            }
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for TabProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, _)| {
                if pattern == UIA_SelectionItemPatternId {
                    let provider: ISelectionItemProvider = tab_object(&state, self.id).into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, tabs)| {
                let tab = &tabs[self.index_in(&tabs)?];
                Ok(if property == UIA_NamePropertyId {
                    VARIANT::from(tab.name.as_str())
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_TabItemControlTypeId.0)
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                    || property == UIA_IsKeyboardFocusablePropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    VARIANT::from(tab.selected && state.has_focus() && !new_tab_focused())
                } else {
                    VARIANT::default()
                })
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            // Non-HWND fragment children have no host provider.
            let value = self.live().map(|_| None::<IUnknown>);
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for TabProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, tabs)| {
                let index = self.index_in(&tabs)?;
                match direction {
                    NavigateDirection_Parent => root_fragment(&state).map(Some),
                    // After the last tab: the new-tab button (D-4).
                    NavigateDirection_NextSibling => match tabs.get(index + 1) {
                        Some(tab) => child_fragment(&state, tab.id).map(Some),
                        None => new_tab_fragment(&state).map(Some),
                    },
                    NavigateDirection_PreviousSibling => index
                        .checked_sub(1)
                        .and_then(|previous| tabs.get(previous))
                        .map(|tab| child_fragment(&state, tab.id))
                        .transpose(),
                    // The close button is the tab's only child.
                    NavigateDirection_FirstChild | NavigateDirection_LastChild => {
                        close_fragment(&state, self.id).map(Some)
                    }
                    _ => Ok(None),
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            // Stable per tab: UiaAppendRuntimeId prefixes the host HWND's
            // runtime ID, followed by the immutable 64-bit TabId halves.
            let value = self.live().and_then(|_| {
                let raw = self.id.get();
                let values = [
                    UiaAppendRuntimeId as i32,
                    (raw & 0xffff_ffff) as u32 as i32,
                    (raw >> 32) as u32 as i32,
                ];
                build_safearray(VT_I4, &values, |value| ptr::from_ref(value).cast())
            });
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, tabs)| state.tab_rect(&tabs, self.id));
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            // Tab focus follows selection in this strip: select, then give the
            // strip keyboard focus.
            let outcome = self.select_now().and_then(|()| {
                let (state, _) = self.live()?;
                set_new_tab_focused(false);
                unsafe { SetFocus(Some(state.hwnd)) }.map(|_| ())
            });
            match outcome {
                Ok(()) => S_OK,
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, _)| root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl ISelectionItemProvider_Impl for TabProvider_Impl {
        fn Select(&self) -> Result<()> {
            self.select_now()
        }

        fn AddToSelection(&self) -> Result<()> {
            // Single selection: adding is only valid for the selected tab.
            let (_, tabs) = self.live()?;
            if tabs.iter().any(|tab| tab.id == self.id && tab.selected) {
                Ok(())
            } else {
                Err(INVALID_OPERATION.into())
            }
        }

        fn RemoveFromSelection(&self) -> Result<()> {
            // Selection is required, so the selected tab cannot be removed;
            // removing an unselected tab is a no-op.
            let (_, tabs) = self.live()?;
            if tabs.iter().any(|tab| tab.id == self.id && tab.selected) {
                Err(INVALID_OPERATION.into())
            } else {
                Ok(())
            }
        }

        fn IsSelected(&self) -> Result<BOOL> {
            let (_, tabs) = self.live()?;
            Ok(tabs
                .iter()
                .any(|tab| tab.id == self.id && tab.selected)
                .into())
        }

        fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
            let (state, _) = self.live()?;
            root_simple(&state)
        }
    }

    /// A tab's close button: a `Button` child of the `TabItem` with the
    /// `Invoke` pattern, so a UIA client can close any tab without keys.
    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        IInvokeProvider,
        Agile = false
    )]
    struct CloseButtonProvider {
        state: Weak<ProviderState>,
        id: TabId,
    }

    impl CloseButtonProvider_Impl {
        /// Live while its tab is open, like `TabProvider`.
        fn live(&self) -> Result<(Rc<ProviderState>, Vec<TabSnapshot>)> {
            let state = self
                .state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            let tabs = state.tabs()?;
            if tabs.iter().any(|tab| tab.id == self.id) {
                Ok((state, tabs))
            } else {
                Err(ELEMENT_NOT_AVAILABLE.into())
            }
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for CloseButtonProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, _)| {
                if pattern == UIA_InvokePatternId {
                    let provider: IInvokeProvider = CloseButtonProvider {
                        state: Rc::downgrade(&state),
                        id: self.id,
                    }
                    .into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().map(|(state, tabs)| {
                if property == UIA_NamePropertyId {
                    VARIANT::from(CLOSE_BUTTON_NAME)
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_ButtonControlTypeId.0)
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_IsOffscreenPropertyId {
                    // Hidden when its tab is too narrow for a 44-DIP button.
                    let hidden = state
                        .close_rect(&tabs, self.id)
                        .is_ok_and(|rect| rect.width <= 0.0);
                    VARIANT::from(hidden)
                } else if property == UIA_IsKeyboardFocusablePropertyId
                    || property == UIA_HasKeyboardFocusPropertyId
                {
                    // Like the WinUI close button: pointer and UIA only; the
                    // keyboard closes with Ctrl+W.
                    VARIANT::from(false)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self.live().map(|_| None::<IUnknown>);
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for CloseButtonProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, _)| {
                if direction == NavigateDirection_Parent {
                    child_fragment(&state, self.id).map(Some)
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().and_then(|_| {
                let raw = self.id.get();
                let values = [
                    UiaAppendRuntimeId as i32,
                    (raw & 0xffff_ffff) as u32 as i32,
                    (raw >> 32) as u32 as i32,
                    CLOSE_BUTTON_PART,
                ];
                build_safearray(VT_I4, &values, |value| ptr::from_ref(value).cast())
            });
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, tabs)| state.close_rect(&tabs, self.id));
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            // Not keyboard focusable.
            match self.live() {
                Ok(_) => INVALID_OPERATION,
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, _)| root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IInvokeProvider_Impl for CloseButtonProvider_Impl {
        fn Invoke(&self) -> Result<()> {
            let (state, _) = self.live()?;
            let close = state
                .close
                .upgrade()
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            // No provider borrow is held; the close itself is posted.
            if close(self.id) {
                Ok(())
            } else {
                Err(INVALID_OPERATION.into())
            }
        }
    }

    /// The "Open file in new tab" button after the last tab (D-4, UI-56):
    /// a `Button` child of the tab control with `Invoke` (the same command
    /// as Ctrl+T) and keyboard focus inside the strip (Tab from the tabs).
    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        IInvokeProvider,
        Agile = false
    )]
    struct NewTabProvider {
        state: Weak<ProviderState>,
    }

    impl NewTabProvider_Impl {
        fn live(&self) -> Result<(Rc<ProviderState>, Vec<TabSnapshot>)> {
            let state = self
                .state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            let tabs = state.tabs()?;
            Ok((state, tabs))
        }

        fn visible(state: &ProviderState, tabs: &[TabSnapshot]) -> bool {
            state
                .new_tab_rect(tabs.len())
                .is_ok_and(|rect| rect.width > 0.0)
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for NewTabProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, _)| {
                if pattern == UIA_InvokePatternId {
                    let provider: IInvokeProvider = new_tab_object(&state).into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().map(|(state, tabs)| {
                let visible = NewTabProvider_Impl::visible(&state, &tabs);
                if property == UIA_NamePropertyId {
                    VARIANT::from(NEW_TAB_BUTTON_NAME)
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_ButtonControlTypeId.0)
                } else if property == UIA_AutomationIdPropertyId {
                    VARIANT::from(NEW_TAB_AUTOMATION_ID)
                } else if property == UIA_AcceleratorKeyPropertyId {
                    VARIANT::from("Ctrl+T")
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_IsOffscreenPropertyId {
                    VARIANT::from(!visible)
                } else if property == UIA_IsKeyboardFocusablePropertyId {
                    VARIANT::from(visible)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    VARIANT::from(state.new_tab_has_focus())
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self.live().map(|_| None::<IUnknown>);
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for NewTabProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|(state, tabs)| match direction {
                NavigateDirection_Parent => root_fragment(&state).map(Some),
                NavigateDirection_PreviousSibling => tabs
                    .last()
                    .map(|tab| child_fragment(&state, tab.id))
                    .transpose(),
                _ => Ok(None),
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().and_then(|_| {
                let values = [UiaAppendRuntimeId as i32, -1, -1, NEW_TAB_PART];
                build_safearray(VT_I4, &values, |value| ptr::from_ref(value).cast())
            });
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, tabs)| state.new_tab_rect(tabs.len()));
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            let outcome = self.live().and_then(|(state, tabs)| {
                if !NewTabProvider_Impl::visible(&state, &tabs) {
                    return Err(INVALID_OPERATION.into());
                }
                let changed = set_new_tab_focused(true);
                if unsafe { GetFocus() } == state.hwnd {
                    if changed {
                        let _ = unsafe {
                            windows::Win32::Graphics::Gdi::InvalidateRect(
                                Some(state.hwnd),
                                None,
                                false,
                            )
                        };
                    }
                    Ok(())
                } else {
                    unsafe { SetFocus(Some(state.hwnd)) }.map(|_| ())
                }
            });
            match outcome {
                Ok(()) => S_OK,
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|(state, _)| root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IInvokeProvider_Impl for NewTabProvider_Impl {
        fn Invoke(&self) -> Result<()> {
            let (state, _) = self.live()?;
            let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(state.hwnd) }?;
            // Posted: the file picker is modal and must not start inside a
            // UIA call. The shell runs it as for Ctrl+T.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(parent),
                    windows::Win32::UI::WindowsAndMessaging::WM_COMMAND,
                    WPARAM(NEW_TAB_COMMAND_ID),
                    LPARAM(0),
                )
            }
        }
    }

    /// The side-by-side divider (`window/split.rs`): a UIA `Thumb` with its
    /// name, its help text and the split as a read-only value. The divider is
    /// a plain child window; annotating it through `IAccPropServices` did not
    /// reach UI Automation reliably (CI showed the default pane type and
    /// client role on both Windows targets), so it serves its own provider,
    /// hosted by its window for the bounds, focus and window handle.
    #[derive(Clone)]
    pub struct DividerAccessibility {
        state: Rc<DividerState>,
    }

    struct DividerState {
        hwnd: HWND,
        name: &'static str,
        help: &'static str,
        value: RefCell<String>,
        connected: Cell<bool>,
    }

    impl DividerAccessibility {
        pub fn new(hwnd: HWND, name: &'static str, help: &'static str, value: String) -> Self {
            Self {
                state: Rc::new(DividerState {
                    hwnd,
                    name,
                    help,
                    value: RefCell::new(value),
                    connected: Cell::new(true),
                }),
            }
        }

        /// The split as text, for example "50% left".
        pub fn set_value(&self, value: String) {
            *self.state.value.borrow_mut() = value;
        }

        /// # Safety
        /// Call only from the divider's `WM_GETOBJECT` handler with the
        /// message's own `wparam` and `lparam`.
        pub unsafe fn return_provider(&self, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if !self.state.connected.get() {
                return LRESULT(0);
            }
            let provider: IRawElementProviderSimpleAbi = DividerProvider {
                state: Rc::downgrade(&self.state),
            }
            .into();
            let Ok(provider) = provider.cast::<IRawElementProviderSimple>() else {
                return LRESULT(0);
            };
            unsafe { UiaReturnRawElementProvider(self.state.hwnd, wparam, lparam, &provider) }
        }

        /// Stop serving and release UIA's references, before the divider
        /// window is destroyed.
        pub fn disconnect(&self) {
            self.state.connected.set(false);
            let _ = unsafe {
                UiaReturnRawElementProvider(
                    self.state.hwnd,
                    WPARAM(0),
                    LPARAM(0),
                    None::<&IRawElementProviderSimple>,
                )
            };
        }
    }

    #[implement(IRawElementProviderSimpleAbi, IValueProvider, Agile = false)]
    struct DividerProvider {
        state: Weak<DividerState>,
    }

    impl DividerProvider_Impl {
        fn live(&self) -> Result<Rc<DividerState>> {
            self.state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for DividerProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                if pattern == UIA_ValuePatternId {
                    let provider: IValueProvider = DividerProvider {
                        state: Rc::downgrade(&state),
                    }
                    .into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            // Anything else (bounds, enabled, the window handle) comes from
            // the host window's own provider.
            let value = self.live().map(|state| {
                if property == UIA_NamePropertyId {
                    VARIANT::from(state.name)
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_ThumbControlTypeId.0)
                } else if property == UIA_HelpTextPropertyId {
                    VARIANT::from(state.help)
                } else if property == UIA_IsKeyboardFocusablePropertyId {
                    // A Tab stop (WS_TABSTOP); UIA does not take that from
                    // the host window once the control type is a thumb.
                    VARIANT::from(true)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    // SAFETY: reads this thread's focus window.
                    VARIANT::from(unsafe { GetFocus() } == state.hwnd)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|state| unsafe { UiaHostProviderFromHwnd(state.hwnd) }.map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IValueProvider_Impl for DividerProvider_Impl {
        fn SetValue(&self, _value: &PCWSTR) -> Result<()> {
            // The keys and the pointer resize the documents.
            self.live()?;
            Err(INVALID_OPERATION.into())
        }

        fn Value(&self) -> Result<BSTR> {
            let state = self.live()?;
            let value = state.value.borrow();
            Ok(BSTR::from(value.as_str()))
        }

        fn IsReadOnly(&self) -> Result<BOOL> {
            self.live()?;
            Ok(true.into())
        }
    }

    /// A header toggle (UI revamp D-5, UI-57): an owner-drawn push button
    /// ("Favorite document", "Side by side") that UI Automation sees as a
    /// `Button` with the `Toggle` pattern. The button window hosts it: the
    /// bounds, enabled state, automation id and focus come from the host
    /// window's own provider. `Toggle` posts the button's click to its
    /// parent, so it runs the same command as the menu item and the key.
    #[derive(Clone)]
    pub struct ToggleButtonAccessibility {
        state: Rc<ToggleButtonState>,
    }

    struct ToggleButtonState {
        hwnd: HWND,
        name: &'static str,
        on: Cell<bool>,
        connected: Cell<bool>,
    }

    impl ToggleButtonAccessibility {
        pub fn new(hwnd: HWND, name: &'static str) -> Self {
            Self {
                state: Rc::new(ToggleButtonState {
                    hwnd,
                    name,
                    on: Cell::new(false),
                    connected: Cell::new(true),
                }),
            }
        }

        #[must_use]
        pub fn is_on(&self) -> bool {
            self.state.on.get()
        }

        /// The toggle state follows the command's state (the menu check).
        /// Returns whether it changed; UIA clients hear the change.
        pub fn set_on(&self, on: bool) -> bool {
            if self.state.on.replace(on) == on {
                return false;
            }
            if self.state.connected.get() && unsafe { UiaClientsAreListening() }.as_bool() {
                let provider: IRawElementProviderSimpleAbi = ToggleButtonProvider {
                    state: Rc::downgrade(&self.state),
                }
                .into();
                if let Ok(provider) = provider.cast::<IRawElementProviderSimple>() {
                    let (old, new) = if on {
                        (ToggleState_Off, ToggleState_On)
                    } else {
                        (ToggleState_On, ToggleState_Off)
                    };
                    let _ = unsafe {
                        UiaRaiseAutomationPropertyChangedEvent(
                            &provider,
                            UIA_ToggleToggleStatePropertyId,
                            &VARIANT::from(old.0),
                            &VARIANT::from(new.0),
                        )
                    };
                }
            }
            true
        }

        /// # Safety
        /// Call only from the button's `WM_GETOBJECT` handler with the
        /// message's own `wparam` and `lparam`.
        pub unsafe fn return_provider(&self, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if !self.state.connected.get() {
                return LRESULT(0);
            }
            let provider: IRawElementProviderSimpleAbi = ToggleButtonProvider {
                state: Rc::downgrade(&self.state),
            }
            .into();
            let Ok(provider) = provider.cast::<IRawElementProviderSimple>() else {
                return LRESULT(0);
            };
            unsafe { UiaReturnRawElementProvider(self.state.hwnd, wparam, lparam, &provider) }
        }

        /// Stop serving and release UIA's references, before the button
        /// window is destroyed.
        pub fn disconnect(&self) {
            self.state.connected.set(false);
            let _ = unsafe {
                UiaReturnRawElementProvider(
                    self.state.hwnd,
                    WPARAM(0),
                    LPARAM(0),
                    None::<&IRawElementProviderSimple>,
                )
            };
        }
    }

    #[implement(IRawElementProviderSimpleAbi, IToggleProvider, Agile = false)]
    struct ToggleButtonProvider {
        state: Weak<ToggleButtonState>,
    }

    impl ToggleButtonProvider_Impl {
        fn live(&self) -> Result<Rc<ToggleButtonState>> {
            self.state
                .upgrade()
                .filter(|state| state.connected.get())
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for ToggleButtonProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                if pattern == UIA_TogglePatternId {
                    let provider: IToggleProvider = ToggleButtonProvider {
                        state: Rc::downgrade(&state),
                    }
                    .into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().map(|state| {
                if property == UIA_NamePropertyId {
                    VARIANT::from(state.name)
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_ButtonControlTypeId.0)
                } else if property == UIA_IsKeyboardFocusablePropertyId {
                    // A Tab stop (WS_TABSTOP) while shown and enabled.
                    let usable = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(state.hwnd)
                            .as_bool()
                            && windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(
                                state.hwnd,
                            )
                            .as_bool()
                    };
                    VARIANT::from(usable)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    // SAFETY: reads this thread's focus window.
                    VARIANT::from(unsafe { GetFocus() } == state.hwnd)
                } else if property == UIA_ToggleToggleStatePropertyId {
                    VARIANT::from(toggle_state(state.on.get()).0)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|state| unsafe { UiaHostProviderFromHwnd(state.hwnd) }.map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    fn toggle_state(on: bool) -> ToggleState {
        if on { ToggleState_On } else { ToggleState_Off }
    }

    impl IToggleProvider_Impl for ToggleButtonProvider_Impl {
        fn Toggle(&self) -> Result<()> {
            let state = self.live()?;
            let parent = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(state.hwnd) }?;
            let id = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(state.hwnd) };
            let id = usize::try_from(id).map_err(|_| Error::from(E_FAIL))?;
            // Posted: the command runs from the message loop, as a click
            // (`BN_CLICKED` is notification code 0).
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(parent),
                    windows::Win32::UI::WindowsAndMessaging::WM_COMMAND,
                    WPARAM(id & 0xffff),
                    LPARAM(state.hwnd.0 as isize),
                )
            }
        }

        fn ToggleState(&self) -> Result<ToggleState> {
            Ok(toggle_state(self.live()?.on.get()))
        }
    }

    /// The command bar's menu strip (`window/menu_strip.rs`, spec 5.4): a
    /// UIA `MenuBar` named "Application" with one `MenuItem` per top-level
    /// menu ("File", "View", "Settings", "Help"), each with its access key,
    /// the `ExpandCollapse` pattern and `Invoke`. The strip is one child
    /// window; this fragment root is hosted by it (bounds of the root, focus
    /// and the window handle come from the host window's own provider). The
    /// popups stay system menus, so their items are UIA MenuItems already.
    ///
    /// Expand, Collapse, Invoke and SetFocus post a message to the strip:
    /// a popup menu runs a modal loop, which must not start inside a UIA
    /// call.
    #[derive(Clone)]
    pub struct MenuStripAccessibility {
        state: Rc<StripState>,
    }

    /// The messages the strip window handles for UIA requests; `wparam` is
    /// the item index.
    #[derive(Clone, Copy)]
    pub struct StripMessages {
        pub expand: u32,
        pub collapse: u32,
        pub focus: u32,
    }

    /// The name of the menu bar element.
    pub const MENU_STRIP_NAME: &str = "Application";

    struct StripState {
        hwnd: HWND,
        names: [&'static str; 4],
        access_keys: [&'static str; 4],
        messages: StripMessages,
        /// (left, width) of each item in client pixels.
        slots: Cell<[(i32, i32); 4]>,
        open: Cell<Option<usize>>,
        focus: Cell<usize>,
        connected: Cell<bool>,
    }

    impl StripState {
        fn has_focus(&self) -> bool {
            use windows::Win32::UI::WindowsAndMessaging::{
                GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId,
            };
            let thread = unsafe { GetWindowThreadProcessId(self.hwnd, None) };
            if thread == 0 {
                return false;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() {
                return info.hwndFocus == self.hwnd;
            }
            unsafe { GetFocus() == self.hwnd }
        }

        fn item_rect(&self, index: usize) -> Result<UiaRect> {
            let (left, width) = *self
                .slots
                .get()
                .get(index)
                .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))?;
            let mut host = RECT::default();
            unsafe { GetWindowRect(self.hwnd, &mut host) }?;
            Ok(UiaRect {
                left: f64::from(host.left + left),
                top: f64::from(host.top),
                width: f64::from(width.max(0)),
                height: f64::from((host.bottom - host.top).max(0)),
            })
        }

        fn post(&self, message: u32, index: usize) -> Result<()> {
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            unsafe { PostMessageW(Some(self.hwnd), message, WPARAM(index), LPARAM(0)) }
        }
    }

    impl MenuStripAccessibility {
        pub fn new(
            hwnd: HWND,
            names: [&'static str; 4],
            access_keys: [&'static str; 4],
            messages: StripMessages,
        ) -> Self {
            Self {
                state: Rc::new(StripState {
                    hwnd,
                    names,
                    access_keys,
                    messages,
                    slots: Cell::new([(0, 0); 4]),
                    open: Cell::new(None),
                    focus: Cell::new(0),
                    connected: Cell::new(true),
                }),
            }
        }

        /// The items' (left, width) in the strip's client pixels.
        pub fn set_slots(&self, slots: [(i32, i32); 4]) {
            self.state.slots.set(slots);
        }

        /// The item whose popup is open, if any: clients hear the
        /// expand-collapse state change.
        pub fn set_open(&self, open: Option<usize>) {
            let previous = self.state.open.replace(open);
            if previous == open
                || !self.state.connected.get()
                || !unsafe { UiaClientsAreListening() }.as_bool()
            {
                return;
            }
            for (index, expanded) in [(previous, false), (open, true)] {
                let Some(index) = index else {
                    continue;
                };
                let Ok(provider) = strip_item_simple(&self.state, index) else {
                    continue;
                };
                let state = |expanded: bool| {
                    VARIANT::from(if expanded {
                        ExpandCollapseState_Expanded.0
                    } else {
                        ExpandCollapseState_Collapsed.0
                    })
                };
                let _ = unsafe {
                    UiaRaiseAutomationPropertyChangedEvent(
                        &provider,
                        UIA_ExpandCollapseExpandCollapseStatePropertyId,
                        &state(!expanded),
                        &state(expanded),
                    )
                };
            }
        }

        /// The item that holds keyboard focus while the strip has it;
        /// clients hear a focus change when the strip is focused.
        pub fn set_focus(&self, index: usize) {
            self.state.focus.set(index);
            self.notify_focused();
        }

        /// The strip gained keyboard focus: focus belongs to its current
        /// item.
        pub fn notify_focused(&self) {
            if !self.state.connected.get()
                || !self.state.has_focus()
                || !unsafe { UiaClientsAreListening() }.as_bool()
            {
                return;
            }
            let Ok(provider) = strip_item_simple(&self.state, self.state.focus.get()) else {
                return;
            };
            let _ =
                unsafe { UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId) };
        }

        /// # Safety
        /// Call only from the strip's `WM_GETOBJECT` handler with the
        /// message's own `wparam` and `lparam`.
        pub unsafe fn return_provider(&self, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if !self.state.connected.get() {
                return LRESULT(0);
            }
            let provider: IRawElementProviderSimpleAbi = StripRootProvider {
                state: Rc::downgrade(&self.state),
            }
            .into();
            let Ok(provider) = provider.cast::<IRawElementProviderSimple>() else {
                return LRESULT(0);
            };
            unsafe { UiaReturnRawElementProvider(self.state.hwnd, wparam, lparam, &provider) }
        }

        /// Stop serving and release UIA's references, before the strip
        /// window is destroyed.
        pub fn disconnect(&self) {
            self.state.connected.set(false);
            let _ = unsafe {
                UiaReturnRawElementProvider(
                    self.state.hwnd,
                    WPARAM(0),
                    LPARAM(0),
                    None::<&IRawElementProviderSimple>,
                )
            };
        }
    }

    fn strip_live(state: &Weak<StripState>) -> Result<Rc<StripState>> {
        state
            .upgrade()
            .filter(|state| state.connected.get())
            .ok_or_else(|| Error::from(ELEMENT_NOT_AVAILABLE))
    }

    fn strip_root_fragment(state: &Rc<StripState>) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = StripRootProvider {
            state: Rc::downgrade(state),
        }
        .into();
        provider.cast()
    }

    fn strip_root_fragment_root(state: &Rc<StripState>) -> Result<IRawElementProviderFragmentRoot> {
        let provider: IRawElementProviderFragmentRootAbi = StripRootProvider {
            state: Rc::downgrade(state),
        }
        .into();
        provider.cast()
    }

    fn strip_item_object(state: &Rc<StripState>, index: usize) -> StripItemProvider {
        StripItemProvider {
            state: Rc::downgrade(state),
            index,
        }
    }

    fn strip_item_fragment(
        state: &Rc<StripState>,
        index: usize,
    ) -> Result<IRawElementProviderFragment> {
        let provider: IRawElementProviderFragmentAbi = strip_item_object(state, index).into();
        provider.cast()
    }

    fn strip_item_simple(
        state: &Rc<StripState>,
        index: usize,
    ) -> Result<IRawElementProviderSimple> {
        let provider: IRawElementProviderSimpleAbi = strip_item_object(state, index).into();
        provider.cast()
    }

    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        IRawElementProviderFragmentRootAbi,
        Agile = false
    )]
    struct StripRootProvider {
        state: Weak<StripState>,
    }

    impl IRawElementProviderSimpleAbi_Impl for StripRootProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            _pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = strip_live(&self.state).map(|_| None::<IUnknown>);
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = strip_live(&self.state).map(|_| {
                if property == UIA_NamePropertyId {
                    VARIANT::from(MENU_STRIP_NAME)
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_MenuBarControlTypeId.0)
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_IsKeyboardFocusablePropertyId
                    || property == UIA_HasKeyboardFocusPropertyId
                {
                    // Focus belongs to the current item.
                    VARIANT::from(false)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = strip_live(&self.state)
                .and_then(|state| unsafe { UiaHostProviderFromHwnd(state.hwnd) }.map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for StripRootProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = strip_live(&self.state).and_then(|state| {
                let target = match direction {
                    NavigateDirection_FirstChild => Some(0),
                    NavigateDirection_LastChild => Some(state.names.len() - 1),
                    // The HWND host provider supplies parent and siblings.
                    _ => None,
                };
                target
                    .map(|index| strip_item_fragment(&state, index))
                    .transpose()
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = strip_live(&self.state).map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            let value = strip_live(&self.state).map(|_| UiaRect::default());
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = strip_live(&self.state).map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            let outcome = strip_live(&self.state)
                .and_then(|state| state.post(state.messages.focus, state.focus.get()));
            match outcome {
                Ok(()) => S_OK,
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = strip_live(&self.state)
                .and_then(|state| strip_root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentRootAbi_Impl for StripRootProvider_Impl {
        unsafe fn ElementProviderFromPoint(
            &self,
            x: f64,
            y: f64,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = strip_live(&self.state).and_then(|state| {
                for index in 0..state.names.len() {
                    let r = state.item_rect(index)?;
                    if x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height {
                        return strip_item_fragment(&state, index).map(Some);
                    }
                }
                strip_root_fragment(&state).map(Some)
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetFocus(&self, result: *mut *mut c_void) -> HRESULT {
            let value = strip_live(&self.state).and_then(|state| {
                if state.has_focus() {
                    strip_item_fragment(&state, state.focus.get()).map(Some)
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }
    }

    #[implement(
        IRawElementProviderSimpleAbi,
        IRawElementProviderFragmentAbi,
        IExpandCollapseProvider,
        IInvokeProvider,
        Agile = false
    )]
    struct StripItemProvider {
        state: Weak<StripState>,
        index: usize,
    }

    impl StripItemProvider_Impl {
        fn live(&self) -> Result<Rc<StripState>> {
            let state = strip_live(&self.state)?;
            if self.index < state.names.len() {
                Ok(state)
            } else {
                Err(ELEMENT_NOT_AVAILABLE.into())
            }
        }
    }

    impl IRawElementProviderSimpleAbi_Impl for StripItemProvider_Impl {
        unsafe fn ProviderOptions(&self, result: *mut ProviderOptions) -> HRESULT {
            if result.is_null() {
                return E_POINTER;
            }
            unsafe { result.write(PROVIDER_OPTIONS) };
            S_OK
        }

        unsafe fn GetPatternProvider(
            &self,
            pattern: UIA_PATTERN_ID,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| {
                let object = strip_item_object(&state, self.index);
                if pattern == UIA_ExpandCollapsePatternId {
                    let provider: IExpandCollapseProvider = object.into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else if pattern == UIA_InvokePatternId {
                    let provider: IInvokeProvider = object.into();
                    Ok(Some(provider.cast::<IUnknown>()?))
                } else {
                    Ok(None)
                }
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetPropertyValue(
            &self,
            property: UIA_PROPERTY_ID,
            result: *mut VARIANT,
        ) -> HRESULT {
            let value = self.live().map(|state| {
                if property == UIA_NamePropertyId {
                    VARIANT::from(state.names[self.index])
                } else if property == UIA_ControlTypePropertyId {
                    VARIANT::from(UIA_MenuItemControlTypeId.0)
                } else if property == UIA_AccessKeyPropertyId {
                    VARIANT::from(state.access_keys[self.index])
                } else if property == UIA_IsControlElementPropertyId
                    || property == UIA_IsEnabledPropertyId
                    || property == UIA_IsKeyboardFocusablePropertyId
                {
                    VARIANT::from(true)
                } else if property == UIA_HasKeyboardFocusPropertyId {
                    VARIANT::from(state.has_focus() && state.focus.get() == self.index)
                } else {
                    VARIANT::default()
                }
            });
            unsafe { write_variant(result, value) }
        }

        unsafe fn HostRawElementProvider(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self.live().map(|_| None::<IUnknown>);
            unsafe { write_interface(result, value) }
        }
    }

    impl IRawElementProviderFragmentAbi_Impl for StripItemProvider_Impl {
        unsafe fn Navigate(
            &self,
            direction: NavigateDirection,
            result: *mut *mut c_void,
        ) -> HRESULT {
            let value = self.live().and_then(|state| match direction {
                NavigateDirection_Parent => strip_root_fragment(&state).map(Some),
                NavigateDirection_NextSibling => (self.index + 1 < state.names.len())
                    .then(|| strip_item_fragment(&state, self.index + 1))
                    .transpose(),
                NavigateDirection_PreviousSibling => self
                    .index
                    .checked_sub(1)
                    .map(|previous| strip_item_fragment(&state, previous))
                    .transpose(),
                _ => Ok(None),
            });
            unsafe { write_interface(result, value) }
        }

        unsafe fn GetRuntimeId(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().and_then(|_| {
                let values = [UiaAppendRuntimeId as i32, self.index as i32 + 1];
                build_safearray(VT_I4, &values, |value| ptr::from_ref(value).cast())
            });
            unsafe { write_safearray(result, value) }
        }

        unsafe fn BoundingRectangle(&self, result: *mut UiaRect) -> HRESULT {
            let value = self.live().and_then(|state| state.item_rect(self.index));
            unsafe { write_rect(result, value) }
        }

        unsafe fn GetEmbeddedFragmentRoots(&self, result: *mut *mut SAFEARRAY) -> HRESULT {
            let value = self.live().map(|_| ptr::null_mut());
            unsafe { write_safearray(result, value) }
        }

        unsafe fn SetFocus(&self) -> HRESULT {
            let outcome = self
                .live()
                .and_then(|state| state.post(state.messages.focus, self.index));
            match outcome {
                Ok(()) => S_OK,
                Err(error) => error.code(),
            }
        }

        unsafe fn FragmentRoot(&self, result: *mut *mut c_void) -> HRESULT {
            let value = self
                .live()
                .and_then(|state| strip_root_fragment_root(&state).map(Some));
            unsafe { write_interface(result, value) }
        }
    }

    impl IExpandCollapseProvider_Impl for StripItemProvider_Impl {
        fn Expand(&self) -> Result<()> {
            let state = self.live()?;
            state.post(state.messages.expand, self.index)
        }

        fn Collapse(&self) -> Result<()> {
            let state = self.live()?;
            if state.open.get() == Some(self.index) {
                state.post(state.messages.collapse, self.index)
            } else {
                Ok(())
            }
        }

        fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
            let state = self.live()?;
            Ok(if state.open.get() == Some(self.index) {
                ExpandCollapseState_Expanded
            } else {
                ExpandCollapseState_Collapsed
            })
        }
    }

    impl IInvokeProvider_Impl for StripItemProvider_Impl {
        fn Invoke(&self) -> Result<()> {
            let state = self.live()?;
            state.post(state.messages.expand, self.index)
        }
    }
}
