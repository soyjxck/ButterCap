//! Shared Win32 harness for the independent renderer probes. No SDK, pipe,
//! add-on or graphics extension is needed to run these programs on their own.
use std::io::{BufWriter, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, HSTRING, w};

pub const WIDTH: u32 = 304;
pub const HEIGHT: u32 = 176;
pub type TestResult = Result<(), Box<dyn std::error::Error>>;

pub fn runtime_demo() -> bool {
    std::env::args_os().any(|arg| arg == "--runtime-demo")
        || std::env::current_exe()
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_owned()))
            .is_some_and(|name| {
                let name = name.to_string_lossy().to_ascii_lowercase();
                name.starts_with("buttercapruntimedemo-")
                    || name.starts_with("buttercapvulkandemo-")
            })
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    key: WPARAM,
    data: LPARAM,
) -> LRESULT {
    if message == WM_CLOSE || (message == WM_KEYDOWN && key.0 == VK_ESCAPE.0 as usize) {
        // Let graphics objects release their handles before the window disappears.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, key, data) }
}

fn window(title: &str, render: impl FnOnce(HWND) -> TestResult) -> TestResult {
    let hwnd = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            style: CS_OWNDC,
            hInstance: instance,
            lpfnWndProc: Some(procedure),
            lpszClassName: w!("LocalGraphicsTest"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread().into());
        }
        let style = WS_CAPTION | WS_SYSMENU;
        let mut bounds = RECT {
            right: WIDTH as i32,
            bottom: HEIGHT as i32,
            ..Default::default()
        };
        AdjustWindowRect(&mut bounds, style, false)?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class.lpszClassName,
            &HSTRING::from(title),
            style,
            35,
            55,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            None,
            None,
            Some(instance),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    };
    let result = render(hwnd);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    result
}

pub fn run(title: &str, render: impl FnOnce(HWND) -> TestResult) -> ExitCode {
    match window(title, render) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = std::fs::write("graphics-error.txt", format!("{title}: {e}\n"));
            ExitCode::FAILURE
        }
    }
}

pub fn frames(window: HWND, present: impl FnMut(f32) -> TestResult) -> TestResult {
    frames_after(window, Duration::ZERO, present)
}

/// A delayed run always records a bounded sample, including in a renamed demo.
pub fn frames_after(
    window: HWND,
    startup_delay: Duration,
    mut present: impl FnMut(f32) -> TestResult,
) -> TestResult {
    if startup_delay.is_zero() && runtime_demo() {
        let mut count = 0usize;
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
                if !IsWindowVisible(window).as_bool() {
                    return Ok(());
                }
            }
            // Keep the independent demo gentle while leaving enough headroom
            // to show the injected cap. This sleep is not ButterCap pacing.
            std::thread::sleep(Duration::from_millis(8));
            let cycle = count % 120;
            present(cycle.min(120 - cycle) as f32 / 60.)?;
            count = count.wrapping_add(1);
        }
    }
    // A short time limit and independent 10 ms rest keep the workload bounded
    // even with no external controller. File I/O happens after the measurement.
    // Legacy device initialization can take several seconds on x86. The
    // compatibility runner closes its fixture once 60 live samples arrive.
    // Keep the standalone watchdog even if no connection is ever made.
    let seconds = if std::env::args_os().nth(2).as_deref() == Some("--compatibility".as_ref()) {
        25
    } else {
        9
    };
    let max_frames = seconds as usize * 110;
    let mut timestamps = Vec::with_capacity(max_frames);
    let ready = Instant::now() + startup_delay;
    let end = ready + Duration::from_secs(seconds);
    'render: while timestamps.len() < max_frames && Instant::now() < end {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'render;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !IsWindowVisible(window).as_bool() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
        // Keep processing close and Escape while the renderer is idle.
        if Instant::now() < ready {
            continue;
        }
        let cycle = timestamps.len() % 120;
        present(cycle.min(120 - cycle) as f32 / 60.)?;
        timestamps.push(Instant::now());
    }
    let output = BufWriter::new(std::fs::File::create("intervals-us.txt")?);
    write_intervals(output, &timestamps)?;
    Ok(())
}

fn write_intervals(mut output: impl Write, timestamps: &[Instant]) -> std::io::Result<()> {
    // Only complete post-present intervals count, so exclude initial setup.
    for pair in timestamps.windows(2) {
        writeln!(output, "{}", (pair[1] - pair[0]).as_micros())?;
    }
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_contains_only_complete_post_present_intervals_in_microseconds() {
        let first = Instant::now();
        let second = first + Duration::from_nanos(16_666_666);
        let third = second + Duration::from_micros(8_333);
        let mut output = Vec::new();
        write_intervals(&mut output, &[]).unwrap();
        write_intervals(&mut output, &[first]).unwrap();
        assert!(output.is_empty());
        write_intervals(&mut output, &[first, second, third]).unwrap();
        assert_eq!(output, b"16666\n8333\n");
    }
}
