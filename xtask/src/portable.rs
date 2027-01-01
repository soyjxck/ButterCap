//! Verify the actual ZIP payload, including release-only code paths.
//! Do not dispatch an arbitrary path or run code from a supplied archive.
use crate::{X64, X86, cargo, graphics, sdk};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    UI::WindowsAndMessaging::*,
};

// Both suites use the verified ZIP and the same local renderer binaries.
// Only the full portable checks need to configure and launch the controller.
pub fn prepare(root: &Path, output: &Path) -> Result<PathBuf> {
    let dir = extract(output)?;
    for target in [X64, X86] {
        cargo(root, "build", target, &["-p", "buttercap-graphics-test"])?;
    }
    Ok(dir)
}

fn extract(output: &Path) -> Result<PathBuf> {
    let version = env!("CARGO_PKG_VERSION");
    let bundle = output.join(format!("ButterCap-{version}-win-x64.zip"));
    let dist = output.join("ButterCap");
    let mut zip =
        zip::ZipArchive::new(fs::File::open(&bundle).context("Run cargo xtask package first")?)?;
    let ticket = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = output
        .join("verification")
        .join(format!("portable-{ticket}"));
    fs::create_dir_all(dir.parent().unwrap())?;
    fs::create_dir(&dir)?;
    let names = buttercap_controller::WINDOWS_FILES;
    ensure!(zip.len() == names.len(), "Unexpected package file count");
    for &name in names {
        let item = zip.by_name(&format!("ButterCap/{name}"))?;
        let expected = fs::read(dist.join(name))?;
        ensure!(
            item.size() == expected.len() as u64,
            "Different length for {name}"
        );
        let mut data = Vec::new();
        item.take(expected.len() as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(data == expected, "{name} differs from the staged build");
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    println!("Verified ZIP payload  {}", dir.display());
    Ok(dir)
}

pub fn run(root: &Path, cases: &[String], output: &Path) -> Result<()> {
    let dir = prepare(root, output)?;
    fs::write(dir.join("ButterCap.updates"), "off\n")?;
    fs::write(
        dir.join("ButterCap.settings.json"),
        br#"{"hotkeys":false,"tray":false,"follow":false}"#,
    )?;
    smoke(&dir)?;
    sdk::run(&dir.join("ButterCapNative.dll"))?;
    if cases.is_empty() || cases.iter().any(|c| c == "Direct3D12-64") {
        shortcut(root, &dir)?;
    }
    graphics::run(root, cases, Some(&dir))
}

// Exercise both startup paths using a saved profile in the disposable package.
// The fixture's no-argument mode is an integrated Direct3D 12 renderer.
fn shortcut(root: &Path, dir: &Path) -> Result<()> {
    use buttercap_controller::{Book, GameImage, LaunchMode, Profile};
    let game = dir.join("Shortcut test");
    fs::create_dir(&game)?;
    let exe = game.join("Local Graphics Test.exe");
    fs::copy(
        root.join("artifacts/rust")
            .join(X64)
            .join("release/graphics_test.exe"),
        &exe,
    )?;
    let image = GameImage::inspect(&exe)?;
    let mut book = Book::open(dir);
    book.select_game(&exe)?;
    book.set_launch_mode(&exe, LaunchMode::Integrated)?;
    book.set_options(&exe, None, 2)?;
    let id = book.shortcut_id(&exe).context("Missing game shortcut")?;
    book.set(
        &exe,
        Profile {
            enabled: true,
            milli_fps: 60_000,
        },
    )?;
    book.save()?;
    let mut command = Command::new(dir.join("ButterCap.exe"));
    command
        .current_dir(dir)
        .args(["--play", &id])
        .env("TEMP", dir)
        .env("TMP", dir);
    let mut app = command.spawn()?;
    let mut run = || -> Result<()> {
        let output = game.join("intervals-us.txt");
        for start in ["cold", "warm"] {
            if start == "warm" {
                let mut relaunch = command.spawn()?;
                let deadline = Instant::now() + Duration::from_secs(12);
                while relaunch.try_wait()?.is_none() {
                    if Instant::now() >= deadline {
                        relaunch.kill()?;
                        relaunch.wait()?;
                        bail!("Second shortcut failed to reuse the controller");
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                ensure!(relaunch.wait()?.success(), "Second shortcut launch failed");
            }
            let deadline = Instant::now() + Duration::from_secs(20);
            while !output.exists() || image.is_running()? {
                ensure!(
                    Instant::now() < deadline,
                    "{start} shortcut did not finish in time"
                );
                thread::sleep(Duration::from_millis(100));
            }
            let fps = crate::compatibility::post_present(&fs::read_to_string(&output)?, 30.)?;
            fs::rename(&output, game.join(format!("{start}-us.txt")))?;
            println!("PASS {start} shortcut, 60 FPS at 2x, renderer measured {fps:.2} FPS");
        }
        Ok(())
    };
    let result = run();
    if let Some(window) = dashboard(app.id()) {
        // SAFETY: Only the controller created above can own this window.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            app.kill()?;
            app.wait()?;
            result?;
            bail!("Shortcut controller failed to close");
        }
        thread::sleep(Duration::from_millis(50));
    }
    result?;
    ensure!(app.wait()?.success(), "Shortcut controller failed");
    Ok(())
}

fn smoke(dir: &Path) -> Result<()> {
    crate::desktop::check_controls(&dir.join("ButterCap.exe"))?;
    let mut app = Command::new(dir.join("ButterCap.exe"))
        .current_dir(dir)
        .env("TEMP", dir)
        .env("TMP", dir)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(16);
    let mut visible = None;
    let mut closing = false;
    loop {
        if let Some(status) = app.try_wait()? {
            ensure!(
                closing && status.success(),
                "Release window exited unexpectedly with {status}"
            );
            ensure!(
                !dir.join("profiles.json").exists(),
                "Startup saved an unsolicited profile"
            );
            println!("PASS portable controller startup and clean close");
            return Ok(());
        }
        if Instant::now() >= deadline {
            app.kill()?;
            app.wait()?;
            bail!("Release window failed to open or close in time");
        }
        if !closing && let Some(window) = dashboard(app.id()) {
            let started = visible.get_or_insert_with(Instant::now);
            if started.elapsed() > Duration::from_millis(800) {
                // SAFETY: The PID and title match only the child we just launched.
                closing = unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0;
            }
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn dashboard(pid: u32) -> Option<HWND> {
    struct Lookup {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: Only our synchronous enumeration borrows this stack value.
        unsafe {
            let search = &mut *(data as *mut Lookup);
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            if owner != search.pid || IsWindowVisible(window) == 0 {
                return 1;
            }
            let mut title = [0u16; 64];
            let count = GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32);
            let mut size = RECT::default();
            if title[..count as usize]
                .iter()
                .copied()
                .eq("ButterCap".encode_utf16())
                && GetClientRect(window, &mut size) != 0
                && size.right >= 640
                && size.bottom >= 540
            {
                search.found = Some(window);
                return 0;
            }
        }
        1
    }
    let mut lookup = Lookup { pid, found: None };
    // SAFETY: The search remains alive during the call and is only accessed by visit.
    unsafe {
        EnumWindows(Some(visit), std::ptr::addr_of_mut!(lookup) as LPARAM);
    }
    lookup.found
}
