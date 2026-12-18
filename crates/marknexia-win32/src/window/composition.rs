//! The DirectComposition surface of the document tab strip (spec 5.1
//! technique 5; UI revamp phase 6c, UI-46 and UI-47).
//!
//! With `UseIntegratedFrame` on a build that can show the system backdrop
//! (`crate::frame::wants_composition`), the tab strip window is made with
//! `WS_EX_NOREDIRECTIONBITMAP` and presents through a DirectComposition
//! visual: a Direct3D 11 device with BGRA support (hardware, else WARP),
//! a premultiplied-alpha flip-sequential B8G8R8A8 swap chain from
//! `IDXGIFactory2::CreateSwapChainForComposition`, and a Direct2D device
//! context from the chrome's own `ID2D1Factory1` (`render2d`), so the
//! strip uses the same `Canvas` drawing as every other chrome item.
//!
//! The strip clears to transparent while the band shows Mica and to the
//! opaque strip colour otherwise (the phase 6b look; high contrast in
//! system colours). The surface draws in physical pixels (`SetDpi(96)`),
//! as `render2d` does: a DPI or interface-zoom change resizes the strip,
//! and the next paint resizes the swap chain.
//!
//! Device loss (`D2DERR_RECREATE_TARGET` from `EndDraw`, or
//! `DXGI_ERROR_DEVICE_REMOVED` / `DXGI_ERROR_DEVICE_RESET` from `Present`)
//! drops every device object; the next paint makes them again (hardware,
//! else WARP). While no surface exists the shell keeps the opaque band.
//!
//! With the setting off this module is never entered: no Direct3D, DXGI
//! or DirectComposition call is made.

use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, HMODULE, HWND},
        Graphics::{
            Direct2D::{
                Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
                D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, ID2D1Device,
                ID2D1DeviceContext, ID2D1SolidColorBrush,
            },
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
                D3D_FEATURE_LEVEL_9_1, D3D_FEATURE_LEVEL_9_2, D3D_FEATURE_LEVEL_9_3,
                D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device,
            },
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
                IDCompositionVisual,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
                    DXGI_SAMPLE_DESC,
                },
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT,
                DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
                DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice,
                IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
            },
        },
    },
    core::Interface,
};

use super::render2d::{self, Canvas};

/// The device-level objects: made before the strip window, so a failure
/// leaves the ordinary (redirected) strip in place.
pub(super) struct Device {
    d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    d2d: ID2D1Device,
    dcomp: IDCompositionDevice,
    /// True when the hardware device failed and WARP was used.
    pub(super) warp: bool,
}

impl Device {
    /// The hardware device, else WARP (CI runners without a GPU). `None`
    /// when Direct3D, Direct2D or DirectComposition cannot be made.
    pub(super) fn create() -> Option<Self> {
        Self::with_driver(D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|| Self::with_driver(D3D_DRIVER_TYPE_WARP))
    }

    fn with_driver(driver: D3D_DRIVER_TYPE) -> Option<Self> {
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
            D3D_FEATURE_LEVEL_9_3,
            D3D_FEATURE_LEVEL_9_2,
            D3D_FEATURE_LEVEL_9_1,
        ];
        let mut device = None;
        // SAFETY: plain device creation into a live local.
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .ok()?;
        let d3d: ID3D11Device = device?;
        let dxgi: IDXGIDevice = d3d.cast().ok()?;
        let factory = render2d::factory()?;
        // SAFETY: COM calls with live interfaces.
        let (d2d, dcomp) = unsafe {
            (
                factory.CreateDevice(&dxgi).ok()?,
                DCompositionCreateDevice::<_, IDCompositionDevice>(&dxgi).ok()?,
            )
        };
        Some(Self {
            d3d,
            dxgi,
            d2d,
            dcomp,
            warp: driver == D3D_DRIVER_TYPE_WARP,
        })
    }
}

struct Surface {
    device: Device,
    // Kept alive: the visual tree of the window.
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    swap: IDXGISwapChain1,
    context: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
    /// The swap chain's buffer is bound as the context's target.
    bound: bool,
}

impl Surface {
    fn create(hwnd: HWND, device: Device, width: u32, height: u32) -> Option<Self> {
        let (width, height) = (width.max(1), height.max(1));
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        // SAFETY: COM calls with live interfaces and live locals; the
        // window belongs to this thread.
        unsafe {
            let adapter = device.dxgi.GetAdapter().ok()?;
            let factory: IDXGIFactory2 = adapter.GetParent().ok()?;
            let swap = factory
                .CreateSwapChainForComposition(&device.d3d, &description, None)
                .ok()?;
            let context = device
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .ok()?;
            // Physical pixels, as `render2d` draws (module comment).
            context.SetDpi(96.0, 96.0);
            let black = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            };
            let brush = context.CreateSolidColorBrush(&black, None).ok()?;
            let target = device.dcomp.CreateTargetForHwnd(hwnd, true).ok()?;
            let visual = device.dcomp.CreateVisual().ok()?;
            visual.SetContent(&swap).ok()?;
            target.SetRoot(&visual).ok()?;
            device.dcomp.Commit().ok()?;
            Some(Self {
                device,
                _target: target,
                _visual: visual,
                swap,
                context,
                brush,
                size: (width, height),
                bound: false,
            })
        }
    }

    /// Resizes the buffers to `width` × `height` and binds the back buffer
    /// as the context's target.
    fn prepare(&mut self, width: u32, height: u32) -> Option<()> {
        let size = (width.max(1), height.max(1));
        if size != self.size {
            // SAFETY: the buffer is released from the context before the
            // resize, as DXGI requires.
            unsafe {
                self.context.SetTarget(None);
                self.swap
                    .ResizeBuffers(
                        0,
                        size.0,
                        size.1,
                        DXGI_FORMAT_UNKNOWN,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )
                    .ok()?;
            }
            self.size = size;
            self.bound = false;
        }
        if !self.bound {
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            // SAFETY: the back buffer and the properties are live; the
            // bitmap is held by the context until the next SetTarget.
            unsafe {
                let surface: IDXGISurface = self.swap.GetBuffer(0).ok()?;
                let bitmap = self
                    .context
                    .CreateBitmapFromDxgiSurface(&surface, Some(&properties))
                    .ok()?;
                self.context.SetTarget(&bitmap);
            }
            self.bound = true;
        }
        Some(())
    }
}

