//! Minimal bindings to the official ReShade 6.9.1 add-on interface (API 21).
//! See reshade.hpp, reshade_events.hpp and reshade_api_device.hpp at
//! <https://github.com/crosire/reshade/tree/v6.9.1/include>
//!
//! ReShade owns the graphics objects. Only the integer identity of a swap
//! chain is retained across calls. The add-on never loads a graphics library.

use super::primary::{Action, Primary};
use buttercap_ipc::FrameSource;
use buttercap_limiter::Limiter;
use std::ffi::c_void;
use std::mem::transmute;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HMODULE, HWND, RECT};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindowVisible};

// The host expects two exported data pointers to NUL-terminated strings.
// A reference to a fixed-size byte array is a single pointer on both targets.
#[unsafe(no_mangle)]
pub static NAME: &[u8; 10] = b"ButterCap\0";
#[unsafe(no_mangle)]
pub static DESCRIPTION: &[u8; 72] =
    b"Per-game frame pacing and live frame times in the ButterCap controller.\0";

const API_VERSION: u32 = 21;
const DESTROY_SWAPCHAIN: u32 = 8;
const PRESENT: u32 = 74;

type Register = unsafe extern "C" fn(HMODULE, u32) -> bool;
type Unregister = unsafe extern "C" fn(HMODULE);
type Event = unsafe extern "C" fn(HMODULE, u32, *const c_void);
type Export = unsafe extern "system" fn() -> isize;

#[derive(Clone, Copy)]
struct Host {
    register: Register,
    unregister: Unregister,
    listen: Event,
    unlisten: Event,
}

impl Host {
    unsafe fn from_module(module: HMODULE) -> Option<Self> {
        // SAFETY: ReShade supplies its own live module to AddonInit. These
        // signatures are the exported C functions in the public API header.
        // Resolve all four before registering anything.
        unsafe {
            Some(Self {
                register: transmute::<Export, Register>(GetProcAddress(
                    module,
                    c"ReShadeRegisterAddon".as_ptr().cast(),
                )?),
                unregister: transmute::<Export, Unregister>(GetProcAddress(
                    module,
                    c"ReShadeUnregisterAddon".as_ptr().cast(),
                )?),
                listen: transmute::<Export, Event>(GetProcAddress(
                    module,
                    c"ReShadeRegisterEventForAddon".as_ptr().cast(),
                )?),
                unlisten: transmute::<Export, Event>(GetProcAddress(
                    module,
                    c"ReShadeUnregisterEventForAddon".as_ptr().cast(),
                )?),
            })
        }
    }
}

// The SDK's C++ interfaces use MSVC thiscall on 32-bit Windows and the
// platform ABI on x64. Its add-on entry points and callbacks use C on both.
#[cfg(target_arch = "x86")]
type Method<T, R> = unsafe extern "thiscall" fn(*mut T) -> R;
#[cfg(not(target_arch = "x86"))]
type Method<T, R> = unsafe extern "system" fn(*mut T) -> R;

#[repr(C)]
struct Swapchain {
    vtable: *const SwapchainMethods,
}

#[repr(C)]
struct Device {
    vtable: *const DeviceMethods,
}

// The base api_object exposes get_native, get_private_data and
// set_private_data. We only need the public methods that follow that prefix.
#[repr(C)]
struct SwapchainMethods {
    base: [*const c_void; 3],
    get_device: Method<Swapchain, *mut Device>,
    get_hwnd: Method<Swapchain, HWND>,
}

#[repr(C)]
struct DeviceMethods {
    base: [*const c_void; 3],
    get_api: Method<Device, u32>,
}

unsafe fn source(chain: *mut Swapchain) -> Option<FrameSource> {
    // SAFETY: The host supplies a live swapchain for the duration of present.
    let value = unsafe {
        let device = ((*(*chain).vtable).get_device)(chain);
        if device.is_null() {
            return None;
        }
        ((*(*device).vtable).get_api)(device)
    };
    match value {
        0x9000 => Some(FrameSource::Direct3D9),
        0xa000 => Some(FrameSource::Direct3D10),
        0xb000 => Some(FrameSource::Direct3D11),
        0xc000 => Some(FrameSource::Direct3D12),
        0x10000 => Some(FrameSource::OpenGL),
        0x20000 => Some(FrameSource::Vulkan),
        _ => None,
    }
}

