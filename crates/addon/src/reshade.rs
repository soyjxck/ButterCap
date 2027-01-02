//! Minimal bindings to the official ReShade 6.9.1 add-on interface (API 21).
//! See reshade.hpp, reshade_events.hpp and reshade_api_device.hpp at
//! <https://github.com/crosire/reshade/tree/v6.9.1/include>
//!
//! ReShade owns the graphics objects. Only the integer identity of a swap
//! chain is retained across calls. The callback can also read driver
//! status on a borrowed Direct3D 11 or 12 device during presentation.

use super::primary::{Action, Primary};
use buttercap_ipc::FrameSource;
use buttercap_limiter::Limiter;
use std::ffi::c_void;
use std::mem::transmute;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HMODULE, HWND, RECT};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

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
        // SAFETY: The caller supplies a live ReShade module. These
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

// ReShade 6.9.1 reshade_api_device.hpp, api_object::get_native returns
// uint64_t on both x86 and x64. The next two slots are private-data methods.
#[repr(C)]
struct SwapchainMethods {
    base: [*const c_void; 3],
    get_device: Method<Swapchain, *mut Device>,
    get_hwnd: Method<Swapchain, HWND>,
}

#[repr(C)]
struct DeviceMethods {
    get_native: Method<Device, u64>,
    private_data: [*const c_void; 2],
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Observation {
    Renderer(FrameSource),
    Device(FrameSource),
}

fn observation(host: FrameSource, reported: FrameSource) -> Option<Observation> {
    // ReShade may unload its standalone add-on during device destruction.
    // Keep driver library lifetimes out of that path. Only the process-lifetime
    // runtime registration can borrow a native device for a driver query.
    if !matches!(host, FrameSource::Direct3D11 | FrameSource::Direct3D12) {
        return None;
    }
    match reported {
        FrameSource::DxgiInjection => Some(Observation::Device(host)),
        id if id == host => Some(Observation::Renderer(host)),
        _ => None,
    }
}

/// The caller must verify the host's native API is Direct3D 11 or 12.
unsafe fn observe_device(chain: *mut Swapchain, api: FrameSource, pacer: &mut Limiter) {
    // SAFETY: ReShade lends this device and its native ID3D11Device or
    // ID3D12Device for the callback. No query via the host swap chain.
    // https://github.com/crosire/reshade/blob/v6.9.1/include/reshade_api_device.hpp#L264-L273
    let device = unsafe { ((*(*chain).vtable).get_device)(chain) };
    if device.is_null() {
        return;
    }
    let native = unsafe { ((*(*device).vtable).get_native)(device) };
    let address = usize::try_from(native).unwrap_or_default();
    // SAFETY: Device and API come from the same live ReShade chain.
    unsafe { pacer.observe_device(api as u32, address as *mut c_void) };
}

/// Only ranks several windows. A hidden or minimized game still presents
/// frames, and a chain for composition has no window. Both need the cap.
unsafe fn client_area(chain: *mut Swapchain) -> u64 {
    let mut size = RECT::default();
    // SAFETY: The host guarantees a live chain in present. Win32 checks the
    // associated HWND and writes only to this local rectangle.
    let known = unsafe {
        let hwnd = ((*(*chain).vtable).get_hwnd)(chain);
        !hwnd.is_null() && GetClientRect(hwnd, &mut size) != 0
    };
    if known && size.right > 0 && size.bottom > 0 {
        size.right as u64 * size.bottom as u64
    } else {
        0
    }
}

struct State {
    map_source: fn(FrameSource) -> Option<FrameSource>,
    primary: Primary,
    observation: Option<Observation>,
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
    let area = unsafe { client_area(chain) };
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
        let Some((host, api)) = (unsafe { source(chain) })
            .and_then(|host| (state.map_source)(host).map(|api| (host, api)))
        else {
            state.primary.release(chain as usize);
            return;
        };
        state.observation = observation(host, api);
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
        match state.observation {
            Some(Observation::Device(api)) => {
                // SAFETY: The host's D3D11/12 identity was checked when this
                // primary chain was selected and is rechecked on every switch.
                unsafe { observe_device(chain, api, pacer) };
            }
            Some(Observation::Renderer(api)) => pacer.report_renderer(api as u32),
            None => {}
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

/// A standalone add-on unregisters at AddonUninit. An external runtime
/// registration lives as long as the process and survives device recreation.
pub(super) struct Registration {
    host: Host,
    addon: usize,
}

/// # Safety
/// Both modules must be live at registration and when dropping the result.
/// Register only outside DllMain. ReShade owns all callback arguments.
pub(super) unsafe fn register(
    addon: HMODULE,
    module: HMODULE,
    map_source: fn(FrameSource) -> Option<FrameSource>,
) -> Option<Registration> {
    if addon.is_null() || module.is_null() {
        return None;
    }
    // SAFETY: Both modules are live per the caller's contract.
    let host = unsafe { Host::from_module(module) }?;
    unsafe { subscribe(host, addon, map_source) }
}

unsafe fn subscribe(
    host: Host,
    addon: HMODULE,
    map_source: fn(FrameSource) -> Option<FrameSource>,
) -> Option<Registration> {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: The function signature and version match the pinned host SDK.
    if guard.is_some() || !unsafe { (host.register)(addon, API_VERSION) } {
        return None;
    }
    *guard = Some(State {
        map_source,
        primary: Primary::default(),
        observation: None,
        active: None,
        retry_after: 0,
    });
    drop(guard);
    // SAFETY: Each callback has the signature declared by its event trait.
    unsafe {
        (host.listen)(addon, DESTROY_SWAPCHAIN, destroy_swapchain as *const c_void);
        (host.listen)(addon, PRESENT, present as *const c_void);
    }
    Some(Registration {
        host,
        addon: addon as usize,
    })
}

impl Drop for Registration {
    fn drop(&mut self) {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner()).take();
        let addon = self.addon as HMODULE;
        // SAFETY: Removal uses the same host, module, events and function pointers
        // as registration. State is no longer accessible to a late callback.
        unsafe {
            (self.host.unlisten)(addon, PRESENT, present as *const c_void);
            (self.host.unlisten)(addon, DESTROY_SWAPCHAIN, destroy_swapchain as *const c_void);
            drop(state); // Join the pipe worker while this module is still loaded.
            (self.host.unregister)(addon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_process_lifetime_registration_reads_the_native_d3d_device() {
        use FrameSource::*;
        for supported in [Direct3D11, Direct3D12] {
            assert_eq!(
                observation(supported, supported),
                Some(Observation::Renderer(supported))
            );
            assert_eq!(
                observation(supported, DxgiInjection),
                Some(Observation::Device(supported))
            );
        }
        for other in [OpenGL, Vulkan, Direct3D9, Direct3D10] {
            assert_eq!(observation(other, other), None);
            assert_eq!(observation(other, Direct3D11), None);
            assert_eq!(observation(other, DxgiInjection), None);
        }
    }

    #[derive(Debug, PartialEq)]
    enum Call {
        Register(u32),
        Listen(u32, usize),
        Unlisten(u32, usize),
        Unregister,
    }

    static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

    unsafe extern "C" fn accept(_: HMODULE, version: u32) -> bool {
        CALLS.lock().unwrap().push(Call::Register(version));
        true
    }

    unsafe extern "C" fn decline(_: HMODULE, _: u32) -> bool {
        false
    }

    unsafe extern "C" fn listen(_: HMODULE, event: u32, callback: *const c_void) {
        CALLS
            .lock()
            .unwrap()
            .push(Call::Listen(event, callback as usize));
    }

    unsafe extern "C" fn unlisten(_: HMODULE, event: u32, callback: *const c_void) {
        CALLS
            .lock()
            .unwrap()
            .push(Call::Unlisten(event, callback as usize));
    }

    unsafe extern "C" fn unregister(_: HMODULE) {
        CALLS.lock().unwrap().push(Call::Unregister);
    }

    #[test]
    fn only_an_accepted_registration_subscribes_and_it_unsubscribes_once() {
        use Call::*;
        let mut host = Host {
            register: decline,
            unregister,
            listen,
            unlisten,
        };
        let addon = std::ptr::dangling_mut();
        // SAFETY: All callbacks are local test functions and ignore the handle.
        unsafe {
            assert!(subscribe(host, addon, Some).is_none());
            host.register = accept;
            let registration = subscribe(host, addon, Some).unwrap();
            assert!(subscribe(host, addon, Some).is_none());
            drop(registration);
        }
        let destroy = destroy_swapchain as *const c_void as usize;
        let present = present as *const c_void as usize;
        assert_eq!(
            *CALLS.lock().unwrap(),
            [
                Register(21),
                Listen(8, destroy),
                Listen(74, present),
                Unlisten(74, present),
                Unlisten(8, destroy),
                Unregister,
            ]
        );
        assert!(STATE.lock().unwrap().is_none());
    }
}
