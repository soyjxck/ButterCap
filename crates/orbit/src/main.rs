//! Orbit is a bounded host for the same DirectX and OpenGL DLLs we ship.
//! Its executable has no linked-in scheduler, pipe client or internal limiter.
#![windows_subsystem = "windows"]

mod captions;
mod opengl;
mod scene;

use appearance::{ORBIT_THEME_MESSAGE, Theme};
use buttercap_present::{DirectX, OpenGl};
use scene::{HEIGHT, WIDTH};
use std::cell::Cell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_SPACE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, PCWSTR, Result, w};

const CEILING: u32 = 144_000;

// The window and the renderer live on the same thread. Do not keep a borrow of
// state across a Win32 call that can dispatch another message synchronously.
thread_local! {
    static PAUSED: Cell<bool> = const { Cell::new(false) };
    static REDRAW: Cell<bool> = const { Cell::new(true) };
    static INTERRUPTED: Cell<bool> = const { Cell::new(false) };
    static THEME: Cell<Theme> = const { Cell::new(Theme::ButterYellow) };
}

fn apply_theme(window: HWND, theme: Theme) {
    THEME.set(theme);
    REDRAW.set(true);
    let c = theme.colors();
    // DWM takes 0x00BBGGRR. Older versions ignore unsupported attributes.
    let bgr = |rgb: u32| rgb.swap_bytes() >> 8;
    for (key, value) in [
        (
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            u32::from(theme == Theme::Dark),
        ),
        (DWMWA_CAPTION_COLOR, bgr(c.bar)),
        (DWMWA_TEXT_COLOR, bgr(c.text)),
        (DWMWA_BORDER_COLOR, bgr(c.edge)),
    ] {
        // SAFETY: All four attributes use a 32-bit value, copied synchronously.
        unsafe {
            let _ = DwmSetWindowAttribute(
                window,
                key,
                (&value as *const u32).cast(),
                size_of::<u32>() as u32,
            );
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    key: WPARAM,
    data: LPARAM,
) -> LRESULT {
    match message {
        ORBIT_THEME_MESSAGE => {
            if let Some(theme) = Theme::from_code(key.0)
                && THEME.get() != theme
            {
                apply_theme(window, theme);
            }
            return LRESULT(0);
        }
        WM_CLOSE | WM_DESTROY => {
            // Release the swap chain before destroying the window.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_KEYDOWN if key.0 == VK_ESCAPE.0 as usize => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_KEYDOWN if key.0 == VK_SPACE.0 as usize => {
            if data.0 & (1 << 30) == 0 {
                PAUSED.set(!PAUSED.get());
                REDRAW.set(true);
            }
            return LRESULT(0);
        }
        WM_DPICHANGED if data.0 != 0 => {
            // This message carries a suggested RECT valid during the callback.
            unsafe {
                let bounds = *(data.0 as *const RECT);
                let _ = SetWindowPos(
                    window,
                    None,
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            REDRAW.set(true);
            return LRESULT(0);
        }
        WM_PAINT | WM_SIZE => REDRAW.set(true),
        // Windows runs its own loop while the user moves the window or has a
        // menu open. No frame was drawn, so the gap is not a frame time.
        WM_EXITSIZEMOVE | WM_EXITMENULOOP => INTERRUPTED.set(true),
        WM_ERASEBKGND => return LRESULT(1),
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, key, data) }
}

struct Parent {
    window: HWND,
    process: OwnedHandle,
}

impl Parent {
    fn from_command_line(
        mut args: impl Iterator<Item = std::ffi::OsString>,
    ) -> Result<Option<Self>> {
        let Some(flag) = args.next() else {
            return Ok(None);
        };
        let value = args
            .next()
            .and_then(|s| s.to_str()?.parse::<usize>().ok())
            .filter(|value| *value != 0 && flag == "--beside" && args.next().is_none())
            .ok_or_else(|| Error::new(E_INVALIDARG, "Expected --beside <window handle>"))?;
        let window = HWND(value as *mut _);
        let mut pid = 0;
        unsafe {
            if GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
                return Err(Error::from_thread());
            }
            // Only wait for the controller to exit. Never alter its process.
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?;
            let process = OwnedHandle::from_raw_handle(handle.0);
            Ok(Some(Self { window, process }))
        }
    }
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn position(anchor: RECT, bounds: RECT, width: i32, height: i32) -> (i32, i32) {
    let right = anchor.right + 12;
    let left = anchor.left - 12 - width;
    // When neither side fits, overlap the illustration on the left so the
    // limit, presets and Stop demo button stay reachable on the right.
    let x = if right + width <= bounds.right {
        right
    } else {
        left
    };
    (
        x.min(bounds.right - width).max(bounds.left),
        anchor.top.min(bounds.bottom - height).max(bounds.top),
    )
}

impl Window {
    fn new(parent: Option<&Parent>) -> Result<Self> {
        unsafe {
            let module = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_OWNDC,
                hInstance: module,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(module), PCWSTR(101 as *const u16)).unwrap_or_default(),
                lpszClassName: w!("ButterCap.Motion"),
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(Error::from_thread());
            }
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let dpi = parent
                .map(|p| GetDpiForWindow(p.window))
                .filter(|v| *v != 0)
                .unwrap_or_else(|| GetDpiForSystem());
            let mut client = RECT {
                right: (WIDTH * dpi as f32 / 96.).round() as i32,
                bottom: (HEIGHT * dpi as f32 / 96.).round() as i32,
                ..Default::default()
            };
            AdjustWindowRectExForDpi(&mut client, style, false, WINDOW_EX_STYLE::default(), dpi)?;
            let width = client.right - client.left;
            let height = client.bottom - client.top;
            let (x, y) = if let Some(parent) = parent {
                let mut anchor = RECT::default();
                GetWindowRect(parent.window, &mut anchor)?;
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let monitor = MonitorFromWindow(parent.window, MONITOR_DEFAULTTONEAREST);
                GetMonitorInfoW(monitor, &mut info).ok()?;
                position(anchor, info.rcWork, width, height)
            } else {
                (CW_USEDEFAULT, CW_USEDEFAULT)
            };
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class.lpszClassName,
                w!("ButterCap  ·  Orbit"),
                style,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(module),
                None,
            )?;
            Ok(Self(window))
        }
    }
}

