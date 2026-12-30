//! Opt-in GDExtension binding for Godot 4.5's official main-loop callbacks.
//! The game project registers the DLL. Never install hooks or replace engine
//! methods. Only the DLL for the active driver starts a client.
//!
//! ABI references for these signatures, built-in sizes and method hashes:
//! https://github.com/godotengine/godot/blob/4.5.1-stable/core/extension/gdextension_interface.h
//! https://github.com/godotengine/godot-cpp/blob/4.5/gdextension/extension_api.json

use super::{FrameSource, Limiter};
use std::{
    ffi::{CStr, c_char, c_void},
    mem::transmute,
    ptr::{self, null, null_mut},
    sync::{Mutex, OnceLock},
};

type Ptr = *mut c_void;
type Const = *const c_void;
type Function = unsafe extern "C" fn();
pub type Lookup = unsafe extern "C" fn(*const c_char) -> Option<Function>;
type Destroy = unsafe extern "C" fn(Ptr);
type Register = unsafe extern "C" fn(Ptr, *const Callbacks);

const SCENE: i32 = 2;
const STRING: i32 = 4;
const STRING_NAME: i32 = 21;
const RETURNS_BOOL: i64 = 36_873_697;
const RETURNS_STRING: i64 = 201_670_096;

#[repr(C)]
pub struct Initialization {
    level: i32,
    data: Ptr,
    initialize: extern "C" fn(Ptr, i32),
    deinitialize: extern "C" fn(Ptr, i32),
}
#[repr(C)]
struct Callbacks {
    startup: extern "C" fn(),
    shutdown: extern "C" fn(),
    frame: extern "C" fn(),
}

#[derive(Clone, Copy)]
pub enum Backend {
    DirectX,
    OpenGl,
}

impl Backend {
    fn source(self, driver: &[u8]) -> Option<FrameSource> {
        match (self, driver) {
            (Self::DirectX, b"d3d12") => Some(FrameSource::GodotD3D12),
            (Self::OpenGl, b"opengl3") => Some(FrameSource::GodotOpenGl),
            _ => None,
        }
    }
}

struct Api {
    backend: Backend,
    register: Register,
    name: unsafe extern "C" fn(Ptr, *const c_char, u8),
    string: unsafe extern "C" fn(Ptr, *const c_char),
    destroy_name: Destroy,
    destroy_string: Destroy,
    singleton: unsafe extern "C" fn(Const) -> Ptr,
    bind: unsafe extern "C" fn(Const, Const, i64) -> Ptr,
    call: unsafe extern "C" fn(Ptr, Ptr, *const Const, Ptr),
    utf8: unsafe extern "C" fn(Const, *mut c_char, i64) -> i64,
}

impl Api {
    unsafe fn load(lookup: Lookup, backend: Backend) -> Option<Self> {
        macro_rules! get {
            ($name:expr, $ty:ty) => {{
                // SAFETY: Each function name is paired with the corresponding
                // typed signature in the Godot 4.5 GDExtension C interface.
                unsafe { transmute::<Function, $ty>(lookup($name.as_ptr())?) }
            }};
        }
        let register = get!(c"register_main_loop_callbacks", Register);
        let destructor = get!(
            c"variant_get_ptr_destructor",
            unsafe extern "C" fn(i32) -> Option<Destroy>
        );
        Some(Self {
            backend,
            register,
            name: get!(
                c"string_name_new_with_latin1_chars",
                unsafe extern "C" fn(Ptr, *const c_char, u8)
            ),
            string: get!(
                c"string_new_with_latin1_chars",
                unsafe extern "C" fn(Ptr, *const c_char)
            ),
            destroy_name: unsafe { destructor(STRING_NAME)? },
            destroy_string: unsafe { destructor(STRING)? },
            singleton: get!(c"global_get_singleton", unsafe extern "C" fn(Const) -> Ptr),
            bind: get!(
                c"classdb_get_method_bind",
                unsafe extern "C" fn(Const, Const, i64) -> Ptr
            ),
            call: get!(
                c"object_method_bind_ptrcall",
                unsafe extern "C" fn(Ptr, Ptr, *const Const, Ptr)
            ),
            utf8: get!(
                c"string_to_utf8_chars",
                unsafe extern "C" fn(Const, *mut c_char, i64) -> i64
            ),
        })
    }

    // Both StringName and String occupy one pointer-sized word on the
    // standard x86 and x64 ABIs. The engine owns their construction and
    // destruction. Nothing is cached across startup or used on the IPC thread.
    unsafe fn query(&self, class: &CStr, method: &CStr, signature: i64, output: Ptr) -> bool {
        let mut class_name = 0usize;
        let mut method_name = 0usize;
        let class_ptr = ptr::from_mut(&mut class_name).cast();
        let method_ptr = ptr::from_mut(&mut method_name).cast();
        // SAFETY: Startup runs on the engine thread, the method takes zero
        // arguments and the caller supplies the matching initialized return type.
        unsafe {
            (self.name)(class_ptr, class.as_ptr(), 0);
            (self.name)(method_ptr, method.as_ptr(), 0);
            let object = (self.singleton)(class_ptr);
            let method = (self.bind)(class_ptr, method_ptr, signature);
            (self.destroy_name)(method_ptr);
            (self.destroy_name)(class_ptr);
            if method.is_null() || object.is_null() {
                return false;
            }
            (self.call)(method, object, null(), output);
        }
        true
    }

