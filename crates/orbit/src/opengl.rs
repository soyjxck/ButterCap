//! The same Orbit dial rendered with a real double-buffered Windows GL
//! context. The application explicitly hands its one swap to ButterCap.
use crate::scene::{CENTRE, Dial, HEIGHT, WIDTH};
use appearance::Colors;
use buttercap_present::OpenGl;
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, RECT},
        Graphics::{Gdi::*, OpenGL::*},
        UI::WindowsAndMessaging::GetClientRect,
    },
    core::{Error, Result, s},
};
use windows_numerics::Vector2;

pub struct Scene {
    window: HWND,
    dc: HDC,
    gl: HGLRC,
    lists: u32,
    textures: [u32; 2],
    uv: f32,
    strip: f32,
    width: i32,
    height: i32,
    last: Option<(u32, bool)>,
}

const DISC: u32 = 0;
const RING: u32 = DISC + 1;
const COUNT: i32 = (RING + 1) as i32;

impl Drop for Scene {
    fn drop(&mut self) {
        // SAFETY: Orbit creates and drops the scene on the window thread,
        // including cleanup after a partially failed initialization.
        unsafe {
            if !self.gl.is_invalid() {
                if wglGetCurrentContext() == self.gl {
                    if self.lists != 0 {
                        glDeleteLists(self.lists, COUNT);
                    }
                    glDeleteTextures(2, self.textures.as_ptr());
                    let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
                }
                let _ = wglDeleteContext(self.gl);
            }
            ReleaseDC(Some(self.window), self.dc);
        }
    }
}

/// A new context waits for the display by default, which would hold the demo
/// at its refresh rate. A driver without the extension, or one set to force
/// VSync, simply keeps its own behaviour.
///
/// # Safety
/// The caller must have made a context current on this thread.
unsafe fn disable_vsync() {
    type SwapInterval = unsafe extern "system" fn(i32) -> i32;
    // SAFETY: WGL_EXT_swap_control defines this signature. Some drivers report
    // a missing function as a small number or -1 instead of null.
    unsafe {
        if let Some(entry) = wglGetProcAddress(s!("wglSwapIntervalEXT"))
            && !(-1..=3).contains(&(entry as usize as isize))
        {
            let swap_interval: SwapInterval = std::mem::transmute(entry);
            swap_interval(0);
        }
    }
}

impl Scene {
    pub fn new(window: HWND) -> Result<Self> {
        // SAFETY: Orbit owns this window with CS_OWNDC. Its pixel format is
        // selected exactly once, before any calls using the current context.
        unsafe {
            let dc = GetDC(Some(window));
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut scene = Self {
                window,
                dc,
                gl: HGLRC::default(),
                lists: 0,
                textures: [0; 2],
                uv: 0.,
                strip: 0.,
                width: 0,
                height: 0,
                last: None,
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
                return Err(Error::from_thread());
            }
            SetPixelFormat(dc, index, &format)?;
            scene.gl = wglCreateContext(dc)?;
            wglMakeCurrent(dc, scene.gl)?;
            disable_vsync();
            glEnable(GL_BLEND);
            glEnable(GL_LINE_SMOOTH);
            glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            scene.lists = glGenLists(COUNT);
            if scene.lists == 0 {
                return Err(Error::from_hresult(E_FAIL));
            }
            // Cache the unit circle. Per-frame work is bounded even uncapped.
            for (list, mode) in [(DISC, GL_TRIANGLE_FAN), (RING, GL_LINE_LOOP)] {
                glNewList(scene.lists + list, GL_COMPILE);
                glBegin(mode);
                if list == DISC {
                    glVertex2f(0., 0.);
                }
                for i in 0..=(128 - u32::from(list == RING)) {
                    let (y, x) = (std::f32::consts::TAU * i as f32 / 128.).sin_cos();
                    glVertex2f(x, y);
                }
                glEnd();
                glEndList();
            }
            glGenTextures(2, scene.textures.as_mut_ptr());
            if scene.textures.contains(&0) {
                return Err(Error::from_hresult(E_FAIL));
            }
            // Soft coverage for very small moving dots, even without MSAA.
            let mut mask = [0_u8; 64 * 64];
            for (i, byte) in mask.iter_mut().enumerate() {
                let x = (i % 64) as f32 - 31.5;
                let y = (i / 64) as f32 - 31.5;
                *byte = (((31.5 - x.hypot(y)) / 6.).clamp(0., 1.) * 255.).round() as u8;
            }
            upload(scene.textures[1], 64, 64, &mask);
            scene.match_window()?;
            Ok(scene)
        }
    }

