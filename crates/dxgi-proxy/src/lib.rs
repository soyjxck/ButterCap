//! Launch-time DXGI proxy for explicitly selected games.
//!
//! ButterCap installs this DLL as `dxgi.dll` beside one selected executable.
//! Windows then loads it through the normal DLL search path on the next launch;
//! there is no remote thread, process-memory write, or running-process scan in
//! this module. The proxy forwards DXGI exports to the system copy and, after
//! startup, detours the system `IDXGISwapChain::Present` methods in this same
//! process. The runtime hook also probes Direct3D 8 and 9 device methods and
//! hooks DirectDraw surfaces and desktop OpenGL swap calls. All paths use
//! the existing ButterCap limiter and local named-pipe telemetry.
#![cfg(windows)]
#![allow(non_snake_case)]

use buttercap_ipc::{FrameSource, RuntimeReporter, RuntimeStatus};
use minhook::MinHook;
use pacing::{Frame, on_present};
use std::{
    ffi::{CStr, OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::Path,
    ptr::{null, null_mut},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicPtr, Ordering},
    },
    time::Duration,
};
use windows::{Win32::Graphics::Dxgi::IDXGISwapChain, core::Interface};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HINSTANCE, HMODULE, HWND},
    System::{
        LibraryLoader::{
            DisableThreadLibraryCalls, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_PIN, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        SystemInformation::GetSystemDirectoryW,
        SystemServices::DLL_PROCESS_ATTACH,
        Threading::CreateThread,
    },
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
};

const D3D_DRIVER_TYPE_HARDWARE: i32 = 1;
const D3D_DRIVER_TYPE_WARP: i32 = 5;
const D3D11_SDK_VERSION: u32 = 7;
const D3D8_SDK_VERSION: u32 = 220;
const D3D9_SDK_VERSION: u32 = 32;
const D3DDEVTYPE_HAL: u32 = 1;
const D3DCREATE_SOFTWARE_VERTEXPROCESSING: u32 = 0x20;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DSWAPEFFECT_DISCARD: u32 = 1;
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
const DXGI_USAGE_RENDER_TARGET_OUTPUT: u32 = 0x20;
const VTABLE_PRESENT: usize = 8;
const VTABLE_PRESENT1: usize = 22;
const VTABLE_D3D8_CREATE_DEVICE: usize = 15;
const VTABLE_D3D8_PRESENT: usize = 15;
const VTABLE_D3D8_END_SCENE: usize = 35;
const VTABLE_D3D9_CREATE_DEVICE: usize = 16;
const VTABLE_D3D9_PRESENT: usize = 17;
const VTABLE_D3D9_GET_SWAP_CHAIN: usize = 14;
const VTABLE_D3D9_SWAP_CHAIN_PRESENT: usize = 3;
const VTABLE_D3D9_SWAP_CHAIN_PARAMETERS: usize = 9;
const VTABLE_D3D9EX_CREATE_DEVICE: usize = 20;
const VTABLE_D3D9EX_PRESENT: usize = 121;
const WGL_LAYER_SWAP_MAIN_PLANE: u32 = 0x0000_0001;

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
type Present1Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> i32;
type Present8Fn = unsafe extern "system" fn(
    *mut c_void,
    *const c_void,
    *const c_void,
    HWND,
    *const c_void,
) -> i32;
type EndScene8Fn = unsafe extern "system" fn(*mut c_void) -> i32;
type Present9Fn = unsafe extern "system" fn(
    *mut c_void,
    *const c_void,
    *const c_void,
    HWND,
    *const c_void,
) -> i32;
// IDirect3DSwapChain9::Present and IDirect3DDevice9Ex::PresentEx both take dwFlags.
type Present9FlagsFn = unsafe extern "system" fn(
    *mut c_void,
    *const c_void,
    *const c_void,
    HWND,
    *const c_void,
    u32,
) -> i32;
type SwapBuffersFn = unsafe extern "system" fn(*mut c_void) -> i32;
type SwapLayerBuffersFn = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type GetCurrentDcFn = unsafe extern "system" fn() -> *mut c_void;

static PRESENT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT1: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT8: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static END_SCENE8: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT9: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT9_CHAIN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT9_EX_BASE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT9_EX_CHAIN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRESENT9_EX: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static SWAP_BUFFERS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static SWAP_LAYER_BUFFERS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static WGL_GET_CURRENT_DC: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static HOOKS_READY: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "runtime-diagnostics")]
static D3D9_SEEN: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "runtime-diagnostics")]
static OPENGL_SEEN: AtomicBool = AtomicBool::new(false);
static SYSTEM_DXGI: OnceLock<usize> = OnceLock::new();
static SYSTEM_D3D8: OnceLock<usize> = OnceLock::new();
static SYSTEM_D3D9: OnceLock<usize> = OnceLock::new();
static DXGI_SOURCE: OnceLock<FrameSource> = OnceLock::new();
static STARTUP: OnceLock<RuntimeReporter> = OnceLock::new();

// Only the startup worker opens the progress channel. A missing channel
// must never prevent the renderer from starting its normal frame stream.
fn progress(status: RuntimeStatus) {
    if let Some(reporter) = STARTUP.get() {
        reporter.set(status);
    }
}

fn finish_startup() {
    if let Some(reporter) = STARTUP.get() {
        reporter.finish();
    }
}

#[cfg(feature = "runtime-diagnostics")]
fn diagnostic(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let Some(path) = std::env::var_os("BUTTERCAP_RUNTIME_HOOK_LOG") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{args}");
    }
}

macro_rules! hook_trace {
    ($($arg:tt)*) => {
        #[cfg(feature = "runtime-diagnostics")]
        diagnostic(format_args!($($arg)*));
    };
}

mod directdraw;
mod display;
mod pacing;
mod surface;
use surface::Target;
// Keep the SDK ABI and primary-swapchain rules identical to the optional
// ReShade add-on. Only the add-on DLL exports AddonInit and AddonUninit.
#[path = "../../addon/src/primary.rs"]
mod primary;
#[path = "../../addon/src/reshade.rs"]
mod reshade;
mod reshade_runtime;

