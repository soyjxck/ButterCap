//! Presentation adapters for applications that explicitly call ButterCap.
//! No object is patched or retained. The original arguments and HRESULT
//! cross the DLL boundary unchanged, including non-failure DXGI statuses.
#![cfg(windows)]
#![allow(non_snake_case)]

use buttercap_limiter::presenter::{entries, pace};
use buttercap_present::{Data, DirectXApi, Handle};
use windows::{
    Win32::{
        Foundation::{E_POINTER, HWND},
        Graphics::{
            Direct3D9::IDirect3DDevice9,
            Dxgi::{
                DXGI_PRESENT, DXGI_PRESENT_DO_NOT_WAIT, DXGI_PRESENT_TEST, IDXGISwapChain,
                IDXGISwapChain1,
            },
        },
    },
    core::Interface,
};

static API: DirectXApi = DirectXApi {
    frames: entries::<false>(size_of::<DirectXApi>()),
    present9,
    present,
    present1,
};

/// A stable table valid until the host unloads this DLL. Merely loading the
/// library starts no thread and changes no process or graphics state.
#[unsafe(no_mangle)]
pub extern "C" fn bc_directx_v1() -> *const DirectXApi {
    &API
}

fn may_wait(flags: u32) -> bool {
    flags & (DXGI_PRESENT_TEST.0 | DXGI_PRESENT_DO_NOT_WAIT.0) == 0
}

unsafe extern "C" fn present9(
    context: Handle,
    device: Handle,
    source: Data,
    destination: Data,
    window: Handle,
    dirty: Data,
) -> i32 {
    // SAFETY: The host lends a valid IDirect3DDevice9, its rectangles and
    // dirty data for exactly one call. No AddRef or Release is performed.
    unsafe {
        let Some(d3d) = IDirect3DDevice9::from_raw_borrowed(&device) else {
            return E_POINTER.0;
        };
        pace(context, 9..=9);
        // Call the typed COM method directly to keep the raw HRESULT.
        (d3d.vtable().Present)(
            device,
            source.cast(),
            destination.cast(),
            HWND(window),
            dirty.cast(),
        )
        .0
    }
}

unsafe extern "C" fn present(context: Handle, chain: Handle, sync: u32, flags: u32) -> i32 {
    // SAFETY: The host provides an exclusive context and lends its swap chain.
    unsafe {
        let Some(dxgi) = IDXGISwapChain::from_raw_borrowed(&chain) else {
            return E_POINTER.0;
        };
        if may_wait(flags) {
            pace(context, 10..=12);
        }
        dxgi.Present(sync, DXGI_PRESENT(flags)).0
    }
}

unsafe extern "C" fn present1(
    context: Handle,
    chain: Handle,
    sync: u32,
    flags: u32,
    parameters: Data,
) -> i32 {
    if parameters.is_null() {
        return E_POINTER.0;
    }
    // SAFETY: The host lends the swap chain, presentation parameters and
    // referenced regions until this synchronous presentation returns.
    unsafe {
        let Some(dxgi) = IDXGISwapChain1::from_raw_borrowed(&chain) else {
            return E_POINTER.0;
        };
        if may_wait(flags) {
            pace(context, 10..=12);
        }
        dxgi.Present1(sync, DXGI_PRESENT(flags), parameters.cast())
            .0
    }
}

/// Official Godot 4.5 extension entry point for projects using this DLL.
///
/// # Safety
/// Only Godot's extension loader may call this with its live interface.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bc_godot_directx_init(
    lookup: Option<buttercap_limiter::godot::Lookup>,
    library: Handle,
    out: *mut buttercap_limiter::godot::Initialization,
) -> u8 {
    use buttercap_limiter::godot::{Backend, register};
    // SAFETY: Arguments are forwarded unmodified from the loader.
    unsafe { register(lookup, library, out, Backend::DirectX) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};

    #[test]
    fn probes_and_nonblocking_presents_skip_the_wait() {
        assert!(may_wait(0));
        assert!(may_wait(0x200));
        assert!(!may_wait(DXGI_PRESENT_TEST.0));
        assert!(!may_wait(DXGI_PRESENT_DO_NOT_WAIT.0 | 0x200));
    }

    #[test]
    fn missing_interfaces_are_rejected_without_dereferencing() {
        let api = unsafe { &*bc_directx_v1() };
        assert_eq!(api.frames.table_bytes as usize, size_of::<DirectXApi>());
        // SAFETY: Missing parameters must be rejected before presentation.
        unsafe {
            assert_eq!(
                (api.present9)(null_mut(), null_mut(), null(), null(), null_mut(), null()),
                E_POINTER.0
            );
            assert_eq!((api.present)(null_mut(), null_mut(), 0, 0), E_POINTER.0);
            assert_eq!(
                (api.present1)(null_mut(), null_mut(), 0, 0, null()),
                E_POINTER.0
            );
        }
    }
}
