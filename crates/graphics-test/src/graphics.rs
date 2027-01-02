#![windows_subsystem = "windows"]

use buttercap_graphics_test::{HEIGHT, TestResult, WIDTH, frames, frames_after, run, runtime_demo};
use buttercap_present::{DirectX, OpenGl};
use std::ffi::{OsString, c_void};
use std::mem::ManuallyDrop;
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, TRUE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D9::*;
use windows::Win32::Graphics::Direct3D10::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{Common::*, *};
use windows::Win32::Graphics::Gdi::{GetDC, HDC, ReleaseDC};
use windows::Win32::Graphics::OpenGL::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{Error, HRESULT, Interface, PCSTR, w};

// The standalone check opts into our own DLLs via a fixed test flag.
// A normal or legacy run never opens them. The clock in frames() remains
// independent and records actual returns from the presentation operations.
fn package() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()?
        .parent()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_owned)
        .ok_or_else(|| std::io::Error::other("Missing parent package"))
}
fn integrated() -> bool {
    opted_in(std::env::args_os().skip(1), runtime_demo())
}
fn opted_in(mut args: impl Iterator<Item = OsString>, demo: bool) -> bool {
    // With no arguments this is the integrated D3D12 desktop example.
    // Named renderers opt in separately so legacy and negative tests stay independent.
    // The runtime demo never does. Its folder has no ButterCap DLLs to open.
    !demo && (args.next().is_none() || args.next().is_some_and(|a| a == "--buttercap"))
}
fn directx(version: u32) -> std::io::Result<Option<DirectX>> {
    if !integrated() {
        return Ok(None);
    }
    // SAFETY: xtask places the trusted DLLs in its own test package.
    unsafe { DirectX::open(&package()?, version, 0).map(Some) }
}

fn main() -> ExitCode {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "Direct3D12".to_owned());
    let title = if runtime_demo() {
        format!("ButterCap Runtime Demo  ·  {name}")
    } else {
        name.clone()
    };
    run(&title, |window| match name.as_str() {
        "Direct3D8" => eight(window),
        "Direct3D9" => nine(window),
        "Direct3D10" => ten(window),
        "Direct3D11" => eleven(window),
        "Direct3D12" => twelve(window),
        "OpenGL" => opengl(window),
        _ => Err(
            "Expected Direct3D8, Direct3D9, Direct3D10, Direct3D11, Direct3D12 or OpenGL".into(),
        ),
    })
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
    fullscreen_refresh_rate: u32,
    fullscreen_presentation_interval: u32,
}

#[repr(C)]
struct D3d8Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct D3d8DisplayMode {
    width: u32,
    height: u32,
    refresh_rate: u32,
    format: u32,
}

struct D3d8Com(*mut c_void);

impl D3d8Com {
    fn new(pointer: *mut c_void) -> Option<Self> {
        (!pointer.is_null()).then_some(Self(pointer))
    }

    unsafe fn method(&self, index: usize) -> *const c_void {
        let table = unsafe { *(self.0 as *const *const *const c_void) };
        unsafe { *table.add(index) }
    }
}

impl Drop for D3d8Com {
    fn drop(&mut self) {
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        let release: Release = unsafe { std::mem::transmute(self.method(2)) };
        unsafe { release(self.0) };
    }
}

fn check_d3d8(result: i32, operation: &str) -> TestResult {
    if result < 0 {
        return Err(format!(
            "Direct3D 8 {operation} failed with HRESULT {:#010x}",
            result as u32
        )
        .into());
    }
    Ok(())
}

