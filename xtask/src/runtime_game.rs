//! Bounded real-game checks for the explicitly selected runtime hook.
use anyhow::{Context, Result, bail, ensure};
use buttercap_controller::{GameImage, LaunchMode};
use buttercap_ipc::{FrameSource, Host};
use std::{
    fs,
    path::Path,
    process::Child,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
};

const REQUEST: u32 = 30_000;
const SAMPLE_COUNT: usize = 60;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(35);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(4);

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
    let folder = root.join("artifacts/ButterCap");
    let host = Host::new().context("Close ButterCap before runtime-game checks")?;
    run_case(
        &host,
        &folder,
        source,
        Path::new(&cases[1]),
        working_directory,
        game_args,
        None,
    )
}

pub(crate) fn run_case(
    host: &Host,
    folder: &Path,
    expected: FrameSource,
    path: &Path,
    working_directory: Option<&Path>,
    game_args: &[String],
    expected_device: Option<u32>,
) -> Result<()> {
    let image = GameImage::inspect(path)
        .with_context(|| format!("Could not inspect {}", path.display()))?;
    host.set_limit(image.image(), REQUEST);
    let mut command = image.command(folder, LaunchMode::DxgiInjection, 0)?;
    if let Some(working_directory) = working_directory {
        ensure!(
            working_directory.is_absolute() && working_directory.is_dir(),
            "The runtime-game working directory must be an existing absolute directory"
        );
        command.current_dir(working_directory);
    }
    command.args(game_args);
    let diagnostics = folder
        .parent()
        .unwrap_or(folder)
        .join("verification/runtime-hook");
    fs::create_dir_all(&diagnostics)?;
    let token = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let log = diagnostics.join(format!("{}-{token}.log", expected));
    command.env("BUTTERCAP_RUNTIME_HOOK_LOG", &log);
    println!("Starting {} ({expected})", image.image().display());
    let mut child = command
        .spawn()
        .context("Could not start selected game EXE")?;

    if let Err(error) = image.inject_dxgi(child.id(), folder) {
        let _ = close(&mut child);
        return Err(error).context("Could not load the runtime hook into the selected child");
    }

    let measured = measure(host, &mut child, expected, expected_device);
    let closed = close(&mut child);
    if let Err(error) = measured {
        if let Ok(contents) = fs::read_to_string(&log) {
            println!("Hook diagnostics ({}):\n{contents}", log.display());
        }
        return Err(error);
    }
    closed?;
    let status = child.wait()?;
    ensure!(
        status.success(),
        "Game exited with {status} after reporting frames"
    );
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while host
        .sessions()
        .iter()
        .any(|session| session.pid == child.id())
    {
        ensure!(
            Instant::now() < deadline,
            "Stale session remained for {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn measure(
    host: &Host,
    child: &mut Child,
    expected: FrameSource,
    expected_device: Option<u32>,
) -> Result<()> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let mut session_seen = false;
    let mut max_samples = 0;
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
            max_samples = max_samples.max(reading.frames.samples.len());
            if reading.applied && reading.receiving && reading.frames.samples.len() >= SAMPLE_COUNT
            {
                let samples = &reading.frames.samples;
                if let Some(version) = expected_device {
                    let device = found.driver_status().map(|s| s.api);
                    ensure!(
                        device == Some(version),
                        "Expected Direct3D {version} on the active DXGI swap chain, got {device:?}"
                    );
                    println!("  Swap chain reported Direct3D {version} over IPC");
                }
                ensure!(
                    reading.frames.fps <= 33.0,
                    "30 FPS cap exceeded: {:.3} FPS",
                    reading.frames.fps
                );
                println!(
                    "PASS {} frames, {:.3} FPS, {:.3} ms average wait, {} dropped intervals",
                    samples.len(),
                    reading.frames.fps,
                    reading.frames.mean_wait_ms,
                    reading.frames.dropped
                );
                return Ok(());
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

fn close(child: &mut Child) -> Result<()> {
    let pid = child.id();
    unsafe { EnumWindows(Some(close_window), pid as LPARAM) };
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    child
        .kill()
        .context("Could not close the selected test game")?;
    child
        .wait()
        .context("Could not reap the selected test game")?;
    Ok(())
}