unsafe fn visible_area(chain: *mut Swapchain) -> u64 {
    let mut size = RECT::default();
    // SAFETY: The host guarantees a live chain in present. Win32 checks the
    // associated HWND and writes only to this local rectangle.
    let visible = unsafe {
        let hwnd = ((*(*chain).vtable).get_hwnd)(chain);
        !hwnd.is_null()
            && IsWindowVisible(hwnd) != 0
            && IsIconic(hwnd) == 0
            && GetClientRect(hwnd, &mut size) != 0
    };
    if visible && size.right > 0 && size.bottom > 0 {
        size.right as u64 * size.bottom as u64
    } else {
        0
    }
}

struct State {
    host: Host,
    primary: Primary,
    active: Option<(FrameSource, Limiter)>,
    retry_after: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

unsafe extern "C" fn present(
    _queue: *mut c_void,
    chain: *mut Swapchain,
    _source: *const c_void,
    _destination: *const c_void,
    _dirty_count: u32,
    _dirty: *const c_void,
) {
    if chain.is_null() {
        return;
    }
    // SAFETY: ReShade calls this with a borrowed, live swapchain.
    let area = unsafe { visible_area(chain) };
    // A second window on another thread must never queue another frame wait.
    let Ok(mut guard) = STATE.try_lock() else {
        return;
    };
    let Some(state) = guard.as_mut() else { return };
    // SAFETY: GetTickCount64 takes no arguments and requires no initialization.
    let now = unsafe { GetTickCount64() };
    let action = state.primary.present(chain as usize, area, now);
    if action == Action::Ignore || now < state.retry_after {
        return;
    }
    if action == Action::Start || state.active.is_none() {
        // SAFETY: The chain is still within this presentation callback.
        let Some(api) = (unsafe { source(chain) }) else {
            state.primary.release(chain as usize);
            return;
        };
        if state.active.as_ref().map(|(source, _)| *source) != Some(api) {
            state.active = None;
            let Ok(pacer) = Limiter::for_addon(api) else {
                state.retry_after = now.saturating_add(5000);
                return;
            };
            state.active = Some((api, pacer));
        }
    }
    if let Some((_, pacer)) = &mut state.active {
        if action == Action::Start {
            pacer.reset();
        }
        pacer.wait();
    }
}

unsafe extern "C" fn destroy_swapchain(chain: *mut Swapchain, _resize: bool) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = guard.as_mut() {
        state.primary.release(chain as usize);
    }
}

/// # Safety
/// Called by ReShade after module load with its own module and this add-on.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AddonInit(addon: HMODULE, module: HMODULE) -> bool {
    if addon.is_null() || module.is_null() {
        return false;
    }
    // SAFETY: The caller owns both live modules through AddonUninit.
    let Some(host) = (unsafe { Host::from_module(module) }) else {
        return false;
    };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: The function signature and version match the pinned host SDK.
    if guard.is_some() || !unsafe { (host.register)(addon, API_VERSION) } {
        return false;
    }
    *guard = Some(State {
        host,
        primary: Primary::default(),
        active: None,
        retry_after: 0,
    });
    drop(guard);
    // SAFETY: Each callback has the signature declared by its event trait.
    unsafe {
        (host.listen)(addon, DESTROY_SWAPCHAIN, destroy_swapchain as *const c_void);
        (host.listen)(addon, PRESENT, present as *const c_void);
    }
    true
}

/// # Safety
/// ReShade must call this before unloading either module, outside DllMain.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn AddonUninit(addon: HMODULE, _module: HMODULE) {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(state) = state else { return };
    let host = state.host;
    // SAFETY: Removal uses the same host, module, events and function pointers
    // as initialization. State is no longer accessible to a late callback.
    unsafe {
        (host.unlisten)(addon, PRESENT, present as *const c_void);
        (host.unlisten)(addon, DESTROY_SWAPCHAIN, destroy_swapchain as *const c_void);
        drop(state); // Join the pipe worker while this module is still loaded.
        (host.unregister)(addon);
    }
}