    fn string_result(&self, class: &CStr, method: &CStr) -> Option<Vec<u8>> {
        let mut string = 0usize;
        let data = ptr::from_mut(&mut string).cast();
        let mut text = [0u8; 64];
        // SAFETY: The method returns a Godot String. Pass the initialized
        // result storage and release it exactly once, including lookup failure.
        let len = unsafe {
            (self.string)(data, c"".as_ptr());
            let len = if self.query(class, method, RETURNS_STRING, data) {
                (self.utf8)(data, text.as_mut_ptr().cast(), text.len() as i64)
            } else {
                -1
            };
            (self.destroy_string)(data);
            len
        };
        Some(text.get(..usize::try_from(len).ok()?)?.to_ascii_lowercase())
    }

    fn running_game(&self) -> Option<FrameSource> {
        let mut editor: u8 = 1;
        // SAFETY: Engine.is_editor_hint has no arguments and returns a bool.
        let read = unsafe {
            self.query(
                c"Engine",
                c"is_editor_hint",
                RETURNS_BOOL,
                ptr::from_mut(&mut editor).cast(),
            )
        };
        if !read || editor != 0 || self.string_result(c"DisplayServer", c"get_name")? == b"headless"
        {
            return None;
        }
        let driver =
            self.string_result(c"RenderingServer", c"get_current_rendering_driver_name")?;
        self.backend.source(&driver)
    }
}

static API: OnceLock<Api> = OnceLock::new();
static CLIENT: Mutex<Option<Limiter>> = Mutex::new(None);
static CALLBACKS: Callbacks = Callbacks {
    startup,
    shutdown,
    frame,
};

extern "C" fn startup() {
    if let Some(source) = API.get().and_then(Api::running_game) {
        let mut slot = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Limiter::for_addon(source).ok();
        }
    }
}
extern "C" fn shutdown() {
    let old = CLIENT.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(old);
}
extern "C" fn frame() {
    if let Ok(mut slot) = CLIENT.try_lock()
        && let Some(limiter) = slot.as_mut()
    {
        limiter.wait();
    }
}
extern "C" fn initialize(_: Ptr, _: i32) {}
extern "C" fn deinitialize(_: Ptr, level: i32) {
    if level == SCENE {
        shutdown();
    }
}

/// Supply the official initialization structure and native main-loop callbacks.
///
/// # Safety
/// These arguments must come from Godot's GDExtension entry point. The
/// engine must keep the function table valid through deinitialization.
pub unsafe fn register(
    lookup: Option<Lookup>,
    library: Ptr,
    out: *mut Initialization,
    backend: Backend,
) -> u8 {
    if library.is_null() || out.is_null() {
        return 0;
    }
    let Some(lookup) = lookup else {
        return 0;
    };
    // SAFETY: Only use the official interface for this engine and library.
    let Some(api) = (unsafe { Api::load(lookup, backend) }) else {
        return 0;
    };
    let register = api.register;
    if API.set(api).is_err() {
        return 0;
    }
    unsafe {
        out.write(Initialization {
            level: SCENE,
            data: null_mut(),
            initialize,
            deinitialize,
        });
        register(library, &CALLBACKS);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_matching_windows_backend_owns_the_frame() {
        assert_eq!(
            Backend::DirectX.source(b"d3d12"),
            Some(FrameSource::GodotD3D12)
        );
        assert_eq!(
            Backend::OpenGl.source(b"opengl3"),
            Some(FrameSource::GodotOpenGl)
        );
        assert_eq!(Backend::OpenGl.source(b"d3d12"), None);
        assert_eq!(Backend::DirectX.source(b"opengl3"), None);
        for driver in [
            b"vulkan".as_slice(),
            b"dummy",
            b"opengl3_angle",
            b"metal",
            b"",
        ] {
            assert_eq!(Backend::OpenGl.source(driver), None);
            assert_eq!(Backend::DirectX.source(driver), None);
        }
    }

    #[test]
    fn missing_engine_callbacks_do_not_start_a_client() {
        unsafe extern "C" fn missing(_: *const c_char) -> Option<Function> {
            None
        }
        assert!(unsafe { Api::load(missing, Backend::DirectX) }.is_none());
        assert_eq!(
            unsafe { register(None, null_mut(), null_mut(), Backend::OpenGl) },
            0
        );
        frame();
        shutdown();
        shutdown();
        assert!(CLIENT.lock().unwrap().is_none());
    }
}