fn trace_first_api_frame(source: FrameSource) {
    #[cfg(feature = "runtime-diagnostics")]
    match source {
        FrameSource::D3d9Injection if !D3D9_SEEN.swap(true, Ordering::Relaxed) => {
            hook_trace!("D3D9 first presentation entered");
        }
        FrameSource::OpenGlInjection if !OPENGL_SEEN.swap(true, Ordering::Relaxed) => {
            hook_trace!("OpenGL first presentation entered");
        }
        _ => {}
    }
    #[cfg(not(feature = "runtime-diagnostics"))]
    let _ = source;
}

#[repr(C)]
struct SwapChainDesc {
    width: u32,
    height: u32,
    refresh_numerator: u32,
    refresh_denominator: u32,
    format: u32,
    scanline_ordering: u32,
    scaling: u32,
    sample_count: u32,
    sample_quality: u32,
    buffer_usage: u32,
    buffer_count: u32,
    output_window: HWND,
    windowed: i32,
    swap_effect: u32,
    flags: u32,
}

#[repr(C)]
struct D3d8PresentParameters {
    back_buffer_width: u32,
    back_buffer_height: u32,
    back_buffer_format: u32,
    back_buffer_count: u32,
    multi_sample_type: u32,
    swap_effect: u32,
    device_window: HWND,
    windowed: i32,
    enable_auto_depth_stencil: i32,
    auto_depth_stencil_format: u32,
    flags: u32,
    full_screen_refresh_rate: u32,
    full_screen_presentation_interval: u32,
}

#[repr(C)]
struct D3d9PresentParameters {
    back_buffer_width: u32,
    back_buffer_height: u32,
    back_buffer_format: u32,
    back_buffer_count: u32,
    multi_sample_type: u32,
    multi_sample_quality: u32,
    swap_effect: u32,
    device_window: HWND,
    windowed: i32,
    enable_auto_depth_stencil: i32,
    auto_depth_stencil_format: u32,
    flags: u32,
    full_screen_refresh_rate: u32,
    presentation_interval: u32,
}

const _: () = assert!(
    std::mem::size_of::<D3d9PresentParameters>()
        == if std::mem::size_of::<usize>() == 8 {
            64
        } else {
            56
        }
);

struct D3d9Methods {
    present: *mut c_void,
    swap_chain_present: *mut c_void,
    present_ex_base: *mut c_void,
    swap_chain_ex_present: *mut c_void,
    present_ex: *mut c_void,
}

type CreateDeviceAndSwapChain = unsafe extern "system" fn(
    *mut c_void,
    i32,
    HMODULE,
    u32,
    *const i32,
    u32,
    u32,
    *const SwapChainDesc,
    *mut *mut c_void,
    *mut *mut c_void,
    *mut i32,
    *mut *mut c_void,
) -> i32;
type Direct3DCreate8 = unsafe extern "system" fn(u32) -> *mut c_void;
type Direct3DCreate9 = unsafe extern "system" fn(u32) -> *mut c_void;
type Direct3DCreate9Ex = unsafe extern "system" fn(u32, *mut *mut c_void) -> i32;
type CreateDevice8 = unsafe extern "system" fn(
    *mut c_void,
    u32,
    u32,
    HWND,
    u32,
    *mut D3d8PresentParameters,
    *mut *mut c_void,
) -> i32;
type CreateDevice9 = unsafe extern "system" fn(
    *mut c_void,
    u32,
    u32,
    HWND,
    u32,
    *mut D3d9PresentParameters,
    *mut *mut c_void,
) -> i32;
type CreateDevice9Ex = unsafe extern "system" fn(
    *mut c_void,
    u32,
    u32,
    HWND,
    u32,
    *mut D3d9PresentParameters,
    *mut c_void,
    *mut *mut c_void,
) -> i32;
type GetSwapChain9 = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
type QueryInterface =
    unsafe extern "system" fn(*mut c_void, *const windows_sys::core::GUID, *mut *mut c_void) -> i32;
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

const IID_IDXGISWAPCHAIN1: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0x790a45f7,
    data2: 0x0d42,
    data3: 0x4876,
    data4: [0x98, 0x3a, 0x0a, 0x55, 0xcf, 0xe6, 0xf4, 0xaa],
};

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

unsafe fn method(object: *mut c_void, index: usize) -> *const c_void {
    // SAFETY: The probe only calls this for a successful COM object whose
    // vtable is supplied by its graphics runtime.
    unsafe { *(*(object as *const *const *const c_void)).add(index) }
}

unsafe fn release(object: *mut c_void) {
    if !object.is_null() {
        // SAFETY: The object was returned by a COM factory and index 2 is the
        // standard IUnknown::Release slot.
        let function: Release = unsafe { std::mem::transmute(method(object, 2)) };
        unsafe { function(object) };
    }
}

unsafe fn system_library(name: &str) -> Option<HMODULE> {
    let mut path = [0u16; 32768];
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    let suffix: Vec<u16> = format!("\\{name}\0").encode_utf16().collect();
    if length == 0 || length + suffix.len() > path.len() {
        return None;
    }
    path[length..length + suffix.len()].copy_from_slice(&suffix);
    // SAFETY: The path is the Windows system directory plus a fixed DLL name.
    let module = unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    (!module.is_null()).then_some(module)
}

unsafe fn system_dxgi() -> Option<HMODULE> {
    if let Some(&module) = SYSTEM_DXGI.get() {
        return Some(module as HMODULE);
    }
    let module = unsafe { system_library("dxgi.dll") }?;
    let _ = SYSTEM_DXGI.set(module as usize);
    Some(SYSTEM_DXGI.get().copied().unwrap_or(module as usize) as HMODULE)
}