    pub fn match_window(&mut self) -> Result<()> {
        // SAFETY: The WGL context remains current and owns these display lists.
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(self.window, &mut rect)?;
            let (w, h) = (rect.right, rect.bottom);
            if w < 1 || h < 1 || (w, h) == (self.width, self.height) {
                return Ok(());
            }
            glViewport(0, 0, w, h);
            glMatrixMode(GL_PROJECTION);
            glLoadIdentity();
            glOrtho(0., WIDTH.into(), HEIGHT.into(), 0., -1., 1.);
            glMatrixMode(GL_MODELVIEW);
            glLoadIdentity();
            glLineWidth((h as f32 / HEIGHT).max(1.));
            self.last = None;
            self.width = w;
            self.height = h;
            Ok(())
        }
    }

    fn captions(&mut self, limit: u32, paused: bool, c: &Colors) -> Result<()> {
        if self.last != Some((limit, paused)) {
            let atlas = crate::captions::draw((self.width, self.height), limit, paused)?;
            upload(self.textures[0], atlas.width, 2 * atlas.row, &atlas.alpha);
            self.uv = self.width as f32 / atlas.width as f32;
            self.strip = atlas.row as f32 * HEIGHT / self.height as f32;
            self.last = Some((limit, paused));
        }
        // The atlas contains coverage only. Reuse it on a theme change.
        for (start, y, ink) in [(0., 15., c.text), (0.5, 282., c.secondary)] {
            let pixel = HEIGHT / self.height as f32;
            let y = (y / pixel).round() * pixel;
            textured(
                self.textures[0],
                [0., y, WIDTH, y + self.strip],
                [0., start, self.uv, start + 0.5],
                ink,
                1.,
            );
        }
        Ok(())
    }

    pub fn draw(&mut self, elapsed: f64, limit: u32, paused: bool, c: &Colors) -> Result<()> {
        let channel = |shift| ((c.canvas >> shift) & 255u32) as f32 / 255.;
        unsafe {
            glClearColor(channel(16), channel(8), channel(0), 1.);
            glClear(GL_COLOR_BUFFER_BIT);
        }
        self.plot(elapsed, c);
        self.captions(limit, paused, c)?;
        if unsafe { glGetError() } != GL_NO_ERROR {
            return Err(Error::new(E_FAIL, "OpenGL drawing failed"));
        }
        Ok(())
    }

    pub fn present(&self, dll: &mut OpenGl) -> Result<()> {
        // SAFETY: We own the live DC and its current WGL context.
        unsafe { dll.swap_buffers(self.dc.0) }.map_err(|e| Error::new(E_FAIL, e.to_string()))
    }

    fn circle(&self, at: Vector2, radius: f32, rgb: u32, alpha: f32, list: u32) {
        unsafe {
            colour(rgb, alpha);
            glPushMatrix();
            glTranslatef(at.X, at.Y, 0.);
            glScalef(radius, radius, 1.);
            glCallList(self.lists + list);
            glPopMatrix();
        }
    }
}

fn upload(texture: u32, width: i32, height: i32, alpha: &[u8]) {
    debug_assert_eq!(alpha.len(), (width * height) as usize);
    // SAFETY: Tightly packed 4-byte-aligned rows. OpenGL copies data during the call.
    unsafe {
        glBindTexture(GL_TEXTURE_2D, texture);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as i32);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR as i32);
        glTexImage2D(
            GL_TEXTURE_2D,
            0,
            GL_ALPHA as i32,
            width,
            height,
            0,
            GL_ALPHA,
            GL_UNSIGNED_BYTE,
            alpha.as_ptr().cast(),
        );
    }
}

fn textured(texture: u32, [x, y, r, b]: [f32; 4], [s, t, u, v]: [f32; 4], rgb: u32, alpha: f32) {
    // SAFETY: All painting takes place with this scene's current context.
    unsafe {
        glEnable(GL_TEXTURE_2D);
        glBindTexture(GL_TEXTURE_2D, texture);
        colour(rgb, alpha);
        glBegin(GL_QUADS);
        for (x, y, s, t) in [(x, y, s, t), (r, y, u, t), (r, b, u, v), (x, b, s, v)] {
            glTexCoord2f(s, t);
            glVertex2f(x, y);
        }
        glEnd();
        glDisable(GL_TEXTURE_2D);
    }
}

fn colour(rgb: u32, alpha: f32) {
    unsafe {
        glColor4ub(
            (rgb >> 16) as u8,
            (rgb >> 8) as u8,
            rgb as u8,
            (255. * alpha).round() as u8,
        )
    }
}

impl Dial for Scene {
    fn fill(&self, at: Vector2, radius: f32, rgb: u32, alpha: f32) {
        if radius < 20. {
            let d = radius * 1.12;
            textured(
                self.textures[1],
                [at.X - d, at.Y - d, at.X + d, at.Y + d],
                [0., 0., 1., 1.],
                rgb,
                alpha,
            );
        } else {
            self.circle(at, radius, rgb, alpha, DISC);
        }
    }
    fn ring(&self, radius: f32, rgb: u32, alpha: f32) {
        self.circle(CENTRE, radius, rgb, alpha, RING);
    }
    fn tick(&self, start: Vector2, end: Vector2, rgb: u32) {
        unsafe {
            colour(rgb, 1.);
            glBegin(GL_LINES);
            glVertex2f(start.X, start.Y);
            glVertex2f(end.X, end.Y);
            glEnd();
        }
    }
}