fn eight(window: HWND) -> TestResult {
    unsafe {
        // Direct3D 8 is deliberately late-bound: the Windows SDK bindings no
        // longer publish this legacy interface, but the system runtime does.
        let module = LoadLibraryW(w!("d3d8.dll"))?;
        let entry = GetProcAddress(module, PCSTR(c"Direct3DCreate8".as_ptr().cast()))
            .ok_or("No Direct3DCreate8 export in d3d8.dll")?;
        type Direct3DCreate8 = unsafe extern "system" fn(u32) -> *mut c_void;
        let create: Direct3DCreate8 = std::mem::transmute(entry);
        let api = D3d8Com::new(create(220)).ok_or("Direct3DCreate8 returned no interface")?;

        type GetAdapterDisplayMode =
            unsafe extern "system" fn(*mut c_void, u32, *mut D3d8DisplayMode) -> i32;
        let get_display_mode: GetAdapterDisplayMode = std::mem::transmute(api.method(8));
        let mut display = D3d8DisplayMode::default();
        check_d3d8(
            get_display_mode(api.0, 0, &mut display),
            "GetAdapterDisplayMode",
        )?;

        type CreateDevice = unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            HWND,
            u32,
            *mut D3d8PresentParameters,
            *mut *mut c_void,
        ) -> i32;
        let create_device: CreateDevice = std::mem::transmute(api.method(15));
        let mut parameters = D3d8PresentParameters {
            // D3D8 requires zero dimensions for a windowed unknown-format
            // back buffer; the runtime picks the client area's pixel size.
            back_buffer_width: 0,
            back_buffer_height: 0,
            back_buffer_format: display.format,
            back_buffer_count: 1,
            multi_sample_type: 0,
            swap_effect: 1,
            device_window: window,
            windowed: 1,
            enable_auto_depth_stencil: 0,
            auto_depth_stencil_format: 0,
            flags: 0,
            fullscreen_refresh_rate: 0,
            fullscreen_presentation_interval: 0,
        };
        let mut device = null_mut();
        check_d3d8(
            create_device(api.0, 0, 1, window, 0x20, &mut parameters, &mut device),
            "CreateDevice",
        )?;
        let device = D3d8Com::new(device).ok_or("Direct3D 8 returned no device")?;

        type Clear =
            unsafe extern "system" fn(*mut c_void, u32, *const D3d8Rect, u32, u32, f32, u32) -> i32;
        type Present = unsafe extern "system" fn(
            *mut c_void,
            *const c_void,
            *const c_void,
            HWND,
            *const c_void,
        ) -> i32;
        let clear: Clear = std::mem::transmute(device.method(36));
        let present: Present = std::mem::transmute(device.method(15));
        frames(window, |phase| {
            let blue = (phase * 70.) as u32;
            check_d3d8(
                clear(device.0, 0, null(), 1, 0xffd2_0000 | blue, 1., 0),
                "Clear",
            )?;
            check_d3d8(
                present(device.0, null(), null(), HWND::default(), null()),
                "Present",
            )?;
            Ok(())
        })
    }
}

fn nine(window: HWND) -> TestResult {
    unsafe {
        let mut presenter = directx(9)?;
        let api = Direct3DCreate9(D3D_SDK_VERSION).ok_or("No Direct3D 9 runtime")?;
        let mut params = D3DPRESENT_PARAMETERS {
            Windowed: TRUE,
            SwapEffect: D3DSWAPEFFECT_DISCARD,
            hDeviceWindow: window,
            PresentationInterval: D3DPRESENT_INTERVAL_IMMEDIATE as u32,
            ..Default::default()
        };
        let mut device = None;
        api.CreateDevice(
            0,
            D3DDEVTYPE_HAL,
            window,
            D3DCREATE_HARDWARE_VERTEXPROCESSING as u32,
            &mut params,
            &mut device,
        )?;
        let device = device.ok_or("No Direct3D 9 device")?;
        frames(window, |phase| {
            let colour = 0xffff_d200 | (60. + phase * 90.) as u32;
            device.Clear(0, null(), D3DCLEAR_TARGET as u32, colour, 1., 0)?;
            if let Some(dx) = &mut presenter {
                HRESULT(dx.present9(
                    device.as_raw(),
                    null(),
                    null(),
                    std::ptr::null_mut(),
                    null(),
                ))
                .ok()?;
            } else {
                device.Present(null(), null(), HWND::default(), null())?;
            }
            Ok(())
        })
    }
}