unsafe fn system_d3d8() -> Option<HMODULE> {
    if let Some(&module) = SYSTEM_D3D8.get() {
        return Some(module as HMODULE);
    }
    let module = unsafe { system_library("d3d8.dll") }?;
    let _ = SYSTEM_D3D8.set(module as usize);
    Some(SYSTEM_D3D8.get().copied().unwrap_or(module as usize) as HMODULE)
}

unsafe fn system_d3d9() -> Option<HMODULE> {
    if let Some(&module) = SYSTEM_D3D9.get() {
        return Some(module as HMODULE);
    }
    let module = unsafe { system_library("d3d9.dll") }?;
    let _ = SYSTEM_D3D9.set(module as usize);
    Some(SYSTEM_D3D9.get().copied().unwrap_or(module as usize) as HMODULE)
}

unsafe fn export(name: &CStr) -> Option<*mut c_void> {
    let module = unsafe { system_dxgi() }?;
    // SAFETY: `module` is a live system module and the name is NUL terminated.
    unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|function| function as *mut c_void)
}

// A caller reads S_OK as an object it can use. Report a missing export instead.
const E_FAIL: usize = 0x8000_4005;

macro_rules! forward {
    ($name:ident ($($arg:ident : $ty:ty),* $(,)?) => $export:literal) => {
        forward!($name($($arg : $ty),*) => $export, missing 0);
    };
    ($name:ident ($($arg:ident : $ty:ty),* $(,)?) => $export:literal, missing $missing:expr) => {
        #[unsafe(no_mangle)]
        #[allow(clippy::missing_safety_doc)]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> usize {
            let name = unsafe {
                CStr::from_bytes_with_nul_unchecked(concat!($export, "\0").as_bytes())
            };
            let Some(address) = (unsafe { export(name) }) else {
                return $missing;
            };
            // SAFETY: This wrapper has the exact argument count and Windows
            // ABI of the corresponding dxgi.dll export.
            let function: unsafe extern "system" fn($($ty),*) -> usize =
                unsafe { std::mem::transmute(address) };
            unsafe { function($($arg),*) }
        }
    };
}

// Keep the normal dxgi.dll import surface. These wrappers deliberately do no
// graphics work; they only forward to the system module loaded by full path.
forward!(ApplyCompatResolutionQuirking(first: *mut u32, second: *mut u32) => "ApplyCompatResolutionQuirking");
forward!(CompatString(key: *const u8, size: *mut u32, value: *mut u8, flags: u32) => "CompatString");
forward!(CompatValue(key: *const u8, value: *mut u64) => "CompatValue");
forward!(DXGIDumpJournal(journal: *mut c_void) => "DXGIDumpJournal");
forward!(PIXBeginCapture(flags: u32, parameters: *mut c_void) => "PIXBeginCapture");
forward!(PIXEndCapture(discard: i32) => "PIXEndCapture");
forward!(PIXGetCaptureState() => "PIXGetCaptureState");
forward!(SetAppCompatStringPointer(size: usize, value: *const u8) => "SetAppCompatStringPointer");
forward!(UpdateHMDEmulationStatus(enabled: u32) => "UpdateHMDEmulationStatus");
forward!(CreateDXGIFactory(riid: *const c_void, factory: *mut *mut c_void) => "CreateDXGIFactory", missing E_FAIL);
forward!(CreateDXGIFactory1(riid: *const c_void, factory: *mut *mut c_void) => "CreateDXGIFactory1", missing E_FAIL);
forward!(CreateDXGIFactory2(flags: u32, riid: *const c_void, factory: *mut *mut c_void) => "CreateDXGIFactory2", missing E_FAIL);
forward!(DXGID3D10CreateDevice(a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) => "DXGID3D10CreateDevice", missing E_FAIL);
forward!(DXGID3D10CreateLayeredDevice(a: usize, b: usize, c: usize, d: usize, e: usize) => "DXGID3D10CreateLayeredDevice", missing E_FAIL);
forward!(DXGID3D10GetLayeredDeviceSize(a: usize, b: usize) => "DXGID3D10GetLayeredDeviceSize");
forward!(DXGID3D10RegisterLayers(a: usize, b: usize) => "DXGID3D10RegisterLayers");
forward!(DXGIDeclareAdapterRemovalSupport() => "DXGIDeclareAdapterRemovalSupport");
forward!(DXGIDisableVBlankVirtualization() => "DXGIDisableVBlankVirtualization");
forward!(DXGIGetDebugInterface1(flags: u32, riid: *const c_void, output: *mut *mut c_void) => "DXGIGetDebugInterface1", missing E_FAIL);
forward!(DXGIReportAdapterConfiguration(configuration: *mut c_void) => "DXGIReportAdapterConfiguration");

unsafe extern "system" fn present_detour(this: *mut c_void, sync: u32, flags: u32) -> i32 {
    let original = PRESENT.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    // SAFETY: MinHook provided a trampoline with this exact IDXGISwapChain
    // method signature before enabling the detour.
    let original: PresentFn = unsafe { std::mem::transmute(original) };
    // SAFETY: Present lends a live swap chain for this call.
    let chain = unsafe { IDXGISwapChain::from_raw_borrowed(&this) };
    on_present(Frame::Dxgi(flags), Target::Dxgi(chain), || unsafe {
        original(this, sync, flags)
    })
}

unsafe extern "system" fn present1_detour(
    this: *mut c_void,
    sync: u32,
    flags: u32,
    parameters: *const c_void,
) -> i32 {
    let original = PRESENT1.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    // SAFETY: MinHook provided a trampoline with this exact IDXGISwapChain1
    // method signature before enabling the detour.
    let original: Present1Fn = unsafe { std::mem::transmute(original) };
    // SAFETY: IDXGISwapChain1 inherits IDXGISwapChain.
    let chain = unsafe { IDXGISwapChain::from_raw_borrowed(&this) };
    on_present(Frame::Dxgi(flags), Target::Dxgi(chain), || unsafe {
        original(this, sync, flags, parameters)
    })
}

