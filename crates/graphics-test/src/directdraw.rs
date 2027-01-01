#![windows_subsystem = "windows"]
//! A bounded windowed renderer. Normal cooperation and a mandatory HWND
//! clipper constrain primary blits to the test window's visible client area.
use buttercap_graphics_test::{HEIGHT, TestResult, WIDTH, frames, run};
use std::{process::ExitCode, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::{DirectDraw::*, Gdi::ClientToScreen},
    },
    core::Interface,
};

fn main() -> ExitCode {
    run("DirectDraw", draw)
}

fn draw(window: HWND) -> TestResult {
    // SAFETY: All COM objects belong to this thread. The harness keeps the
    // window alive until all surfaces and the clipper have been released.
    unsafe {
        let mut raw = null_mut();
        DirectDrawCreateEx(null_mut(), &mut raw, &IDirectDraw7::IID, None)?;
        if raw.is_null() {
            return Err("No DirectDraw 7 device".into());
        }
        let device = IDirectDraw7::from_raw(raw);
        device.SetCooperativeLevel(window, DDSCL_NORMAL as u32)?;
        let mut clipper = None;
        device.CreateClipper(0, &mut clipper, None)?;
        let clipper = clipper.ok_or("No DirectDraw window clipper")?;
        clipper.SetHWnd(0, window)?;

        let mut desc = DDSURFACEDESC2 {
            dwSize: size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: DDSD_CAPS as u32,
            ddsCaps: DDSCAPS2 {
                dwCaps: DDSCAPS_PRIMARYSURFACE as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut primary = None;
        device.CreateSurface(&mut desc, &mut primary, None)?;
        let primary = primary.ok_or("No DirectDraw primary surface")?;
        primary.SetClipper(&clipper)?;

        let mut desc = DDSURFACEDESC2 {
            dwSize: size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: (DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT) as u32,
            dwWidth: WIDTH,
            dwHeight: HEIGHT,
            ddsCaps: DDSCAPS2 {
                dwCaps: (DDSCAPS_OFFSCREENPLAIN | DDSCAPS_SYSTEMMEMORY) as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut back = None;
        device.CreateSurface(&mut desc, &mut back, None)?;
        let back = back.ok_or("No DirectDraw back buffer")?;
        frames(window, |phase| {
            let mut fx = DDBLTFX {
                dwSize: size_of::<DDBLTFX>() as u32,
                Anonymous5: DDBLTFX_4 {
                    dwFillColor: 0x163060 + (phase * 80.) as u32,
                },
                ..Default::default()
            };
            back.Blt(
                null_mut(),
                None,
                null_mut(),
                (DDBLT_COLORFILL | DDBLT_WAIT) as u32,
                &mut fx,
            )?;
            let mut corner = POINT::default();
            ClientToScreen(window, &mut corner).ok()?;
            let mut dest = RECT {
                left: corner.x,
                top: corner.y,
                right: corner.x + WIDTH as i32,
                bottom: corner.y + HEIGHT as i32,
            };
            primary.Blt(&mut dest, &back, null_mut(), DDBLT_WAIT as u32, null_mut())?;
            Ok(())
        })
    }
}
