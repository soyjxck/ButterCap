//! Exercise the actual user-facing Vulkan launch flow with a private renderer.
//! The verification folder needs neither an installed game nor ReShade.
use crate::{X64, cargo};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

/// The Windows backend imports TaskDialogIndirect. Verify the embedded
/// manifest with the Windows loader before starting any desktop test.
/// Missing comctl32 v6 otherwise triggers a system dialog before main().
pub fn check_controls(exe: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::{
        Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            System::{
                ApplicationInstallationAndServicing::*,
                SystemServices::ACTIVATION_CONTEXT_SECTION_DLL_REDIRECTION,
                WindowsProgramming::ACTCTX_FLAG_RESOURCE_NAME_VALID,
            },
        },
        w,
    };
    let source: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let manifest = ACTCTXW {
        cbSize: size_of::<ACTCTXW>() as u32,
        dwFlags: ACTCTX_FLAG_RESOURCE_NAME_VALID,
        lpSource: source.as_ptr(),
        lpResourceName: 1usize as _,
        ..Default::default()
    };
    let mut data = ACTCTX_SECTION_KEYED_DATA {
        cbSize: size_of::<ACTCTX_SECTION_KEYED_DATA>() as u32,
        ..Default::default()
    };
    let mut cookie = 0;
    // SAFETY: The EXE path is NUL-terminated. Windows reads only the manifest
    // resource. Activate and deactivate on this thread, then release the handle.
    let redirected = unsafe {
        let context = CreateActCtxW(&manifest);
        if context == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error()).context("Reading desktop manifest");
        }
        let active = ActivateActCtx(context, &mut cookie) != 0;
        let found = active
            && FindActCtxSectionStringW(
                0,
                std::ptr::null(),
                ACTIVATION_CONTEXT_SECTION_DLL_REDIRECTION,
                w!("comctl32.dll"),
                &mut data,
            ) != 0;
        if active {
            DeactivateActCtx(0, cookie);
        }
        ReleaseActCtx(context);
        found
    };
    ensure!(
        redirected,
        "{} must activate Microsoft.Windows.Common-Controls v6 before GPUI can start",
        exe.display()
    );
    Ok(())
}

pub fn run(root: &Path) -> Result<()> {
    let verification = root.join("artifacts/verification");
    fs::create_dir_all(&verification)?;
    cargo(
        root,
        "build",
        X64,
        &[
            "-p",
            "buttercap-orbit",
            "-p",
            "buttercap-addon",
            "-p",
            "buttercap-graphics-test",
            "-p",
            "buttercap-vulkan",
            "-p",
            "buttercap-directx",
            "-p",
            "buttercap-opengl",
        ],
    )?;
    cargo(
        root,
        "build",
        X64,
        &["-p", "buttercap-app", "--features", "verification"],
    )?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = verification.join(format!("desktop-{stamp}"));
    let game = dir.join("game");
    fs::create_dir(&dir)?;
    fs::create_dir(&game)?;
    fs::create_dir(dir.join("dx"))?;
    fs::create_dir(dir.join("addons"))?;
    // A minimal local fixture exercises installation and removal only.
    // The renderer does not load ReShade. The legacy suite tests that path.
    let config = "[ADDON]\nAddonPath=.\\\n";
    fs::write(game.join("ReShade.ini"), config)?;
    crate::package::stage_graphics(root, &dir, 64)?;
    crate::package::stage_layer(root, &dir, 64)?;
    println!("Desktop check  {}", dir.display());
    let bin = root.join("artifacts/rust").join(X64).join("release");
    for (source, destination) in [
        ("ButterCap.exe", "ButterCap.exe"),
        ("ButterCapDemo.exe", "ButterCapDemo.exe"),
        ("buttercap_addon.dll", "addons/ButterCap.addon64"),
        ("vulkan_test.exe", "game/LocalGraphicsTest.exe"),
        ("graphics_test.exe", "dx/DirectXGame.exe"),
    ] {
        fs::copy(bin.join(source), dir.join(destination))?;
    }
    // Keep the default Cargo output free of automation, including on test failure.
    cargo(root, "build", X64, &["-p", "buttercap-app"])?;
    check_controls(&dir.join("ButterCap.exe"))?;
    check_controls(&bin.join("ButterCap.exe"))?;
    let mut instance = Command::new(dir.join("ButterCap.exe"))
        .arg("--verify")
        .current_dir(&dir)
        .env("TEMP", &dir)
        .env("TMP", &dir)
        .spawn()
        .context("Desktop verification could not start")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(65);
    let status = loop {
        if let Some(exit) = instance.try_wait()? {
            break exit;
        }
        if std::time::Instant::now() >= deadline {
            // Only the disposable UI child spawned by this check is affected.
            instance.kill()?;
            instance.wait()?;
            anyhow::bail!("Desktop test timed out. See {}", dir.display());
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    };
    let report = fs::read_to_string(dir.join("report.txt")).context("Missing test report")?;
    print!("{report}");
    ensure!(
        status.success() && report.lines().last() == Some("PASS"),
        "Desktop check failed with {status}"
    );
    let profiles: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("profiles.json"))?)?;
    let entries = profiles["Profiles"]
        .as_array()
        .context("Profiles missing")?;
    ensure!(
        entries.len() == 3
            && profiles["OrbitOpenGL"] == true
            && entries.iter().any(|p| p["MilliFps"] == 30_000
                && p["Enabled"] == true
                && p["LaunchMode"] == "Integrated")
            && entries.iter().any(|p| p["MilliFps"] == 30_000
                && p["Enabled"] == true
                && p["LaunchMode"] == "Vulkan")
            && entries
                .iter()
                .any(|p| p["MilliFps"] == 59_940 && p["Enabled"] == false),
        "Profile persistence failed"
    );
    let csv = fs::read_to_string(dir.join("Orbit.csv"))?;
    ensure!(
        csv.lines().count() > 20 && csv.lines().skip(1).all(|row| row.contains(",117,144,")),
        "Unexpected frozen CSV contents"
    );
    ensure!(
        game.join("intervals-us.txt").is_file()
            && fs::read_dir(&game)?.count() == 3
            && fs::read_to_string(game.join("ReShade.ini"))? == config,
        "The renderer should leave only its timing log and preserve the ReShade config"
    );
    let dx = dir.join("dx");
    ensure!(
        dx.join("intervals-us.txt").is_file() && fs::read_dir(&dx)?.count() == 2,
        "The integrated game's directory changed unexpectedly"
    );
    println!("Verified profile persistence, Vulkan and DirectX launches, both Orbit DLLs and CSV");
    Ok(())
}
