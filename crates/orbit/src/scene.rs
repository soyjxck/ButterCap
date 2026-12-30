use std::f32::consts::PI;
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
pub const INK: u32 = 0x382607;
pub const SUBTLE: u32 = 0x624819;

fn colour(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |shift| ((rgb >> shift) & 255u32) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a,
    }
}

pub fn point(radius: f32, angle: f32) -> Vector2 {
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
                    DWRITE_FONT_WEIGHT_MEDIUM,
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
            let brush = target.CreateSolidColorBrush(&colour(INK, 1.), None)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.canvas = Some(Canvas {
                brush,
                target,
                pixels,
            });
            Ok(())
        }
    }

    pub fn draw(&mut self, elapsed: f64, limit: u32, paused: bool) -> Result<()> {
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
            canvas.target.Clear(Some(&colour(0xffe782, 1.)));
            canvas.plot(elapsed);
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
                SUBTLE,
            );
            canvas.label(&self.leading, space.as_wide(), 282., SUBTLE);
            canvas.label(&self.trailing, status, 15., INK);
            canvas.label(&self.trailing, w!("Esc   Close").as_wide(), 282., SUBTLE);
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

    fn tick(&self, a: f32, major: bool) {
        unsafe {
            self.brush
                .SetColor(&colour(SUBTLE, if major { 0.9 } else { 0.42 }));
            let from = point(if major { 112. } else { 116. }, a);
            self.target
                .DrawLine(from, point(119., a), &self.brush, 1., None);
        }
    }
}
pub trait Dial {
    fn fill(&self, at: Vector2, radius: f32, rgb: u32, alpha: f32);
    fn ring(&self, radius: f32, rgb: u32, alpha: f32);
    fn tick(&self, angle: f32, major: bool);

    fn plot(&self, elapsed: f64) {
        self.fill(CENTRE, 125., 0xfff9dc, 1.);
        self.ring(125., 0xddbd4c, 1.);
        for i in 0..60 {
            let a = i as f32 * PI / 30.;
            let major = i % 5 == 0;
            self.tick(a, major);
        }
        // All three periods divide twelve seconds. Keep angles small even
        // when Orbit has been running for hours.
        let t = (elapsed % 12.) as f32;
        self.orbit(100., -90. + 180. * t, 0xa34b00);
        self.orbit(72., 60. + 270. * t, INK);
        self.orbit(44., 180. + 120. * t, 0xbc7600);
        self.fill(CENTRE, 2., SUBTLE, 1.);
    }

    fn orbit(&self, radius: f32, degrees: f32, rgb: u32) {
        self.ring(radius, rgb, 0.16);
        for j in (0..23).rev() {
            let p = point(radius, (degrees - j as f32 * 2.8).to_radians());
            let strength = 1. - j as f32 / 23.;
            self.fill(p, 0.75 + 3.25 * strength, rgb, strength * strength);
            if j == 0 {
                self.fill(p, 11., rgb, 0.15);
                self.fill(p, 2.5, 0xffdc46, 1.);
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
