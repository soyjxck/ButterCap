//! Bounded real-game checks for the explicitly selected runtime hook.
use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use buttercap_controller::{GameImage, LaunchMode};
use buttercap_ipc::{FrameSource, Host, RuntimeStatus};
use std::{
    fs,
    path::Path,
    process::{Child, ExitStatus},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
};

pub(crate) const REQUEST: u32 = 30_000;
pub(crate) const SAMPLE_COUNT: usize = 60;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(35);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(4);

/// One program to start, and what it must report.
pub(crate) struct Case<'a> {
    pub(crate) image: &'a Path,
    /// A DXGI proxy is already beside the EXE. Everything else gets the hook.
    pub(crate) source: FrameSource,
    pub(crate) working_directory: Option<&'a Path>,
    pub(crate) args: &'a [String],
    pub(crate) device: Option<u32>,
    /// A workspace renderer must exit cleanly and can be stopped if it hangs.
    /// A real game belongs to the user and is never stopped.
    pub(crate) fixture: bool,
}

pub fn run(root: &Path, cases: &[String]) -> Result<()> {
    ensure!(
        cases.len() >= 2,
        "Usage: cargo xtask runtime-game <D3D9|OpenGL> <absolute-exe> [--cwd <absolute-dir>] [--args <game-arg> ...]"
    );
    let source = match cases[0].as_str() {
        "D3D9" => FrameSource::D3d9Injection,
        "OpenGL" => FrameSource::OpenGlInjection,
        _ => bail!("Unknown runtime API {}. Use D3D9 or OpenGL.", cases[0]),
    };
    let mut game_args = &[][..];
    let mut working_directory = None;
    let mut index = 2;
    while index < cases.len() {
        match cases[index].as_str() {
            "--cwd" => {
                ensure!(
                    index + 1 < cases.len(),
                    "--cwd requires an absolute directory"
                );
                ensure!(
                    working_directory.is_none(),
                    "--cwd may only be specified once"
                );
                working_directory = Some(Path::new(&cases[index + 1]));
                index += 2;
            }
            "--args" => {
                game_args = &cases[index + 1..];
                break;
            }
            option => bail!("Unexpected runtime-game option {option}. Use --cwd and --args."),
        }
    }
    let image = Path::new(&cases[1]);
    let bits = GameImage::inspect(image)
        .with_context(|| format!("Could not inspect {}", image.display()))?
        .bits();
    check_working_directory(working_directory)?;
    let host = Host::new().context("Close ButterCap before runtime-game checks")?;
    let folder = crate::compatibility::stage_hook(root, bits)?;
    let case = Case {
        image,
        source,
        working_directory,
        args: game_args,
        device: None,
        fixture: false,
    };
    run_case(&host, &folder, &case)?;
    println!("PASS {}", image.display());
    Ok(())
}

fn check_working_directory(path: Option<&Path>) -> Result<()> {
    ensure!(
        path.is_none_or(|path| path.is_absolute() && path.is_dir()),
        "The runtime-game working directory must be an existing absolute directory"
    );
    Ok(())
}

/// Returns the time from starting the program to its first capped frame.
pub(crate) fn run_case(host: &Host, folder: &Path, case: &Case) -> Result<Duration> {
    let image = GameImage::inspect(case.image)
        .with_context(|| format!("Could not inspect {}", case.image.display()))?;
    host.set_limit(image.image(), REQUEST);
    let inject = case.source != FrameSource::DxgiProxy;
    // A proxy case is an ordinary start, just like one from Steam.
    let mode = if inject {
        LaunchMode::DxgiInjection
    } else {
        LaunchMode::Integrated
    };
    let mut command = image.command(folder, mode, 0)?;
    check_working_directory(case.working_directory)?;
    if let Some(working_directory) = case.working_directory {
        command.current_dir(working_directory);
    }
    command.args(case.args);
    // Only a hook built with the runtime-diagnostics feature writes this file.
    let diagnostics = folder
        .parent()
        .unwrap_or(folder)
        .join("verification/runtime-hook");
    fs::create_dir_all(&diagnostics)?;
    let token = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let log = diagnostics.join(format!("{}-{token}.log", case.source));
    command.env("BUTTERCAP_RUNTIME_HOOK_LOG", &log);
    println!("Starting {} ({})", image.image().display(), case.source);
    let started = Instant::now();
    let mut child = command
        .spawn()
        .context("Could not start selected game EXE")?;

    let loaded = if inject {
        image
            .inject_dxgi(child.id(), folder)
            .context("Could not load the runtime hook into the selected child")
    } else {
        Ok(())
    };
    let measured = loaded
        .and_then(|()| measure(host, &mut child, started, case))
        // The status disappears with the process, so read it before closing.
        .map_err(|error| with_status(error, host, child.id()));
    let closed = finish_child(&mut child, case.fixture, close_fixture);
    if matches!(closed, Ok(None)) {
        println!(
            "{} is still open. Its limit ends with this check.",
            image.image().display()
        );
    }
    if measured.is_err()
        && let Ok(contents) = fs::read_to_string(&log)
    {
        println!("Hook diagnostics ({}):\n{contents}", log.display());
    }
    let first = measured?;
    let Some(status) = closed? else {
        return Ok(first);
    };
    if case.fixture {
        ensure!(
            status.success(),
            "Renderer exited with {status} after reporting frames"
        );
    } else {
        println!("Game exited with {status}");
    }
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while host
        .sessions()
        .iter()
        .any(|session| session.pid == child.id())
    {
        ensure!(
            Instant::now() < deadline,
            "Stale session remained for {}",
            case.image.display()
        );
        thread::sleep(Duration::from_millis(25));
    }
    Ok(first)
}