enum Renderer {
    Dx(scene::Scene, DirectX),
    Gl(opengl::Scene, OpenGl),
}

impl Renderer {
    fn new(window: HWND, gl: bool, folder: &std::path::Path) -> Result<Self> {
        let failure = |err: std::io::Error| Error::new(E_FAIL, err.to_string());
        // SAFETY: Only load the named, matching DLL in Orbit's trusted
        // application package. No path comes from a profile or the command line.
        if gl {
            let dll = unsafe { OpenGl::open(folder, CEILING) }.map_err(failure)?;
            Ok(Self::Gl(opengl::Scene::new(window)?, dll))
        } else {
            let dll = unsafe { DirectX::open(folder, 11, CEILING) }.map_err(failure)?;
            Ok(Self::Dx(scene::Scene::new(window)?, dll))
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Dx(_, dll) => dll.reset(),
            Self::Gl(_, dll) => dll.reset(),
        }
    }

    fn frame(&mut self, window: HWND, elapsed: f64, limit: u32) -> Result<u32> {
        let redraw = REDRAW.replace(false);
        let colors = THEME.get().colors();
        match self {
            Self::Dx(scene, dll) => {
                if redraw {
                    scene.match_window(window)?;
                }
                scene.draw(elapsed, limit, PAUSED.get(), &colors)?;
                scene.present(dll)?;
                Ok(dll.last_limit())
            }
            Self::Gl(scene, dll) => {
                if redraw {
                    scene.match_window()?;
                }
                scene.draw(elapsed, limit, PAUSED.get(), &colors)?;
                scene.present(dll)?;
                Ok(dll.last_limit())
            }
        }
    }
}

fn run(parent: Option<&Parent>, gl: bool, theme: Option<Theme>, started: &mut bool) -> Result<()> {
    let exe = std::env::current_exe().map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    let folder = exe.parent().ok_or_else(|| Error::from_hresult(E_FAIL))?;
    let window = Window::new(parent)?;
    apply_theme(window.0, theme.unwrap_or_else(|| Theme::load(folder)));
    let mut renderer = Renderer::new(window.0, gl, folder)?;
    let signal = parent.map(|p| [HANDLE(p.process.as_raw_handle())]);
    unsafe {
        let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
    }
    let mut last = Instant::now();
    let mut elapsed = 0.;
    let mut limit = CEILING;
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if signal.is_some_and(|[handle]| WaitForSingleObject(handle, 0) != WAIT_TIMEOUT) {
                return Ok(());
            }
            if IsIconic(window.0).as_bool() || (PAUSED.get() && !REDRAW.get()) {
                renderer.reset();
                let handles = signal.as_ref().map(|s| s.as_slice());
                if MsgWaitForMultipleObjects(handles, false, INFINITE, QS_ALLINPUT) == WAIT_FAILED {
                    return Err(Error::from_thread());
                }
                last = Instant::now();
                continue;
            }
        }
        if INTERRUPTED.take() {
            renderer.reset();
            last = Instant::now();
        }
        let now = Instant::now();
        if !PAUSED.get() {
            elapsed += (now - last).as_secs_f64();
        }
        last = now;
        limit = renderer.frame(window.0, elapsed, limit)?;
        if limit == 0 {
            // A working local ceiling always yields a positive rate. If the
            // timer fails, stop the demo before presenting unbounded frames.
            return Err(Error::new(E_FAIL, "Frame timer unavailable"));
        }
        *started = true;
    }
}

