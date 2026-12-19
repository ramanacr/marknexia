//! The application icon of the shell window: the taskbar button, Alt+Tab,
//! the system menu and the caption all show the brand icon.
//!
//! `build.rs` embeds `assets/marknexia.ico` as icon resource 1. The class
//! icon is the shared resource icon; the window icons (`ICON_BIG` and
//! `ICON_SMALL`) are loaded at the sizes of the window's DPI and replaced
//! on `WM_DPICHANGED`. When the resource is missing (a library test binary,
//! a non-MSVC build), the embedded brand PNGs are used instead.

use windows::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            DestroyIcon, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED,
            LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
        },
    },
};
use windows::core::PCWSTR;

use super::toolbar;

/// The resource ID of the icon `build.rs` embeds.
pub(super) const ICON_RESOURCE_ID: u16 = 1;

/// The pixel sizes of the big and the small window icon at `dpi`.
pub(super) fn sizes(dpi: u32) -> (i32, i32) {
    let dpi = dpi.max(96);
    // SAFETY: a pure metrics query.
    unsafe {
        (
            GetSystemMetricsForDpi(SM_CXICON, dpi),
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
        )
    }
}

/// The icon the window class uses, shared and never destroyed. The null
/// icon (the system default) when the resource is missing.
pub(super) fn class_icon(instance: HINSTANCE) -> HICON {
    let (big, _) = sizes(96);
    // SAFETY: LR_SHARED icons belong to the system cache.
    unsafe {
        LoadImageW(
            Some(instance),
            PCWSTR(usize::from(ICON_RESOURCE_ID) as *const u16),
            IMAGE_ICON,
            big,
            big,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
    }
    .map(|handle| HICON(handle.0))
    .unwrap_or_default()
}

/// A new icon of `size` pixels: the executable's resource, else the brand
/// PNG. The caller destroys it.
pub(super) fn load(instance: HINSTANCE, size: i32) -> Option<HICON> {
    // SAFETY: without LR_SHARED the call returns a new icon that the caller
    // owns.
    let resource = unsafe {
        LoadImageW(
            Some(instance),
            PCWSTR(usize::from(ICON_RESOURCE_ID) as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()
    .map(|handle| HICON(handle.0));
    resource.or_else(|| toolbar::brand_icon(u32::try_from(size).ok()?))
}

fn set(hwnd: HWND, kind: u32, icon: Option<HICON>) {
    let raw = icon.map_or(0, |icon| icon.0 as isize);
    // SAFETY: WM_SETICON returns the previous icon set through this
    // message, which this module created; nothing else uses it any more.
    let previous = unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(kind as usize)),
            Some(LPARAM(raw)),
        )
    };
    if previous.0 != 0 {
        let _ = unsafe { DestroyIcon(HICON(previous.0 as *mut _)) };
    }
}

/// Sets both window icons for the DPI of `hwnd`, destroying the old ones.
pub(super) fn apply(hwnd: HWND) {
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        return;
    };
    let instance = HINSTANCE(module.0);
    let (big, small) = sizes(unsafe { GetDpiForWindow(hwnd) });
    for (kind, size) in [(ICON_BIG, big), (ICON_SMALL, small)] {
        if let Some(icon) = load(instance, size) {
            set(hwnd, kind, Some(icon));
        }
    }
}

/// Clears and destroys both window icons (`WM_DESTROY`).
pub(super) fn release(hwnd: HWND) {
    set(hwnd, ICON_BIG, None);
    set(hwnd, ICON_SMALL, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_sizes_follow_the_dpi() {
        let (big, small) = sizes(96);
        assert_eq!((big, small), (32, 16));
        let (big, small) = sizes(192);
        assert_eq!((big, small), (64, 32));
        // A zero DPI is treated as 96.
        assert_eq!(sizes(0), (32, 16));
    }

    #[test]
    fn a_missing_resource_falls_back_to_the_brand_icon() {
        // The library test binary embeds no icon resource.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.expect("module");
        for size in [16, 32, 64] {
            let icon = load(HINSTANCE(module.0), size).expect("the brand fallback");
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}
