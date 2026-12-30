//! Verify the actual ZIP payload, including release-only code paths.
//! Do not dispatch an arbitrary path or run code from a supplied archive.
use crate::{X64, X86, cargo, graphics, sdk};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::Read,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    UI::WindowsAndMessaging::*,
};

pub fn run(root: &Path, cases: &[String]) -> Result<()> {
    let output = root.join("artifacts");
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
    let names = [
        "ButterCap.exe",
        "ButterCapInjector32.exe",
        "ButterCapDemo.exe",
        "ButterCapNative.dll",
        "LICENSE",
        "ThirdPartyNotices.txt",
        "Usage.md",
        "vulkan/x64/ButterCapVulkan.dll",
        "vulkan/x64/ButterCapVulkan.json",
        "vulkan/x86/ButterCapVulkan.dll",
        "vulkan/x86/ButterCapVulkan.json",
        "sdk/Integration.md",
        "sdk/Godot.md",
        "sdk/buttercap.h",
        "sdk/buttercap_graphics.h",
        "graphics/ButterCapDirectX.gdextension",
        "graphics/ButterCapOpenGL.gdextension",
        "graphics/x64/ButterCapDirectX.dll",
        "graphics/x64/ButterCapDxgiHook.dll",
        "graphics/x64/ButterCapDxgiProxy.dll",
        "graphics/x64/ButterCapOpenGL.dll",
        "graphics/x86/ButterCapDirectX.dll",
        "graphics/x86/ButterCapDxgiHook.dll",
        "graphics/x86/ButterCapDxgiProxy.dll",
        "graphics/x86/ButterCapOpenGL.dll",
        "sdk/x64/ButterCapDirectX.lib",
        "sdk/x64/ButterCapOpenGL.lib",
        "sdk/x86/ButterCapDirectX.lib",
        "sdk/x86/ButterCapOpenGL.lib",
        "sdk/ButterCapNative.lib",
    ];
    ensure!(zip.len() == names.len(), "Unexpected package file count");
    for name in names {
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
    smoke(&dir)?;
    sdk::run(&dir.join("ButterCapNative.dll"))?;
    for target in [X64, X86] {
        cargo(root, "build", target, &["-p", "buttercap-graphics-test"])?;
    }
    graphics::run(root, cases, Some(&dir))
}

fn smoke(dir: &Path) -> Result<()> {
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
