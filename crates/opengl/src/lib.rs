//! Windows OpenGL presentation for explicitly participating WGL renderers.
#![cfg(windows)]
#![allow(non_snake_case)]

use buttercap_limiter::presenter::{entries, pace};
use buttercap_present::{Handle, OpenGlApi};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_HANDLE, GetLastError, SetLastError},
    Graphics::OpenGL::{SwapBuffers, wglGetCurrentDC},
};

static API: OpenGlApi = OpenGlApi {
    frames: entries::<true>(size_of::<OpenGlApi>()),
    swap_buffers,
};

/// Return the immutable v1 table. No graphics context is created or replaced.
#[unsafe(no_mangle)]
pub extern "C" fn bc_opengl_v1() -> *const OpenGlApi {
    &API
}

unsafe extern "C" fn swap_buffers(context: Handle, dc: Handle) -> i32 {
    // SAFETY: The host supplies its HDC, keeps the WGL context current on
    // this thread, and owns the optional pacing context exclusively.
    unsafe {
        if dc.is_null() {
            SetLastError(ERROR_INVALID_HANDLE);
            return 0;
        }
        let previous = GetLastError();
        if wglGetCurrentDC() == dc {
            pace(context, 13..=13);
        }
        // Do not expose an error from the timer or mask one from SwapBuffers.
        SetLastError(previous);
        SwapBuffers(dc)
    }
}

/// Official Godot 4.5 extension entry point for projects using this DLL.
///
/// # Safety
/// Only Godot's extension loader may call this with its live interface.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bc_godot_opengl_init(
    lookup: Option<buttercap_limiter::godot::Lookup>,
    library: Handle,
    out: *mut buttercap_limiter::godot::Initialization,
) -> u8 {
    use buttercap_limiter::godot::{Backend, register};
    // SAFETY: Arguments are forwarded unmodified from the loader.
    unsafe { register(lookup, library, out, Backend::OpenGl) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_dc_fails_without_creating_a_context() {
        // SAFETY: The static table is valid and a null HDC is rejected.
        unsafe {
            let api = &*bc_opengl_v1();
            assert_eq!(api.frames.table_bytes as usize, size_of::<OpenGlApi>());
            assert_eq!(
                (api.swap_buffers)(std::ptr::null_mut(), std::ptr::null_mut()),
                0
            );
            assert_eq!(GetLastError(), ERROR_INVALID_HANDLE);
        }
    }
}
