//! Private DXGI surfaces for initialization. None are displayed or presented.
use super::D3D11_SDK_VERSION;
use std::{
    ffi::c_void,
    path::Path,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::Dxgi::{
            Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC},
            DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
            IDXGIDevice, IDXGIFactory2, IDXGISwapChain,
        },
    },
    core::{GUID, IUnknown, Interface},
};
use windows_sys::Win32::{
    Foundation::HMODULE,
    System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
};

const GRAPHICS_LIBRARIES: [&str; 9] = [
    "d3d8.dll",
    "d3d9.dll",
    "d3d10.dll",
    "d3d10_1.dll",
    "d3d11.dll",
    "d3d12.dll",
    "ddraw.dll",
    "dxgi.dll",
    "opengl32.dll",
];

pub(super) fn renderer_loaded(name: &str) -> bool {
    // SAFETY: Borrow the handle only for this null check. No library is loaded.
    !unsafe { GetModuleHandleW(super::wide(name).as_ptr()) }.is_null()
}

fn local_renderers(folder: &Path) -> Vec<&'static str> {
    GRAPHICS_LIBRARIES
        .into_iter()
        .filter(|name| folder.join(name).is_file())
        .collect()
}

/// A private display surface can cause Windows to choose a system graphics
/// library before the application gets to load its own copy. Let the game
/// choose first. If it never does, leave its graphics setup alone.
pub(super) fn wait_for_local_renderers() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(folder) = exe.parent() else {
        return false;
    };
    let local = local_renderers(folder);
    let started = Instant::now();
    while !local.iter().all(|name| renderer_loaded(name)) {
        if started.elapsed() >= Duration::from_secs(30) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

// NVIDIA Streamline Programming Guide §5.3, third-party tools and overlays.
// https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuide.md#53-how-to-check-if-sl-proxies-are-used
const STREAMLINE_NATIVE: GUID = GUID::from_u128(0xadec44e2_61f0_45c3_ad9f_1b37379284ff);

/// Ask only our own temporary swap chain for its published native interface.
/// This does not establish provenance. System DXGI verification still follows.
pub(super) fn native_surface(surface: &IDXGISwapChain) -> Option<IDXGISwapChain> {
    let mut raw = null_mut();
    // SAFETY: QueryInterface writes to a local out parameter. A successful,
    // non-null reply owns one COM reference. Query the exact DXGI type before
    // use and let IUnknown release the reply even if the cast fails.
    unsafe {
        surface.query(&STREAMLINE_NATIVE, &mut raw).ok().ok()?;
        if raw.is_null() {
            return None;
        }
        IUnknown::from_raw(raw).cast().ok()
    }
}

// Keep D3D11 optional, including when this library is used as a DXGI proxy.
type CreateDevice = unsafe extern "system" fn(
    *mut c_void,
    i32,
    HMODULE,
    u32,
    *const i32,
    u32,
    u32,
    *mut *mut c_void,
    *mut i32,
    *mut *mut c_void,
) -> i32;

/// The caller owns a live D3D11 library and a private, currently unused HWND.
pub(super) unsafe fn flip_surface(
    d3d11: HMODULE,
    driver: i32,
    window: windows_sys::Win32::Foundation::HWND,
) -> Option<IDXGISwapChain> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: 8,
        Height: 8,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    };
    // SAFETY: The system export uses the D3D11CreateDevice ABI. No existing
    // render context or game window is used. The returned device owns one
    // COM reference, which the wrappers below release on all return paths.
    unsafe {
        let export = GetProcAddress(d3d11, c"D3D11CreateDevice".as_ptr().cast())?;
        let create: CreateDevice = std::mem::transmute(export);
        let mut raw = null_mut();
        let result = create(
            null_mut(),
            driver,
            null_mut(),
            0,
            null(),
            0,
            D3D11_SDK_VERSION,
            &mut raw,
            null_mut(),
            null_mut(),
        );
        if result < 0 || raw.is_null() {
            return None;
        }
        let device = IUnknown::from_raw(raw);
        let dxgi: IDXGIDevice = device.cast().ok()?;
        let factory: IDXGIFactory2 = dxgi.GetAdapter().ok()?.GetParent().ok()?;
        factory
            .CreateSwapChainForHwnd(&device, HWND(window), &desc, None, None)
            .ok()?
            .cast()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
    use windows_sys::Win32::{
        Foundation::FreeLibrary,
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
    };

    #[test]
    #[ignore = "Requires a Windows desktop with Direct3D 11 WARP"]
    fn flip_surface_uses_two_buffers_without_presenting() {
        // SAFETY: All resources are owned by this test. Release the COM
        // objects before destroying the private window and unloading D3D11.
        unsafe {
            let dll = crate::system_library("d3d11.dll").unwrap();
            let hwnd = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                8,
                8,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!hwnd.is_null());
            let desc = flip_surface(dll, crate::D3D_DRIVER_TYPE_WARP, hwnd)
                .map(|chain| native_surface(&chain).unwrap_or(chain))
                .and_then(|chain| chain.cast::<IDXGISwapChain1>().ok())
                .and_then(|chain| chain.GetDesc1().ok());
            DestroyWindow(hwnd);
            FreeLibrary(dll);
            let desc = desc.expect("no flip-model surface");
            assert_eq!(desc.BufferCount, 2);
            assert_eq!(desc.SwapEffect, DXGI_SWAP_EFFECT_FLIP_DISCARD);
        }
    }

    #[test]
    fn unrelated_files_do_not_delay_graphics_startup() {
        let folder = std::env::temp_dir().join(format!("bc-renderers-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let other = folder.join("notes.txt");
        let dxgi = folder.join("dxgi.dll");
        std::fs::write(&other, b"").unwrap();
        assert!(local_renderers(&folder).is_empty());
        std::fs::write(&dxgi, b"").unwrap();
        assert_eq!(local_renderers(&folder), ["dxgi.dll"]);
        std::fs::remove_file(other).unwrap();
        std::fs::remove_file(dxgi).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
}