unsafe extern "system" fn present9_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
) -> i32 {
    trace_first_api_frame(FrameSource::D3d9Injection);
    let original = PRESENT9.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present9Fn = unsafe { std::mem::transmute(original) };
    let target = Target::Device9(this, source, window);
    on_present(Frame::D3d9(0), target, || unsafe {
        original(this, source, destination, window, dirty)
    })
}

unsafe extern "system" fn present9_chain_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
    flags: u32,
) -> i32 {
    trace_first_api_frame(FrameSource::D3d9Injection);
    let original = PRESENT9_CHAIN.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present9FlagsFn = unsafe { std::mem::transmute(original) };
    let target = Target::Chain9(this, source, window);
    on_present(Frame::D3d9(flags), target, || unsafe {
        original(this, source, destination, window, dirty, flags)
    })
}

unsafe extern "system" fn present9_ex_base_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
) -> i32 {
    trace_first_api_frame(FrameSource::D3d9Injection);
    let original = PRESENT9_EX_BASE.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present9Fn = unsafe { std::mem::transmute(original) };
    let target = Target::Device9(this, source, window);
    on_present(Frame::D3d9(0), target, || unsafe {
        original(this, source, destination, window, dirty)
    })
}

unsafe extern "system" fn present9_ex_chain_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
    flags: u32,
) -> i32 {
    trace_first_api_frame(FrameSource::D3d9Injection);
    let original = PRESENT9_EX_CHAIN.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present9FlagsFn = unsafe { std::mem::transmute(original) };
    let target = Target::Chain9(this, source, window);
    on_present(Frame::D3d9(flags), target, || unsafe {
        original(this, source, destination, window, dirty, flags)
    })
}

unsafe extern "system" fn present9_ex_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
    flags: u32,
) -> i32 {
    trace_first_api_frame(FrameSource::D3d9Injection);
    let original = PRESENT9_EX.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present9FlagsFn = unsafe { std::mem::transmute(original) };
    let target = Target::Device9(this, source, window);
    on_present(Frame::D3d9(flags), target, || unsafe {
        original(this, source, destination, window, dirty, flags)
    })
}

fn is_current_gl_dc(dc: *mut c_void) -> bool {
    if dc.is_null() {
        return false;
    }
    let function = WGL_GET_CURRENT_DC.load(Ordering::Acquire);
    if function.is_null() {
        return false;
    }
    let current_dc: GetCurrentDcFn = unsafe { std::mem::transmute(function) };
    unsafe { current_dc() == dc }
}

unsafe extern "system" fn swap_buffers_detour(dc: *mut c_void) -> i32 {
    trace_first_api_frame(FrameSource::OpenGlInjection);
    let original = SWAP_BUFFERS.load(Ordering::Acquire);
    if original.is_null() {
        return 0;
    }
    let original: SwapBuffersFn = unsafe { std::mem::transmute(original) };
    if !is_current_gl_dc(dc) {
        return unsafe { original(dc) };
    }
    on_present(Frame::OpenGl, Target::OpenGl(dc), || unsafe {
        original(dc)
    })
}

unsafe extern "system" fn swap_layer_buffers_detour(dc: *mut c_void, planes: u32) -> i32 {
    trace_first_api_frame(FrameSource::OpenGlInjection);
    let original = SWAP_LAYER_BUFFERS.load(Ordering::Acquire);
    if original.is_null() {
        return 0;
    }
    let original: SwapLayerBuffersFn = unsafe { std::mem::transmute(original) };
    if planes & WGL_LAYER_SWAP_MAIN_PLANE == 0 || !is_current_gl_dc(dc) {
        return unsafe { original(dc, planes) };
    }
    on_present(Frame::OpenGl, Target::OpenGl(dc), || unsafe {
        original(dc, planes)
    })
}

unsafe extern "system" fn present8_detour(
    this: *mut c_void,
    source: *const c_void,
    destination: *const c_void,
    window: HWND,
    dirty: *const c_void,
) -> i32 {
    let original = PRESENT8.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: Present8Fn = unsafe { std::mem::transmute(original) };
    on_present(Frame::D3d8Present, Target::Only, || unsafe {
        original(this, source, destination, window, dirty)
    })
}

unsafe extern "system" fn end_scene8_detour(this: *mut c_void) -> i32 {
    let original = END_SCENE8.load(Ordering::Acquire);
    if original.is_null() {
        return -1;
    }
    let original: EndScene8Fn = unsafe { std::mem::transmute(original) };
    on_present(Frame::D3d8EndScene, Target::Only, || unsafe {
        original(this)
    })
}

unsafe fn module_offset(address: *const c_void, module: HMODULE) -> Option<u32> {
    let mut owner: HMODULE = null_mut();
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address.cast(),
            &mut owner,
        )
    } != 0;
    (found && owner == module).then(|| (address as usize - module as usize) as u32)
}