/// Add what the hook last said about its own progress. It mainly describes
/// DXGI, so another API can fail while this still waits for frames.
pub(crate) fn with_status(error: Error, host: &Host, pid: u32) -> Error {
    let status = host
        .runtimes()
        .into_iter()
        .find(|runtime| runtime.pid == pid)
        .map(|runtime| runtime.status);
    anyhow!("{error:#}. {}", describe(status))
}

fn describe(status: Option<RuntimeStatus>) -> String {
    match status {
        Some(status) => format!("Startup status {status:?}"),
        None => "No startup status from this process".into(),
    }
}

pub(crate) fn check_rate(fps: f64) -> Result<()> {
    ensure!(
        fps <= f64::from(REQUEST) / 1000. * 1.1,
        "30 FPS cap exceeded: {fps:.3} FPS"
    );
    Ok(())
}

fn measure(host: &Host, child: &mut Child, started: Instant, case: &Case) -> Result<Duration> {
    let expected = case.source;
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let mut session_seen = false;
    let mut max_samples = 0;
    let mut first = None;
    loop {
        if let Some(found) = host
            .sessions()
            .into_iter()
            .find(|session| session.pid == child.id())
        {
            session_seen = true;
            ensure!(
                found.source == expected,
                "Expected {expected}, but the game reported {}",
                found.source
            );
            let reading = found.read(REQUEST);
            let samples = &reading.frames.samples;
            max_samples = max_samples.max(samples.len());
            if reading.applied && !samples.is_empty() {
                let first = *first.get_or_insert_with(|| started.elapsed());
                if reading.receiving && samples.len() >= SAMPLE_COUNT {
                    if let Some(version) = case.device {
                        let device = found.driver_status().map(|s| s.api);
                        ensure!(
                            device == Some(version),
                            "Expected Direct3D {version} on the active DXGI swap chain, got {device:?}"
                        );
                        println!("  Swap chain reported Direct3D {version} over IPC");
                    }
                    check_rate(reading.frames.fps)?;
                    println!(
                        "  {} frames, {:.3} FPS, {:.3} ms average wait, {} dropped intervals, first capped frame after {:.2} s",
                        samples.len(),
                        reading.frames.fps,
                        reading.frames.mean_wait_ms,
                        reading.frames.dropped,
                        first.as_secs_f32()
                    );
                    return Ok(first);
                }
            }
        }
        if let Some(status) = child.try_wait()? {
            bail!("Game exited with {status} before reporting frames");
        }
        ensure!(
            Instant::now() < deadline,
            "Timed out waiting for {expected} presentation frames (session seen: {session_seen}, max samples: {max_samples})"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

unsafe extern "system" fn close_window(window: HWND, expected_pid: LPARAM) -> i32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid == expected_pid as u32 {
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }
    1
}

/// Only disposable renderers may receive a close request. A game could
/// accept WM_CLOSE without giving the player a chance to save.
fn finish_child(
    child: &mut Child,
    fixture: bool,
    close: impl FnOnce(&mut Child, Duration) -> Result<ExitStatus>,
) -> Result<Option<ExitStatus>> {
    if !fixture {
        return Ok(child.try_wait()?);
    }
    close(child, CLOSE_TIMEOUT).map(Some)
}

fn close_fixture(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    let pid = child.id();
    // SAFETY: The callback only posts WM_CLOSE to windows of this live child.
    unsafe { EnumWindows(Some(close_window), pid as LPARAM) };
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        thread::sleep(Duration::from_millis(50));
    }
    child.kill().context("Could not close the test renderer")?;
    child.wait().context("Could not reap the test renderer")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn a_game_that_stays_open_is_left_running_but_a_hung_fixture_is_stopped() {
        // This child has no window, so it never sees WM_CLOSE. It ends by
        // itself within seconds if this test fails.
        let mut child = Command::new("ping")
            .args(["-n", "15", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let timeout = Duration::from_millis(100);
        let status =
            finish_child(&mut child, false, |_, _| panic!("sent a game WM_CLOSE")).unwrap();
        assert!(status.is_none());
        assert!(child.try_wait().unwrap().is_none(), "the game was stopped");
        let status = finish_child(&mut child, true, |child, _| close_fixture(child, timeout))
            .unwrap()
            .unwrap();
        assert!(!status.success());
    }

    #[test]
    fn a_rate_above_the_cap_is_a_failure() {
        assert!(check_rate(30.).is_ok());
        assert!(check_rate(24.).is_ok());
        assert!(check_rate(33.1).is_err());
        assert!(check_rate(60.).is_err());
    }

    #[test]
    fn a_failure_names_the_last_startup_status() {
        let status = describe(Some(RuntimeStatus::DxgiUnavailable));
        assert!(status.contains("DxgiUnavailable"));
        assert!(describe(None).contains("No startup status"));
    }
}