fn descriptor(window: HWND) -> DXGI_SWAP_CHAIN_DESC {
    DXGI_SWAP_CHAIN_DESC {
        BufferDesc: DXGI_MODE_DESC {
            Width: WIDTH,
            Height: HEIGHT,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ..Default::default()
        },
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        OutputWindow: window,
        Windowed: TRUE,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    }
}

fn colour(phase: f32) -> [f32; 4] {
    [1., 0.82, 0.2 + 0.35 * phase, 1.]
}

fn ten(window: HWND) -> TestResult {
    unsafe {
        let mut presenter = directx(10)?;
        let mut desc = descriptor(window);
        desc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
        let mut device = None;
        let mut chain = None;
        D3D10CreateDeviceAndSwapChain(
            None,
            D3D10_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            0,
            D3D10_SDK_VERSION,
            Some(&desc),
            Some(&mut chain),
            Some(&mut device),
        )?;
        let chain = chain.ok_or("No Direct3D 10 swap chain")?;
        let device = device.ok_or("No Direct3D 10 device")?;
        let buffer: ID3D10Texture2D = chain.GetBuffer(0)?;
        let mut view = None;
        device.CreateRenderTargetView(&buffer, None, Some(&mut view))?;
        let view = view.ok_or("No Direct3D 10 render target")?;
        frames(window, |phase| {
            device.ClearRenderTargetView(&view, &colour(phase));
            if let Some(dx) = &mut presenter {
                HRESULT(dx.present(chain.as_raw(), 0, 0)).ok()?;
            } else {
                chain.Present(0, DXGI_PRESENT::default()).ok()?;
            }
            Ok(())
        })
    }
}

fn eleven(window: HWND) -> TestResult {
    // Headless CI has no hardware GPU. Keep all ordinary fixtures on hardware.
    let driver = if std::env::args_os().nth(2).as_deref() == Some("--warp".as_ref()) {
        D3D_DRIVER_TYPE_WARP
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };
    unsafe {
        let mut presenter = directx(11)?;
        let desc = descriptor(window);
        let mut device = None;
        let mut chain = None;
        let mut context = None;
        D3D11CreateDeviceAndSwapChain(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG::default(),
            None,
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut chain),
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let chain: IDXGISwapChain1 = chain.ok_or("No Direct3D 11 swap chain")?.cast()?;
        let device = device.ok_or("No Direct3D 11 device")?;
        let context = context.ok_or("No Direct3D 11 context")?;
        let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
        let mut view = None;
        device.CreateRenderTargetView(&buffer, None, Some(&mut view))?;
        let view = view.ok_or("No Direct3D 11 render target")?;
        frames(window, |phase| {
            context.ClearRenderTargetView(&view, &colour(phase));
            let params = DXGI_PRESENT_PARAMETERS::default();
            if let Some(dx) = &mut presenter {
                HRESULT(dx.present1(chain.as_raw(), 0, 0, std::ptr::from_ref(&params).cast()))
                    .ok()?;
            } else {
                chain.Present1(0, DXGI_PRESENT::default(), &params).ok()?;
            }
            Ok(())
        })
    }
}

fn transition(
    list: &ID3D12GraphicsCommandList,
    buffer: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    let mut barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(buffer.clone())),
                Subresource: 0,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    unsafe {
        list.ResourceBarrier(std::slice::from_ref(&barrier));
        // The bindings can't drop a union member. We constructed Transition
        // with one owned COM reference and must release precisely that one.
        let entry = &mut *barrier.Anonymous.Transition;
        ManuallyDrop::drop(&mut entry.pResource);
    }
}

