//! What a presentation call draws to. A game can present several windows in one
//! loop, but only the one with the largest buffers may spend the frame budget.
//! Visibility says nothing about that: a hidden window still presents frames.

use super::{
    D3d9PresentParameters, GetSwapChain9, VTABLE_D3D9_GET_SWAP_CHAIN,
    VTABLE_D3D9_SWAP_CHAIN_PARAMETERS, method, release,
};
use std::{ffi::c_void, mem::transmute, ptr::null_mut};
use windows::{Win32::Graphics::Dxgi::IDXGISwapChain, core::Interface};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::WindowFromDC,
    UI::WindowsAndMessaging::{GetClientRect, IsWindow},
};

/// The arguments of one call. Nothing is read before the call gets its own
/// pacing decision, and nothing is kept after it returns.
#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    /// Direct3D 8 and DirectDraw have one primary surface.
    Only,
    Dxgi(Option<&'a IDXGISwapChain>),
    /// A device presents its first swap chain, optionally to another window.
    Device9(*mut c_void, *const c_void, HWND),
    Chain9(*mut c_void, *const c_void, HWND),
    OpenGl(*mut c_void),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Surface {
    window: HWND,
    object: *mut c_void,
    pub(super) pixels: u64,
}

// SAFETY: Both pointers are identities that are compared and never followed.
unsafe impl Send for Surface {}

impl Surface {
    pub(super) fn new(window: HWND, object: *mut c_void, width: u32, height: u32) -> Self {
        Self {
            window,
            object,
            pixels: u64::from(width) * u64::from(height),
        }
    }

    /// A window keeps its identity when a game replaces its swap chain or takes
    /// a new device context for each frame.
    pub(super) fn id(&self) -> usize {
        if self.window.is_null() {
            self.object as usize
        } else {
            self.window as usize
        }
    }

    pub(super) fn destroyed(&self) -> bool {
        // SAFETY: Windows accepts any value here and only looks it up.
        !self.window.is_null() && unsafe { IsWindow(self.window) } == 0
    }
}

fn size(rect: &RECT) -> Option<(u32, u32)> {
    let width = u32::try_from(rect.right.checked_sub(rect.left)?).ok()?;
    let height = u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

fn dxgi(chain: &IDXGISwapChain) -> Surface {
    // SAFETY: Present lends this live chain for the duration of the call.
    let desc = unsafe { chain.GetDesc() }.unwrap_or_default();
    Surface::new(
        desc.OutputWindow.0,
        chain.as_raw(),
        desc.BufferDesc.Width,
        desc.BufferDesc.Height,
    )
}

/// The caller lends a live IDirect3DSwapChain9 and the arguments of Present.
unsafe fn chain9(
    chain: *mut c_void,
    owner: *mut c_void,
    source: *const c_void,
    window: HWND,
) -> Surface {
    type GetParameters = unsafe extern "system" fn(*mut c_void, *mut D3d9PresentParameters) -> i32;
    let mut parameters = super::d3d9_parameters(null_mut());
    // SAFETY: The slot and layout come from d3d9.h. The output is a local.
    let known = unsafe {
        let get: GetParameters = transmute(method(chain, VTABLE_D3D9_SWAP_CHAIN_PARAMETERS));
        get(chain, &mut parameters) >= 0
    };
    let (own, buffer) = if known {
        (
            parameters.device_window,
            (parameters.back_buffer_width, parameters.back_buffer_height),
        )
    } else {
        (null_mut(), (0, 0))
    };
    // One device can show a part of its back buffer in each of its windows.
    // SAFETY: Present receives null or a pointer to a RECT.
    let (width, height) = unsafe { source.cast::<RECT>().as_ref() }
        .and_then(size)
        .unwrap_or(buffer);
    Surface::new(
        if window.is_null() { own } else { window },
        owner,
        width,
        height,
    )
}

/// The caller lends a live IDirect3DDevice9 and the arguments of Present.
unsafe fn device9(device: *mut c_void, source: *const c_void, window: HWND) -> Surface {
    let mut chain = null_mut();
    // SAFETY: GetSwapChain returns one owned reference, released below.
    unsafe {
        let get: GetSwapChain9 = transmute(method(device, VTABLE_D3D9_GET_SWAP_CHAIN));
        if get(device, 0, &mut chain) < 0 || chain.is_null() {
            return Surface::new(window, device, 0, 0);
        }
        let surface = chain9(chain, device, source, window);
        release(chain);
        surface
    }
}

fn opengl(dc: *mut c_void) -> Surface {
    let mut client = RECT::default();
    // SAFETY: SwapBuffers supplies the context. Windows validates both handles
    // and writes only to this local rectangle.
    let window = unsafe {
        let window = WindowFromDC(dc);
        GetClientRect(window, &mut client);
        window
    };
    let (width, height) = size(&client).unwrap_or_default();
    Surface::new(window, dc, width, height)
}

impl Target<'_> {
    /// # Safety
    /// Call this inside the presentation call that supplied the arguments.
    pub(super) unsafe fn surface(self) -> Option<Surface> {
        match self {
            Self::Only | Self::Dxgi(None) => None,
            Self::Dxgi(Some(chain)) => Some(dxgi(chain)),
            // SAFETY: The caller of Present lends its live object and arguments.
            Self::Device9(device, source, window) => {
                Some(unsafe { device9(device, source, window) })
            }
            // SAFETY: The same contract for an additional swap chain.
            Self::Chain9(chain, source, window) => {
                Some(unsafe { chain9(chain, chain, source, window) })
            }
            Self::OpenGl(dc) => Some(opengl(dc)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null;
    use windows_sys::Win32::{
        Graphics::Gdi::{GetDC, ReleaseDC},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWMINNOACTIVE, ShowWindow, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        },
    };

    fn window() -> HWND {
        // SAFETY: A private hidden window outside the desktop.
        unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                -4000,
                -4000,
                320,
                200,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        }
    }

    #[test]
    fn a_window_outlives_its_swap_chains_and_device_contexts() {
        let (first, second) = (8 as HWND, 12 as HWND);
        let a = Surface::new(first, 16 as *mut c_void, 640, 360);
        let replaced = Surface::new(first, 24 as *mut c_void, 320, 200);
        assert_eq!(a.id(), replaced.id());
        assert_ne!(
            a.id(),
            Surface::new(second, 16 as *mut c_void, 640, 360).id()
        );
        assert_eq!(a.pixels, 640 * 360);
        // Composition has no window, so the chain itself is the identity.
        let composed = Surface::new(null_mut(), 16 as *mut c_void, 0, 0);
        assert_eq!(composed.id(), 16);
        assert!(!composed.destroyed());
    }

    #[test]
    fn hidden_and_minimized_windows_keep_their_identity() {
        let window = window();
        assert!(!window.is_null());
        // SAFETY: The window and its contexts belong to this test.
        unsafe {
            let first = GetDC(window);
            let second = GetDC(window);
            let hidden = opengl(first);
            assert_eq!(hidden.pixels, 320 * 200);
            assert_eq!(hidden.id(), opengl(second).id());
            ShowWindow(window, SW_SHOWMINNOACTIVE);
            let minimized = opengl(first);
            assert_eq!(minimized.id(), hidden.id());
            ReleaseDC(window, first);
            ReleaseDC(window, second);
            assert!(!hidden.destroyed());
            DestroyWindow(window);
            assert!(hidden.destroyed());
        }
    }

    #[test]
    fn empty_and_inverted_rectangles_have_no_size() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        assert_eq!(size(&rect(10, 20, 650, 380)), Some((640, 360)));
        assert_eq!(size(&rect(0, 0, 0, 0)), None);
        assert_eq!(size(&rect(10, 10, 5, 20)), None);
        assert_eq!(size(&rect(i32::MIN, 0, i32::MAX, 1)), None);
    }
}
