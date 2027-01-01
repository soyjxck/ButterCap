use appearance::Colors;
use std::f32::consts::TAU;
use windows::Win32::Foundation::{E_FAIL, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::{Common::*, *};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::{Common::*, *};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Error, Interface, Result, w};
use windows_numerics::Vector2;

pub const WIDTH: f32 = 536.;
pub const HEIGHT: f32 = 320.;
pub const CENTRE: Vector2 = Vector2 {
    X: WIDTH / 2.,
    Y: HEIGHT / 2.,
};

fn colour(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |shift| ((rgb >> shift) & 255u32) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a,
    }
}

fn point(radius: f32, angle: f32) -> Vector2 {
    let (sin, cos) = angle.sin_cos();
    Vector2::new(CENTRE.X + radius * cos, CENTRE.Y + radius * sin)
}

fn circle(point: Vector2, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point,
        radiusX: radius,
        radiusY: radius,
    }
}

pub struct Scene {
    // Canvas owns both Direct2D references to the current back buffer.
    canvas: Option<Canvas>,
    chain: IDXGISwapChain1,
    factory: ID2D1Factory,
    leading: IDWriteTextFormat,
    trailing: IDWriteTextFormat,
    label: Vec<u16>,
    last_label: Option<u32>,
}

struct Canvas {
    brush: ID2D1SolidColorBrush,
    target: ID2D1RenderTarget,
    pixels: (i32, i32),
}

impl Scene {
    pub fn new(window: HWND) -> Result<Self> {
        // All COM objects are created, used and dropped on this render thread.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let device = device.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            // Leave width and height zero to use the HWND size in physical pixels.
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                BufferCount: 2,
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Scaling: DXGI_SCALING_STRETCH,
                ..Default::default()
            };
            let chain = factory.CreateSwapChainForHwnd(&device, window, &desc, None, None)?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
            let factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = || {
                write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.,
                    w!("en-US"),
                )
            };
            // Cache both alignments to keep fallible setup out of BeginDraw.
            let leading = font()?;
            let trailing = font()?;
            trailing.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            let mut scene = Self {
                canvas: None,
                chain,
                factory,
                leading,
                trailing,
                label: Vec::new(),
                last_label: None,
            };
            scene.match_window(window)?;
            Ok(scene)
        }
    }

    pub fn match_window(&mut self, window: HWND) -> Result<()> {
        unsafe {
            let mut client = RECT::default();
            GetClientRect(window, &mut client)?;
            let pixels = (client.right, client.bottom);
            if self.canvas.as_ref().is_some_and(|c| c.pixels == pixels) {
                return Ok(());
            }
            // Release all outstanding back-buffer references before resizing.
            if self.canvas.take().is_some() {
                self.chain.ResizeBuffers(
                    0,
                    0,
                    0,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG::default(),
                )?;
            }
            let surface: IDXGISurface = self.chain.GetBuffer(0)?;
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96. * pixels.0 as f32 / WIDTH,
                dpiY: 96. * pixels.1 as f32 / HEIGHT,
                ..Default::default()
            };
            let target = self
                .factory
                .CreateDxgiSurfaceRenderTarget(&surface, &properties)?;
            let brush = target.CreateSolidColorBrush(&colour(0, 0.), None)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.canvas = Some(Canvas {
                brush,
                target,
                pixels,
            });
            Ok(())
        }
    }

    pub fn draw(&mut self, elapsed: f64, limit: u32, paused: bool, c: &Colors) -> Result<()> {
        let canvas = self
            .canvas
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        if self.last_label != Some(limit) {
            self.label = format!("{} FPS max", f64::from(limit) / 1000.)
                .encode_utf16()
                .collect();
            self.last_label = Some(limit);
        }
        unsafe {
            canvas.target.BeginDraw();
            canvas.target.Clear(Some(&colour(c.canvas, 1.)));
            canvas.plot(elapsed, c);
            // Static wide strings and a cached FPS label avoid frame allocations.
            let pause_label = w!("Paused");
            let status = if paused {
                pause_label.as_wide()
            } else {
                &self.label
            };
            let space = if paused {
                w!("Space   Resume")
            } else {
                w!("Space   Pause")
            };
            canvas.label(
                &self.leading,
                w!("ORBIT    /    D3D11").as_wide(),
                15.,
                c.text,
            );
            canvas.label(&self.leading, space.as_wide(), 282., c.secondary);
            canvas.label(&self.trailing, status, 15., c.text);
            canvas.label(
                &self.trailing,
                w!("Esc   Close").as_wide(),
                282.,
                c.secondary,
            );
            canvas.target.EndDraw(None, None)
        }
    }

    pub fn present(&self, dll: &mut buttercap_present::DirectX) -> Result<()> {
        // SAFETY: The demo owns and keeps this DXGI swap chain alive through the call.
        unsafe { windows::core::HRESULT(dll.present(self.chain.as_raw(), 0, 0)).ok() }
    }
}

