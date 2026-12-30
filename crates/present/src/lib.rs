//! Versioned Windows C interface used by games that own their presentation loop.
//! The Rust loader is optional. This crate has no limiter or IPC dependency.
use std::ffi::c_void;

#[cfg(all(windows, feature = "load"))]
mod host;
#[cfg(all(windows, feature = "load"))]
pub use host::{DirectX, OpenGl};

pub type Handle = *mut c_void;
pub type Data = *const c_void;

/// Prefix shared by the two immutable version-one tables. The ABI is cdecl
/// even on x86. All context operations are exclusive to one render loop.
#[repr(C)]
pub struct Frames {
    pub table_bytes: u32,
    pub create: extern "C" fn(api: u32, ceiling: u32) -> Handle,
    pub reset: unsafe extern "C" fn(Handle),
    pub destroy: unsafe extern "C" fn(Handle),
    pub last_limit: unsafe extern "C" fn(Handle) -> u32,
    pub wait: unsafe extern "C" fn(Handle) -> u32,
}

#[repr(C)]
pub struct DirectXApi {
    pub frames: Frames,
    pub present9: unsafe extern "C" fn(Handle, Handle, Data, Data, Handle, Data) -> i32,
    pub present: unsafe extern "C" fn(Handle, Handle, u32, u32) -> i32,
    pub present1: unsafe extern "C" fn(Handle, Handle, u32, u32, Data) -> i32,
}

#[repr(C)]
pub struct OpenGlApi {
    pub frames: Frames,
    pub swap_buffers: unsafe extern "C" fn(Handle, Handle) -> i32,
}

pub const DX_FILE: &str = "ButterCapDirectX.dll";
pub const GL_FILE: &str = "ButterCapOpenGL.dll";
pub const ARCH: &str = if cfg!(target_pointer_width = "64") {
    "x64"
} else {
    "x86"
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_layout_has_one_word_per_entry_with_aligned_prefix() {
        let word = size_of::<usize>();
        assert_eq!(std::mem::offset_of!(Frames, create), word);
        assert_eq!(size_of::<Frames>(), 6 * word);
        assert_eq!(std::mem::offset_of!(DirectXApi, present9), 6 * word);
        assert_eq!(size_of::<DirectXApi>(), 9 * word);
        assert_eq!(size_of::<OpenGlApi>(), 7 * word);
    }
}