// The controller supplies its current theme even if saving it failed. A
// standalone launch and earlier controllers fall back to the portable file.
fn options(
    args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(bool, Option<Theme>, Option<Parent>)> {
    let mut args = args.peekable();
    let gl = args.next_if(|arg| arg == "--opengl").is_some();
    let theme = if args.next_if(|arg| arg == "--theme").is_some() {
        let selected = args
            .next()
            .and_then(|s| s.to_str()?.parse().ok())
            .and_then(Theme::from_code)
            .ok_or_else(|| Error::new(E_INVALIDARG, "Expected --theme <theme number>"))?;
        Some(selected)
    } else {
        None
    };
    Ok((gl, theme, Parent::from_command_line(args)?))
}

fn main() -> ExitCode {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (gl, theme, parent) = match options(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            // A controller that has just closed needs no message about it.
            if !std::env::args_os().any(|arg| arg == "--beside") {
                let text = format!("Orbit could not start. Open it without options.\n{error}");
                appearance::alert("ButterCap demo", &text);
            }
            return ExitCode::FAILURE;
        }
    };
    let mut started = false;
    if let Err(error) = run(parent.as_ref(), gl, theme, &mut started) {
        // A parent controller reports a failed child exit itself.
        if parent.is_none() {
            let text = if started {
                format!("Orbit stopped unexpectedly.\n{error}")
            } else {
                format!(
                    "Orbit could not start. Check the matching graphics DLL and renderer.\n{error}"
                )
            };
            appearance::alert("ButterCap demo", &text);
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_argument_is_optional_and_validated_for_both_renderers() {
        let parse = |args: &[&str]| options(args.iter().map(std::ffi::OsString::from));
        assert!(matches!(parse(&[]), Ok((false, None, None))));
        assert!(matches!(parse(&["--opengl"]), Ok((true, None, None))));
        for theme in Theme::ALL {
            let code = (theme as usize).to_string();
            assert_eq!(parse(&["--theme", &code]).unwrap().1, Some(theme));
            let (gl, selected, _) = parse(&["--opengl", "--theme", &code]).unwrap();
            assert!(gl && selected == Some(theme));
        }
        assert!(parse(&["--theme"]).is_err());
        assert!(parse(&["--theme", "0"]).is_err());
        assert!(parse(&["--theme", "--beside"]).is_err());
    }

    #[test]
    fn time_in_a_window_move_or_menu_is_not_measured_as_a_frame() {
        // SAFETY: Neither message uses its arguments, and no window exists.
        let send = |message| unsafe {
            window_proc(HWND::default(), message, WPARAM(0), LPARAM(0));
            INTERRUPTED.take()
        };
        assert!(send(WM_EXITSIZEMOVE));
        assert!(send(WM_EXITMENULOOP));
        assert!(!send(WM_ENTERSIZEMOVE));
        assert!(!send(WM_PAINT));
    }

    #[test]
    fn demo_placement_prefers_beside_and_stays_on_screen() {
        let bounds = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let mut anchor = RECT {
            left: -1750,
            top: 10,
            right: -960,
            bottom: 710,
        };
        assert_eq!(position(anchor, bounds, 600, 400), (-948, 10));
        anchor.left = -1500;
        anchor.right = -420;
        assert_eq!(position(anchor, bounds, 600, 400), (-1920, 10));
        anchor.right = -20;
        anchor.left = -810;
        anchor.top = 900;
        assert_eq!(position(anchor, bounds, 600, 400), (-1422, 640));
        assert_eq!(position(anchor, bounds, 2200, 1400), (-1920, 0));
    }
}