enum Slot {
    /// The strip window this surface belongs to.
    Ready(isize, Box<Surface>),
    /// The device was lost (or could not be made again): the next paint
    /// of this strip window tries again.
    Lost(isize),
}

thread_local! {
    static SURFACE: RefCell<Option<Slot>> = const { RefCell::new(None) };
}

/// Makes `hwnd` (created with `WS_EX_NOREDIRECTIONBITMAP`) the composited
/// strip with `device`. Returns false when the surface could not be made:
/// the caller then destroys `hwnd` and keeps the ordinary strip.
pub(super) fn attach(hwnd: HWND, device: Device) -> bool {
    let Some(surface) = Surface::create(hwnd, device, 1, 1) else {
        return false;
    };
    SURFACE.with(|slot| {
        *slot.borrow_mut() = Some(Slot::Ready(hwnd.0 as isize, Box::new(surface)));
    });
    true
}

/// Whether `hwnd` is the composited strip (it has no GDI surface: every
/// paint must go through [`paint`]).
pub(super) fn is_composited(hwnd: HWND) -> bool {
    SURFACE.with(|slot| {
        matches!(
            &*slot.borrow(),
            Some(Slot::Ready(window, _) | Slot::Lost(window)) if *window == hwnd.0 as isize
        )
    })
}

/// Whether the composited strip has a working surface now (the band can
/// show Mica).
pub(super) fn healthy() -> bool {
    SURFACE.with(|slot| matches!(&*slot.borrow(), Some(Slot::Ready(..))))
}

/// Whether the surface runs on WARP (no hardware device).
pub(super) fn on_warp() -> bool {
    SURFACE.with(|slot| match &*slot.borrow() {
        Some(Slot::Ready(_, surface)) => surface.device.warp,
        _ => false,
    })
}

/// The outcome of one [`paint`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Painted {
    /// Presented.
    Done,
    /// Nothing presented this time (an incomplete text format); try again.
    Incomplete,
    /// The device was lost, or a lost device could not be made again.
    /// The caller compares [`healthy`] before and after the paint and has
    /// the band mode decided again when it changed.
    Lost,
}

/// Presents one frame of the composited strip `hwnd`, `width` × `height`
/// pixels: the surface is cleared to `clear` (alpha 0 while the band shows
/// Mica) and `draw` paints the tabs. `grayscale` text for a transparent
/// clear. A lost surface is made again first.
pub(super) fn paint(
    hwnd: HWND,
    width: u32,
    height: u32,
    dpi: u32,
    clear: D2D1_COLOR_F,
    grayscale: bool,
    draw: impl FnOnce(&mut Canvas),
) -> Painted {
    let key = hwnd.0 as isize;
    // A lost surface: make the device and the surface again.
    let recovered = SURFACE.with(|slot| {
        let mut slot = slot.borrow_mut();
        match &*slot {
            Some(Slot::Lost(window)) if *window == key => {
                let surface = Device::create()
                    .and_then(|device| Surface::create(hwnd, device, width, height));
                match surface {
                    Some(surface) => {
                        *slot = Some(Slot::Ready(key, Box::new(surface)));
                        Some(true)
                    }
                    None => Some(false),
                }
            }
            Some(Slot::Ready(window, _)) if *window == key => None,
            _ => Some(false),
        }
    });
    if recovered == Some(false) {
        return Painted::Lost;
    }
    let result = SURFACE.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else {
            return Err(None);
        };
        let Some(Slot::Ready(_, surface)) = &mut *slot else {
            return Err(None);
        };
        if surface.prepare(width, height).is_none() {
            return Err(Some(D2DERR_RECREATE_TARGET));
        }
        let target = surface.context.cast().map_err(|_| None)?;
        let drawn = render2d::paint_target(&target, &surface.brush, dpi, clear, grayscale, draw)
            .map_err(Some)?;
        // SAFETY: presents the frame drawn above (vsync).
        let presented = unsafe { surface.swap.Present(1, DXGI_PRESENT(0)) };
        if presented == DXGI_ERROR_DEVICE_REMOVED || presented == DXGI_ERROR_DEVICE_RESET {
            return Err(Some(presented));
        }
        Ok(drawn)
    });
    match result {
        Ok(true) => Painted::Done,
        Ok(false) | Err(None) => Painted::Incomplete,
        Err(Some(_)) => {
            // Every device object goes; the next paint makes them again.
            SURFACE.with(|slot| *slot.borrow_mut() = Some(Slot::Lost(key)));
            Painted::Lost
        }
    }
}

/// Drops the surface of the strip `hwnd` (`WM_DESTROY`).
pub(super) fn forget(hwnd: HWND) {
    let surface = SURFACE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let owned = matches!(
            &*slot,
            Some(Slot::Ready(window, _) | Slot::Lost(window)) if *window == hwnd.0 as isize
        );
        if owned { slot.take() } else { None }
    });
    drop(surface);
}
