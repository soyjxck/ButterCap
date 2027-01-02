//! Short, opt-in checks against one exact game process already opened by the user.
use crate::{
    compatibility,
    runtime_game::{REQUEST, SAMPLE_COUNT, check_rate, with_status},
};
use anyhow::{Context, Result, ensure};
use buttercap_controller::{GameImage, same_path};
use buttercap_ipc::Host;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(12);

pub fn run(root: &Path, cases: &[String]) -> Result<()> {
    ensure!(
        cases.len() == 2,
        "Usage: cargo xtask runtime-attach <absolute-exe> <pid>"
    );
    let image = GameImage::inspect(Path::new(&cases[0]))
        .with_context(|| format!("Could not inspect {}", cases[0]))?;
    let pid = cases[1]
        .parse::<u32>()
        .context("PID must be a decimal number")?;
    ensure!(pid != 0, "PID must be nonzero");
    let actual = process_image(pid).context("Could not read the selected process path")?;
    ensure!(
        same_path(&actual, image.image()),
        "PID {pid} is {}, not the selected game {}",
        actual.display(),
        image.image().display()
    );

    // The selection is valid, so a build is worth its time. Loading the hook
    // checks the process path again.
    let host = Host::new().context("Close ButterCap before runtime-attach checks")?;
    // Every build gets its own path, so Windows would load a second hook
    // beside one that is already there. An open client reconnects in a second.
    let reconnect = Instant::now() + Duration::from_secs(2);
    while Instant::now() < reconnect {
        ensure!(
            !host.sessions().iter().any(|session| session.pid == pid)
                && !host.runtimes().iter().any(|runtime| runtime.pid == pid),
            "PID {pid} already has a ButterCap integration. Restart the game to test this build."
        );
        thread::sleep(Duration::from_millis(25));
    }
    let folder = compatibility::stage_hook(root, image.bits())?;
    host.set_limit(image.image(), REQUEST);
    let result = (|| {
        image
            .inject_dxgi(pid, &folder)
            .context("Could not load the runtime hook into the selected game process")?;
        println!("Attached to {} (PID {pid})", image.image().display());
        measure(&host, pid)
    })()
    .map_err(|error| with_status(error, &host, pid));
    host.set_limit(image.image(), 0);
    result
}

fn process_image(pid: u32) -> io::Result<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = query_process_image(process);
    unsafe { CloseHandle(process) };
    result
}

fn query_process_image(process: HANDLE) -> io::Result<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

fn measure(host: &Host, pid: u32) -> Result<()> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if let Some(session) = host
            .sessions()
            .into_iter()
            .find(|session| session.pid == pid)
        {
            let reading = session.read(REQUEST);
            if reading.applied && reading.receiving && reading.frames.samples.len() >= SAMPLE_COUNT
            {
                check_rate(reading.frames.fps)?;
                println!(
                    "PASS {}: {} frames, {:.3} FPS, {:.3} ms average wait, {} dropped intervals",
                    session.source,
                    reading.frames.samples.len(),
                    reading.frames.fps,
                    reading.frames.mean_wait_ms,
                    reading.frames.dropped
                );
                return Ok(());
            }
        }
        ensure!(
            Instant::now() < deadline,
            "No live frame session from the selected process within {} seconds",
            STARTUP_TIMEOUT.as_secs()
        );
        thread::sleep(Duration::from_millis(25));
    }
}
