//! Use one host-owned presentation event when ReShade is already running.
//! This path does not load ReShade or require a separate ButterCap add-on.

use super::reshade;
use buttercap_ipc::FrameSource;
use std::{os::windows::ffi::OsStrExt, ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetModuleHandleExW, GetProcAddress},
};

fn runtime_source(api: FrameSource) -> Option<FrameSource> {
    use FrameSource::*;
    match api {
        Direct3D9 => Some(D3d9Injection),
        Direct3D10 | Direct3D11 | Direct3D12 => Some(DxgiInjection),
        OpenGL => Some(OpenGlInjection),
        _ => None, // Vulkan has a separate, launch-scoped layer.
    }
}

/// Return None for a game without a loaded ReShade proxy. A host that
/// declines API 21, including a disabled or duplicate add-on, stays in control.
///
/// # Safety
/// Called once by the install worker with this runtime's process-lifetime DLL.
pub(super) unsafe fn connect(addon: HMODULE) -> Option<bool> {
    static REGISTRATION: OnceLock<reshade::Registration> = OnceLock::new();
    let exe = std::env::current_exe().ok()?;
    let directory = exe.parent()?;
    for name in [
        "d3d9.dll",
        "opengl32.dll",
        "dxgi.dll",
        "d3d10.dll",
        "d3d11.dll",
        "d3d12.dll",
    ] {
        // The Windows DLL and game-local proxy may share a base name. Ask
        // for the exact path and hold a reference while querying its API.
        let path: Vec<u16> = directory
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let mut module = null_mut();
        // SAFETY: A NUL-terminated full path and writable module handle.
        if unsafe { GetModuleHandleExW(0, path.as_ptr(), &mut module) } == 0 {
            continue;
        }
        // SAFETY: The module is live. Only use the documented ReShade ABI.
        let result = unsafe {
            GetProcAddress(module, c"ReShadeRegisterAddon".as_ptr().cast()).map(|_| {
                reshade::register(addon, module, |api| {
                    let source = runtime_source(api)?;
                    super::finish_startup();
                    Some(source)
                })
                .is_some_and(|registration| REGISTRATION.set(registration).is_ok())
            })
        };
        // SAFETY: Balance only this worker's reference. Static registrations
        // are never dropped and no further host calls are made by the worker.
        unsafe { FreeLibrary(module) };
        if result.is_some() {
            return result;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{FrameSource::*, *};

    #[test]
    fn runtime_reports_its_own_connection_and_leaves_vulkan_to_the_layer() {
        assert_eq!(runtime_source(Direct3D9), Some(D3d9Injection));
        for api in [Direct3D10, Direct3D11, Direct3D12] {
            assert_eq!(runtime_source(api), Some(DxgiInjection));
        }
        assert_eq!(runtime_source(OpenGL), Some(OpenGlInjection));
        assert_eq!(runtime_source(Vulkan), None);
    }
}