unsafe fn probe(failure: &mut RuntimeStatus) -> Option<(u32, u32)> {
    *failure = RuntimeStatus::DxgiSurfaceUnavailable;
    let module = unsafe { system_dxgi() }?;
    let d3d11 = unsafe { system_library("d3d11.dll") }?;
    let create =
        unsafe { GetProcAddress(d3d11, c"D3D11CreateDeviceAndSwapChain".as_ptr().cast()) }?;
    let create: CreateDeviceAndSwapChain = unsafe { std::mem::transmute(create) };
    let window = unsafe {
        CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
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
        )
    };
    if window.is_null() {
        return None;
    }
    let descriptor = SwapChainDesc {
        width: 8,
        height: 8,
        refresh_numerator: 0,
        refresh_denominator: 0,
        format: DXGI_FORMAT_R8G8B8A8_UNORM,
        scanline_ordering: 0,
        scaling: 0,
        sample_count: 1,
        sample_quality: 0,
        buffer_usage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        buffer_count: 1,
        output_window: window,
        windowed: 1,
        swap_effect: 0,
        flags: 0,
    };
    let mut result = None;
    for driver in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
        let (mut chain, mut device, mut context) = (null_mut(), null_mut(), null_mut());
        // Prefer a double-buffered flip surface for modern Windows games.
        // Older DXGI implementations may only support a blit-model surface.
        if let Some(surface) = unsafe { display::flip_surface(d3d11, driver, window) } {
            chain = surface.into_raw();
        } else {
            let hr = unsafe {
                create(
                    null_mut(),
                    driver,
                    null_mut(),
                    0,
                    null(),
                    0,
                    D3D11_SDK_VERSION,
                    &descriptor,
                    &mut chain,
                    &mut device,
                    null_mut(),
                    &mut context,
                )
            };
            if hr < 0 {
                unsafe {
                    release(chain);
                    release(context);
                    release(device);
                }
                continue;
            }
        }
        // SAFETY: Both constructors return a private, owned IDXGISwapChain.
        // Retain it until the optional native reference has been released.
        if let Some(surface) = unsafe { IDXGISwapChain::from_raw_borrowed(&chain) } {
            *failure = RuntimeStatus::DxgiIncompatible;
            let native = display::native_surface(surface);
            let chain = native.as_ref().unwrap_or(surface).as_raw();
            let present = unsafe { module_offset(method(chain, VTABLE_PRESENT), module) };
            let mut chain1 = null_mut();
            let query: QueryInterface = unsafe { std::mem::transmute(method(chain, 0)) };
            let mut present1 = 0;
            if unsafe { query(chain, &IID_IDXGISWAPCHAIN1, &mut chain1) } >= 0 && !chain1.is_null()
            {
                present1 =
                    unsafe { module_offset(method(chain1, VTABLE_PRESENT1), module).unwrap_or(0) };
                unsafe { release(chain1) };
            }
            if let Some(present) = present {
                result = Some((present, present1));
            }
        }
        unsafe {
            release(chain);
            release(context);
            release(device);
        }
        if result.is_some() {
            break;
        }
    }
    unsafe { DestroyWindow(window) };
    result
}

unsafe fn probe_d3d8_once() -> Option<(*mut c_void, *mut c_void)> {
    let module = unsafe { system_d3d8() }?;
    let create = unsafe { GetProcAddress(module, c"Direct3DCreate8".as_ptr().cast()) }?;
    let create: Direct3DCreate8 = unsafe { std::mem::transmute(create) };
    let window = unsafe {
        CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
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
        )
    };
    if window.is_null() {
        return None;
    }
    let d3d = unsafe { create(D3D8_SDK_VERSION) };
    if d3d.is_null() {
        unsafe { DestroyWindow(window) };
        return None;
    }
    let create_device: CreateDevice8 =
        unsafe { std::mem::transmute(method(d3d, VTABLE_D3D8_CREATE_DEVICE)) };
    let mut parameters = D3d8PresentParameters {
        back_buffer_width: 8,
        back_buffer_height: 8,
        back_buffer_format: D3DFMT_X8R8G8B8,
        back_buffer_count: 1,
        multi_sample_type: 0,
        swap_effect: D3DSWAPEFFECT_DISCARD,
        device_window: window,
        windowed: 1,
        enable_auto_depth_stencil: 0,
        auto_depth_stencil_format: 0,
        flags: 0,
        full_screen_refresh_rate: 0,
        full_screen_presentation_interval: 0,
    };
    let mut device = null_mut();
    let result = unsafe {
        create_device(
            d3d,
            0,
            D3DDEVTYPE_HAL,
            window,
            D3DCREATE_SOFTWARE_VERTEXPROCESSING,
            &mut parameters,
            &mut device,
        )
    };
    let methods = if result >= 0 && !device.is_null() {
        let present = unsafe { method(device, VTABLE_D3D8_PRESENT) }.cast_mut();
        let end_scene = unsafe { method(device, VTABLE_D3D8_END_SCENE) }.cast_mut();
        Some((present, end_scene))
    } else {
        None
    };
    unsafe {
        release(device);
        release(d3d);
        DestroyWindow(window);
    }
    methods
}

