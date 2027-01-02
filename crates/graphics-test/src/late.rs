//! A renderer that opens its graphics DLLs by name only after some start-up
//! work, as many engines do. Nothing here may import them, so that a hook
//! loaded at launch runs before the program has chosen its own copies.
#![windows_subsystem = "windows"]

use buttercap_graphics_test::{HEIGHT, TestResult, WIDTH, frames, run};
use std::ffi::{CStr, c_void};
use std::process::ExitCode;
use std::ptr::null;
use std::time::Duration;
use windows::Win32::Foundation::{FARPROC, HMODULE, HWND, TRUE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D9::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::{Common::*, *};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{Interface, PCSTR, PCWSTR, w};

fn main() -> ExitCode {
    let name = std::env::args().nth(1).unwrap_or_default();
    // The compatibility runner passes the delay, so both agree on its length.
    let delay = std::env::args()
        .nth(3)
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(3_000);
    std::thread::sleep(Duration::from_millis(delay));
    run(&format!("Late {name}"), |window| match name.as_str() {
        "Direct3D9" => nine(window),
        "Direct3D11" => eleven(window),
        _ => Err("Expected Direct3D9 or Direct3D11".into()),
    })
}

/// Load a DLL with the normal search order, which prefers a copy beside the EXE.
///
/// # Safety
/// The caller must convert the export to its documented signature.
unsafe fn export(dll: PCWSTR, name: &CStr) -> Result<FARPROC, Box<dyn std::error::Error>> {
    // SAFETY: Both names are NUL-terminated constants from this file.
    unsafe {
        let module = LoadLibraryW(dll)?;
        let entry = GetProcAddress(module, PCSTR(name.as_ptr().cast()));
        entry.ok_or("The graphics DLL lacks its create function")?;
        Ok(entry)
    }
}

fn nine(window: HWND) -> TestResult {
    type Create = unsafe extern "system" fn(u32) -> *mut c_void;
    // SAFETY: The signature matches Direct3DCreate9. Every COM object belongs
    // to this thread, and the harness keeps the window alive until they drop.
    unsafe {
        let create: Option<Create> =
            std::mem::transmute(export(w!("d3d9.dll"), c"Direct3DCreate9")?);
        let raw = create.ok_or("No Direct3D 9 entry point")?(D3D_SDK_VERSION);
        if raw.is_null() {
            return Err("No Direct3D 9 runtime".into());
        }
        let api = IDirect3D9::from_raw(raw);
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
            let colour = 0xff30_70c0 | (phase * 60.) as u32;
            device.Clear(0, null(), D3DCLEAR_TARGET as u32, colour, 1., 0)?;
            device.Present(null(), null(), HWND::default(), null())?;
            Ok(())
        })
    }
}

fn eleven(window: HWND) -> TestResult {
    // SAFETY: The bindings declare this type for D3D11CreateDeviceAndSwapChain.
    // Every COM object belongs to this thread and drops before the window.
    unsafe {
        // Engines usually open dxgi.dll for its factory first. Once a copy is
        // mapped, Direct3D 11 uses that one too.
        export(w!("dxgi.dll"), c"CreateDXGIFactory1")?;
        let create: PFN_D3D11_CREATE_DEVICE_AND_SWAP_CHAIN =
            std::mem::transmute(export(w!("d3d11.dll"), c"D3D11CreateDeviceAndSwapChain")?);
        let create = create.ok_or("No Direct3D 11 entry point")?;
        let desc = DXGI_SWAP_CHAIN_DESC {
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
        };
        let (mut chain, mut device, mut context) = (None, None, None);
        create(
            Default::default(),
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            0,
            null(),
            0,
            D3D11_SDK_VERSION,
            &desc,
            (&mut chain).into(),
            (&mut device).into(),
            std::ptr::null_mut(),
            (&mut context).into(),
        )
        .ok()?;
        let chain: IDXGISwapChain = chain.ok_or("No Direct3D 11 swap chain")?;
        let device: ID3D11Device = device.ok_or("No Direct3D 11 device")?;
        let context: ID3D11DeviceContext = context.ok_or("No Direct3D 11 context")?;
        let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
        let mut view = None;
        device.CreateRenderTargetView(&buffer, None, Some(&mut view))?;
        let view = view.ok_or("No Direct3D 11 render target")?;
        frames(window, |phase| {
            context.ClearRenderTargetView(&view, &[0.2, 0.45, 0.6 + 0.3 * phase, 1.]);
            chain.Present(0, DXGI_PRESENT::default()).ok()?;
            Ok(())
        })
    }
}