impl Dial for Canvas {
    fn fill(&self, at: Vector2, radius: f32, rgb: u32, alpha: f32) {
        unsafe {
            self.brush.SetColor(&colour(rgb, alpha));
            self.target.FillEllipse(&circle(at, radius), &self.brush);
        }
    }

    fn ring(&self, radius: f32, rgb: u32, alpha: f32) {
        unsafe {
            self.brush.SetColor(&colour(rgb, alpha));
            self.target
                .DrawEllipse(&circle(CENTRE, radius), &self.brush, 1., None);
        }
    }

    fn tick(&self, from: Vector2, to: Vector2, rgb: u32) {
        unsafe {
            self.brush.SetColor(&colour(rgb, 1.));
            self.target.DrawLine(from, to, &self.brush, 1., None);
        }
    }
}
pub trait Dial {
    fn fill(&self, at: Vector2, radius: f32, rgb: u32, alpha: f32);
    fn ring(&self, radius: f32, rgb: u32, alpha: f32);
    fn tick(&self, from: Vector2, to: Vector2, rgb: u32);

    fn plot(&self, elapsed: f64, c: &Colors) {
        self.fill(CENTRE, 42., c.sun, 1.);
        for i in 0..52 {
            let angle = (i as f32 + 0.5) * TAU / 52.;
            self.tick(point(124., angle), point(130., angle), c.text);
        }
        // Keep three distinct speeds for motion testing. All three periods
        // divide twelve seconds, bounding the angles even on very long runs.
        let t = (elapsed % 12.) as f32;
        for (orbit, degrees, radius, ink) in [
            (117., -90. + 180. * t, 5.5, c.text),
            (93., 60. + 270. * t, 6.5, c.trace),
            (68., 180. + 120. * t, 5., c.text),
        ] {
            self.ring(orbit, c.text, 0.90);
            let angle = degrees.to_radians();
            for j in 0..4 {
                let distance = radius + 4. + j as f32 * 5.5;
                self.fill(
                    point(orbit + 4., angle - distance / orbit),
                    1.65 - j as f32 * 0.32,
                    ink,
                    1.,
                );
            }
            let at = point(orbit, angle);
            // Shift successively smaller disks towards the light. This uses
            // the same primitives on Direct2D and WGL, including while paused.
            self.fill(at + Vector2::new(0., 2.), radius * 1.2, 0, 0.13);
            self.fill(at, radius, ink, 1.);
            self.fill(at, radius, 0, 0.32);
            let light = Vector2::new(-0.15, -0.32) * radius;
            self.fill(at + light * 0.45, radius * 0.82, ink, 0.93);
            for j in 1..=6 {
                let progress = j as f32 / 6.;
                self.fill(
                    at + light * progress,
                    radius * (0.75 - progress * 0.62),
                    0xffffff,
                    0.07 * progress,
                );
            }
        }
    }
}

impl Canvas {
    fn label(&self, font: &IDWriteTextFormat, text: &[u16], y: f32, rgb: u32) {
        let area = D2D_RECT_F {
            left: 20.,
            top: y,
            right: WIDTH - 20.,
            bottom: y + 22.,
        };
        unsafe {
            self.brush.SetColor(&colour(rgb, 1.));
            self.target.DrawText(
                text,
                font,
                &area,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}