fn twelve(window: HWND) -> TestResult {
    unsafe {
        let mut presenter = directx(12)?;
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device)?;
        let device = device.ok_or("No Direct3D 12 device")?;
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let mut chain = None;
        factory
            .CreateSwapChain(&queue, &descriptor(window), &mut chain)
            .ok()?;
        let chain: IDXGISwapChain3 = chain.ok_or("No Direct3D 12 swap chain")?.cast()?;
        let heap_type = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: heap_type,
                NumDescriptors: 2,
                ..Default::default()
            })?;
        let stride = device.GetDescriptorHandleIncrementSize(heap_type) as usize;
        let first = heap.GetCPUDescriptorHandleForHeapStart();
        let mut targets = Vec::with_capacity(2);
        for index in 0..2 {
            let buffer: ID3D12Resource = chain.GetBuffer(index)?;
            let view = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: first.ptr + index as usize * stride,
            };
            device.CreateRenderTargetView(&buffer, None, view);
            targets.push((buffer, view));
        }
        let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(direct)?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, direct, &allocator, None)?;
        list.Close()?;
        let lists: [Option<ID3D12CommandList>; 1] = [Some(list.cast()?)];
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let mut sequence = 0;
        let delay = if std::env::args_os()
            .nth(2)
            .is_some_and(|a| a == "--delayed-frames")
        {
            Duration::from_secs(12)
        } else {
            Duration::ZERO
        };
        frames_after(window, delay, |phase| {
            let index = chain.GetCurrentBackBufferIndex() as usize;
            let (buffer, view) = targets.get(index).ok_or("Unexpected back buffer index")?;
            allocator.Reset()?;
            list.Reset(&allocator, None)?;
            transition(
                &list,
                buffer,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            );
            list.ClearRenderTargetView(*view, &colour(phase), None);
            transition(
                &list,
                buffer,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_PRESENT,
            );
            list.Close()?;
            queue.ExecuteCommandLists(&lists);
            let presented = if let Some(dx) = &mut presenter {
                HRESULT(dx.present(chain.as_raw(), 0, 0))
            } else {
                chain.Present(0, DXGI_PRESENT::default())
            };
            sequence += 1;
            queue.Signal(&fence, sequence)?;
            // A null event blocks until the GPU finishes this tiny frame.
            // Drain queued work even if presentation failed.
            fence.SetEventOnCompletion(sequence, HANDLE::default())?;
            presented.ok()?;
            Ok(())
        })
    }
}

struct GlContext {
    window: HWND,
    dc: HDC,
    gl: HGLRC,
}

impl Drop for GlContext {
    fn drop(&mut self) {
        unsafe {
            if !self.gl.is_invalid() {
                let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
                let _ = wglDeleteContext(self.gl);
            }
            ReleaseDC(Some(self.window), self.dc);
        }
    }
}

fn opengl(window: HWND) -> TestResult {
    unsafe {
        let dc = GetDC(Some(window));
        if dc.is_invalid() {
            return Err(Error::from_thread().into());
        }
        let mut context = GlContext {
            window,
            dc,
            gl: HGLRC::default(),
        };
        let format = PIXELFORMATDESCRIPTOR {
            nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            ..Default::default()
        };
        let index = ChoosePixelFormat(dc, &format);
        if index == 0 {
            return Err(Error::from_thread().into());
        }
        SetPixelFormat(dc, index, &format)?;
        context.gl = wglCreateContext(dc)?;
        wglMakeCurrent(dc, context.gl)?;
        let mut presenter = if integrated() {
            Some(OpenGl::open(&package()?, 0)?)
        } else {
            None
        };
        frames(window, |phase| {
            let [r, g, b, a] = colour(phase);
            glClearColor(r, g, b, a);
            glClear(GL_COLOR_BUFFER_BIT);
            if let Some(gl) = &mut presenter {
                gl.swap_buffers(dc.0)?;
            } else {
                SwapBuffers(dc)?;
            }
            Ok(())
        })
    }
}

#[test]
fn only_an_explicit_choice_or_the_desktop_example_opens_our_dlls() {
    let opted = |args: &[&str], demo| opted_in(args.iter().map(OsString::from), demo);
    assert!(opted(&[], false));
    assert!(opted(&["Direct3D11", "--buttercap"], false));
    assert!(!opted(&["Direct3D11"], false));
    assert!(!opted(&["Direct3D11", "--warp"], false));
    assert!(!opted(&["Direct3D11", "--compatibility"], false));
    // Opening a runtime demo without a renderer name must still draw.
    assert!(!opted(&[], true));
    assert!(!opted(&["Direct3D12"], true));
}