unsafe fn probe_d3d8() -> Option<(*mut c_void, *mut c_void)> {
    // Injection can happen while the target is still bringing up its window
    // station. Retry the self-contained probe briefly so a transient USER32
    // or D3D8 initialization failure does not turn into a false unsupported
    // result. This does not touch the target's device or presentation state.
    for _ in 0..20 {
        if let Some(methods) = unsafe { probe_d3d8_once() } {
            return Some(methods);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

fn d3d9_parameters(window: HWND) -> D3d9PresentParameters {
    D3d9PresentParameters {
        back_buffer_width: 16,
        back_buffer_height: 16,
        // D3DFMT_UNKNOWN is required for a windowed device on some drivers.
        back_buffer_format: 0,
        back_buffer_count: 1,
        multi_sample_type: 0,
        multi_sample_quality: 0,
        swap_effect: D3DSWAPEFFECT_DISCARD,
        device_window: window,
        windowed: 1,
        enable_auto_depth_stencil: 0,
        auto_depth_stencil_format: 0,
        flags: 0,
        full_screen_refresh_rate: 0,
        presentation_interval: 0,
    }
}

unsafe fn probe_d3d9_once() -> Option<D3d9Methods> {
    let module = unsafe { system_d3d9() }?;
    let create = unsafe { GetProcAddress(module, c"Direct3DCreate9".as_ptr().cast()) }?;
    let create: Direct3DCreate9 = unsafe { std::mem::transmute(create) };
    let window = unsafe {
        CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            16,
            16,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if window.is_null() {
        hook_trace!("D3D9 probe: hidden-window creation failed");
        return None;
    }

    let mut methods = D3d9Methods {
        present: null_mut(),
        swap_chain_present: null_mut(),
        present_ex_base: null_mut(),
        swap_chain_ex_present: null_mut(),
        present_ex: null_mut(),
    };
    let d3d = unsafe { create(D3D9_SDK_VERSION) };
    hook_trace!("D3D9 probe: Direct3DCreate9 returned {d3d:p}");
    if !d3d.is_null() {
        let create_device: CreateDevice9 =
            unsafe { std::mem::transmute(method(d3d, VTABLE_D3D9_CREATE_DEVICE)) };
        let mut parameters = d3d9_parameters(window);
        let mut device = null_mut();
        let result = unsafe {
            create_device(
                d3d,
                0,
                D3DDEVTYPE_HAL,
                window,
                D3DCREATE_SOFTWARE_VERTEXPROCESSING,
                &mut parameters,
                &mut device,
            )
        };
        hook_trace!("D3D9 probe: CreateDevice hr={result} device={device:p}");
        if result >= 0 && !device.is_null() {
            methods.present = unsafe { method(device, VTABLE_D3D9_PRESENT) }.cast_mut();
            let get_swap_chain: GetSwapChain9 =
                unsafe { std::mem::transmute(method(device, VTABLE_D3D9_GET_SWAP_CHAIN)) };
            let mut chain = null_mut();
            if unsafe { get_swap_chain(device, 0, &mut chain) } >= 0 && !chain.is_null() {
                methods.swap_chain_present =
                    unsafe { method(chain, VTABLE_D3D9_SWAP_CHAIN_PRESENT) }.cast_mut();
            }
            unsafe {
                release(chain);
                release(device);
            }
        }
        unsafe { release(d3d) };
    }

    if let Some(create_ex) = unsafe { GetProcAddress(module, c"Direct3DCreate9Ex".as_ptr().cast()) }
    {
        let create_ex: Direct3DCreate9Ex = unsafe { std::mem::transmute(create_ex) };
        let mut d3d_ex = null_mut();
        let result = unsafe { create_ex(D3D9_SDK_VERSION, &mut d3d_ex) };
        hook_trace!("D3D9Ex probe: Direct3DCreate9Ex hr={result} device={d3d_ex:p}");
        if result >= 0 && !d3d_ex.is_null() {
            let create_device: CreateDevice9Ex =
                unsafe { std::mem::transmute(method(d3d_ex, VTABLE_D3D9EX_CREATE_DEVICE)) };
            let mut parameters = d3d9_parameters(window);
            let mut device = null_mut();
            let result = unsafe {
                create_device(
                    d3d_ex,
                    0,
                    D3DDEVTYPE_HAL,
                    window,
                    D3DCREATE_SOFTWARE_VERTEXPROCESSING,
                    &mut parameters,
                    null_mut(),
                    &mut device,
                )
            };
            hook_trace!("D3D9Ex probe: CreateDeviceEx hr={result} device={device:p}");
            if result >= 0 && !device.is_null() {
                methods.present_ex_base = unsafe { method(device, VTABLE_D3D9_PRESENT) }.cast_mut();
                let get_swap_chain: GetSwapChain9 =
                    unsafe { std::mem::transmute(method(device, VTABLE_D3D9_GET_SWAP_CHAIN)) };
                let mut chain = null_mut();
                if unsafe { get_swap_chain(device, 0, &mut chain) } >= 0 && !chain.is_null() {
                    methods.swap_chain_ex_present =
                        unsafe { method(chain, VTABLE_D3D9_SWAP_CHAIN_PRESENT) }.cast_mut();
                }
                methods.present_ex = unsafe { method(device, VTABLE_D3D9EX_PRESENT) }.cast_mut();
                unsafe {
                    release(chain);
                    release(device);
                }
            }
            unsafe { release(d3d_ex) };
        }
    }

    unsafe { DestroyWindow(window) };
    (!methods.present.is_null()
        || !methods.swap_chain_present.is_null()
        || !methods.present_ex_base.is_null()
        || !methods.swap_chain_ex_present.is_null()
        || !methods.present_ex.is_null())
    .then_some(methods)
}

unsafe fn probe_d3d9() -> Option<D3d9Methods> {
    for _ in 0..20 {
        if let Some(methods) = unsafe { probe_d3d9_once() } {
            return Some(methods);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

unsafe fn install_hook(
    module: HMODULE,
    rva: u32,
    detour: *mut c_void,
    original: &AtomicPtr<c_void>,
) -> bool {
    let target = unsafe { module.cast::<u8>().add(rva as usize) }.cast::<c_void>();
    let trampoline = match unsafe { MinHook::create_hook(target, detour) } {
        Ok(trampoline) => trampoline,
        Err(_) => {
            return false;
        }
    };
    original.store(trampoline, Ordering::Release);
    match unsafe { MinHook::enable_hook(target) } {
        Ok(()) => true,
        Err(_) => false,
    }
}

unsafe fn install_address(
    target: *mut c_void,
    detour: *mut c_void,
    original: &AtomicPtr<c_void>,
) -> bool {
    hook_trace!("create hook target={target:p}");
    let trampoline = match unsafe { MinHook::create_hook(target, detour) } {
        Ok(trampoline) => trampoline,
        Err(_) => {
            hook_trace!("create failed target={target:p}");
            return false;
        }
    };
    original.store(trampoline, Ordering::Release);
    let enabled = unsafe { MinHook::enable_hook(target) }.is_ok();
    hook_trace!("enable target={target:p} result={enabled}");
    enabled
}

unsafe fn install_d3d9(methods: D3d9Methods) -> bool {
    hook_trace!(
        "D3D9 probe: device={:p} chain={:p} ex-device={:p} ex-chain={:p} PresentEx={:p}",
        methods.present,
        methods.swap_chain_present,
        methods.present_ex_base,
        methods.swap_chain_ex_present,
        methods.present_ex
    );
    let mut installed = false;
    if !methods.present.is_null() {
        installed |=
            unsafe { install_address(methods.present, present9_detour as *mut c_void, &PRESENT9) };
    }
    if !methods.swap_chain_present.is_null() {
        installed |= unsafe {
            install_address(
                methods.swap_chain_present,
                present9_chain_detour as *mut c_void,
                &PRESENT9_CHAIN,
            )
        };
    }
    if !methods.present_ex_base.is_null() {
        installed |= unsafe {
            install_address(
                methods.present_ex_base,
                present9_ex_base_detour as *mut c_void,
                &PRESENT9_EX_BASE,
            )
        };
    }
    if !methods.swap_chain_ex_present.is_null() {
        installed |= unsafe {
            install_address(
                methods.swap_chain_ex_present,
                present9_ex_chain_detour as *mut c_void,
                &PRESENT9_EX_CHAIN,
            )
        };
    }
    if !methods.present_ex.is_null() {
        installed |= unsafe {
            install_address(
                methods.present_ex,
                present9_ex_detour as *mut c_void,
                &PRESENT9_EX,
            )
        };
    }
    hook_trace!("D3D9 hook installed={installed}");
    installed
}

unsafe fn install_opengl() -> bool {
    let Some(gdi) = (unsafe { system_library("gdi32.dll") }) else {
        hook_trace!("OpenGL: system gdi32 load failed");
        return false;
    };
    let Some(opengl) = (unsafe { system_library("opengl32.dll") }) else {
        hook_trace!("OpenGL: system opengl32 load failed");
        return false;
    };
    let swap_buffers = unsafe { GetProcAddress(gdi, c"SwapBuffers".as_ptr().cast()) }
        .map(|function| function as *mut c_void);
    let swap_layer_buffers =
        unsafe { GetProcAddress(opengl, c"wglSwapLayerBuffers".as_ptr().cast()) }
            .map(|function| function as *mut c_void);
    let current_dc = unsafe { GetProcAddress(opengl, c"wglGetCurrentDC".as_ptr().cast()) }
        .map(|function| function as *mut c_void);
    let Some(current_dc) = current_dc else {
        hook_trace!("OpenGL: wglGetCurrentDC not found");
        return false;
    };
    hook_trace!(
        "OpenGL exports: SwapBuffers={:p} wglSwapLayerBuffers={:p} wglGetCurrentDC={:p}",
        swap_buffers.unwrap_or(null_mut()),
        swap_layer_buffers.unwrap_or(null_mut()),
        current_dc
    );
    WGL_GET_CURRENT_DC.store(current_dc, Ordering::Release);

    let mut installed = false;
    if let Some(target) = swap_buffers {
        installed |=
            unsafe { install_address(target, swap_buffers_detour as *mut c_void, &SWAP_BUFFERS) };
    }
    if let Some(target) = swap_layer_buffers {
        installed |= unsafe {
            install_address(
                target,
                swap_layer_buffers_detour as *mut c_void,
                &SWAP_LAYER_BUFFERS,
            )
        };
    }
    hook_trace!("OpenGL hook installed={installed}");
    installed
}

unsafe fn source_for_module(module: HMODULE) -> FrameSource {
    let mut path = [0u16; 32_768];
    let length =
        unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    if length == 0 || length > path.len() {
        return FrameSource::DxgiInjection;
    }
    let module_path = OsString::from_wide(&path[..length]);
    let name = Path::new(&module_path).file_name().unwrap_or_default();
    if name.eq_ignore_ascii_case("dxgi.dll") {
        FrameSource::DxgiProxy
    } else {
        FrameSource::DxgiInjection
    }
}

unsafe extern "system" fn install(module: *mut c_void) -> u32 {
    // Construction occurs on the worker, never under the Windows loader lock.
    let module = module.cast();
    let source = unsafe { source_for_module(module) };
    hook_trace!("Install started module={module:p} source={source}");
    let _ = DXGI_SOURCE.set(source);
    if let Ok(reporter) = RuntimeReporter::new() {
        let _ = STARTUP.set(reporter);
    }

    // Don't let a test device displace a game-provided graphics library.
    // A managed proxy is itself the game's chosen local DXGI library.
    if source == FrameSource::DxgiInjection && !display::wait_for_local_renderers() {
        progress(RuntimeStatus::NoRenderer);
        return 1;
    }

    // ReShade may already own graphics dispatch. Never create competing
    // probe devices in that case, including when registration is refused.
    if source == FrameSource::DxgiInjection
        && let Some(registered) = unsafe { reshade_runtime::connect(module) }
    {
        hook_trace!("ReShade API 21 runtime registered={registered}");
        progress(if registered {
            RuntimeStatus::WaitingForFrames
        } else {
            RuntimeStatus::AddonDeclined
        });
        return u32::from(!registered);
    }

    // Resolve every target before enabling any detours. Probing D3D9 may
    // internally present through DXGI, and probe frames must not claim the
    // limiter source or start a session for a different API.
    let mut dxgi_failure = RuntimeStatus::DxgiSurfaceUnavailable;
    let dxgi_methods = unsafe { probe(&mut dxgi_failure) };
    let (d3d8_methods, d3d9_methods) = if source == FrameSource::DxgiInjection {
        // Creating the first D3D8 device can take seconds on 32-bit Windows.
        // Do not initialize this legacy runtime in an unrelated renderer.
        let d3d8 = if display::renderer_loaded("d3d8.dll") {
            unsafe { probe_d3d8() }
        } else {
            None
        };
        (d3d8, unsafe { probe_d3d9() })
    } else {
        (None, None)
    };

    let mut installed = source == FrameSource::DxgiInjection && unsafe { directdraw::install() };
    let mut dxgi_ready = false;
    if let Some(dxgi) = unsafe { system_dxgi() }
        && let Some((present, present1)) = dxgi_methods
    {
        dxgi_failure = RuntimeStatus::DxgiUnavailable;
        let hooked =
            unsafe { install_hook(dxgi, present, present_detour as *mut c_void, &PRESENT) };
        installed |= hooked;
        dxgi_ready = hooked;
        if hooked && present1 != 0 {
            let _ =
                unsafe { install_hook(dxgi, present1, present1_detour as *mut c_void, &PRESENT1) };
        }
    }
    if source == FrameSource::DxgiInjection {
        if let Some((present, end_scene)) = d3d8_methods {
            installed |=
                unsafe { install_address(present, present8_detour as *mut c_void, &PRESENT8) };
            installed |= unsafe {
                install_address(end_scene, end_scene8_detour as *mut c_void, &END_SCENE8)
            };
        }
        if let Some(methods) = d3d9_methods {
            installed |= unsafe { install_d3d9(methods) };
        } else {
            hook_trace!("D3D9 probe returned no device methods");
        }
        installed |= unsafe { install_opengl() };
    }
    progress(if !installed && source != FrameSource::DxgiProxy {
        RuntimeStatus::NoRenderer
    } else if !dxgi_ready {
        dxgi_failure
    } else {
        RuntimeStatus::WaitingForFrames
    });
    HOOKS_READY.store(true, Ordering::Release);
    hook_trace!("Install complete installed={installed}");
    u32::from(!installed)
}

/// # Safety
/// Called by the Windows loader. All graphics work is deferred to `install`
/// on a new thread after this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: The loader supplied this module handle and we do not need
        // per-thread attach notifications.
        unsafe { DisableThreadLibraryCalls(module) };
        let mut pinned: HMODULE = null_mut();
        // SAFETY: Pinning prevents a game from unloading the detour while it
        // is active. The address identifies this module.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                DllMain as *const u16,
                &mut pinned,
            )
        };
        // SAFETY: The worker does not touch loader-owned state until after
        // DllMain returns. Its handle is closed immediately after creation.
        let thread =
            unsafe { CreateThread(null(), 0, Some(install), module.cast(), 0, null_mut()) };
        if !thread.is_null() {
            unsafe { CloseHandle(thread) };
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{mem::offset_of, sync::Mutex};
    use windows::Win32::Graphics::{
        Direct3D9::{
            IDirect3D9_Vtbl, IDirect3D9Ex_Vtbl, IDirect3DDevice9_Vtbl, IDirect3DDevice9Ex_Vtbl,
            IDirect3DSwapChain9_Vtbl,
        },
        Dxgi::{IDXGISwapChain_Vtbl, IDXGISwapChain1_Vtbl},
    };

    // HOOKS_READY belongs to the whole process. Only one test may set it or
    // call a detour at a time.
    pub(crate) static HOOKS: Mutex<()> = Mutex::new(());

    unsafe extern "system" fn echo_flags(
        _: *mut c_void,
        _: *const c_void,
        _: *const c_void,
        _: HWND,
        _: *const c_void,
        flags: u32,
    ) -> i32 {
        flags as i32
    }

    #[test]
    fn d3d9_swap_chains_forward_the_full_flags_argument_and_result() {
        let _hooks = HOOKS.lock().unwrap_or_else(|e| e.into_inner());
        let calls: [(Present9FlagsFn, &AtomicPtr<c_void>); 3] = [
            (present9_chain_detour, &PRESENT9_CHAIN),
            (present9_ex_chain_detour, &PRESENT9_EX_CHAIN),
            (present9_ex_detour, &PRESENT9_EX),
        ];
        for (call, slot) in calls {
            let original: Present9FlagsFn = echo_flags;
            slot.store(original as *mut c_void, Ordering::Release);
            for flags in [0, 1, 2, 0x8123_4567] {
                // SAFETY: The test only calls echo_flags, which ignores all pointers.
                let status = unsafe { call(null_mut(), null(), null(), null_mut(), null(), flags) };
                assert_eq!(status, flags as i32);
            }
            slot.store(null_mut(), Ordering::Release);
        }
    }

    #[test]
    fn methods_are_read_from_the_slots_the_sdk_declares() {
        macro_rules! slot {
            ($table:ty, $($field:ident).+) => {
                offset_of!($table, $($field).+) / size_of::<usize>()
            };
        }
        assert_eq!(slot!(IDXGISwapChain_Vtbl, Present), VTABLE_PRESENT);
        assert_eq!(slot!(IDXGISwapChain1_Vtbl, Present1), VTABLE_PRESENT1);
        assert_eq!(
            slot!(IDirect3D9_Vtbl, CreateDevice),
            VTABLE_D3D9_CREATE_DEVICE
        );
        assert_eq!(
            slot!(IDirect3D9Ex_Vtbl, CreateDeviceEx),
            VTABLE_D3D9EX_CREATE_DEVICE
        );
        assert_eq!(slot!(IDirect3DDevice9_Vtbl, Present), VTABLE_D3D9_PRESENT);
        assert_eq!(
            slot!(IDirect3DDevice9_Vtbl, GetSwapChain),
            VTABLE_D3D9_GET_SWAP_CHAIN
        );
        assert_eq!(
            slot!(IDirect3DDevice9Ex_Vtbl, PresentEx),
            VTABLE_D3D9EX_PRESENT
        );
        assert_eq!(
            slot!(IDirect3DSwapChain9_Vtbl, Present),
            VTABLE_D3D9_SWAP_CHAIN_PRESENT
        );
        assert_eq!(
            slot!(IDirect3DSwapChain9_Vtbl, GetPresentParameters),
            VTABLE_D3D9_SWAP_CHAIN_PARAMETERS
        );
    }

    forward!(ButterCapTestMissing(factory: *mut *mut c_void) => "ButterCapTestMissing", missing E_FAIL);

    #[test]
    fn forwarded_exports_keep_their_arguments_and_report_a_missing_one() {
        let mut factory = null_mut();
        // SAFETY: These system functions only read their own arguments. A wrong
        // argument count would corrupt the stack of a 32-bit caller.
        unsafe {
            for discard in [0, 1] {
                assert_eq!(PIXEndCapture(discard), 0);
            }
            let missing = ButterCapTestMissing(&mut factory) as i32;
            assert!(missing < 0 && factory.is_null());
            let iid = windows::Win32::Graphics::Dxgi::IDXGIFactory1::IID;
            let status = CreateDXGIFactory1((&raw const iid).cast(), &mut factory) as i32;
            assert!(status >= 0 && !factory.is_null());
            release(factory);
        }
    }
}
