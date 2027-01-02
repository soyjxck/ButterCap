//! Optional, serial integration checks using only the workspace's renderers.
//! Both the controller and the test window measure time independently.

use anyhow::{Context, Result, bail, ensure};
use buttercap_controller::{DxgiProxyState, GameImage};
use buttercap_ipc::{FrameSnapshot, FrameSource, Host};
use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

const APIS: [FrameSource; 6] = [
    FrameSource::Direct3D9,
    FrameSource::Direct3D10,
    FrameSource::Direct3D11,
    FrameSource::Direct3D12,
    FrameSource::OpenGL,
    FrameSource::Vulkan,
];

/// Exercise managed startup using only the two artifacts built by proxy-smoke.
/// Run without the optional SDK integration or a physical GPU dependency.
pub fn proxy_smoke(root: &Path) -> Result<()> {
    let host = Host::new().context("Close ButterCap before the proxy smoke test")?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let artifacts = root.join("artifacts");
    let build = artifacts.join("rust").join(crate::X64).join("release");
    let verification = artifacts.join("verification");
    fs::create_dir_all(&verification)?;
    let folder = verification.join(format!("proxy-smoke-{stamp}"));
    fs::create_dir(&folder)?;
    println!("Direct3D 11 WARP proxy smoke test  {}", folder.display());

    let package = folder.join("graphics").join("x64");
    fs::create_dir_all(&package)?;
    let dll = "ButterCapDxgiProxy.dll";
    fs::copy(build.join(dll), package.join(dll))?;
    let dir = folder.join("renderer");
    fs::create_dir(&dir)?;
    let renderer = dir.join("graphics_test.exe");
    fs::copy(build.join("graphics_test.exe"), &renderer)?;
    let image = GameImage::inspect(&renderer)?;
    ensure!(image.bits() == 64, "Expected the x64 fixture");
    ensure!(image.install_dxgi_proxy(&folder)?.is_none());
    ensure!(image.dxgi_proxy_state(&folder)? == DxgiProxyState::Installed);

    // Reproduce a normal start outside the controller. The fixture calls
    // Present1 itself. Only the installed proxy can provide this IPC source.
    let mut program = Command::new(&renderer);
    program.current_dir(&dir).args(["Direct3D11", "--warp"]);
    let run = verify_fixture(&host, &renderer, FrameSource::DxgiProxy, program);
    let removed = image.remove_dxgi_proxy(&folder);
    run?;
    removed?;
    ensure!(
        matches!(
            image.dxgi_proxy_state(&folder)?,
            DxgiProxyState::NotInstalled { replaces: false }
        ),
        "Managed proxy files remained in the fixture"
    );
    println!("PASS Direct3D 11 WARP managed DXGI startup");
    Ok(())
}

pub fn run(root: &Path, cases: &[String], packaged: Option<&Path>) -> Result<()> {
    // Use the same human-readable case names for both test modes. Source
    // identifiers must be different on the wire from the old add-ons.
    let mut selected = Vec::new();
    for (bits, target) in [(64, crate::X64), (32, crate::X86)] {
        for api in APIS {
            let name = format!("{api:?}-{bits}");
            if cases.is_empty() || cases.contains(&name) {
                selected.push((name, api, bits, target));
            }
        }
    }
    for case in cases {
        ensure!(
            selected.iter().any(|(name, ..)| name == case),
            "Unknown graphics check {case}. Try Direct3D11-64, OpenGL-32 or Vulkan-64."
        );
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let artifacts = root.join("artifacts");
    let tests = artifacts
        .join("verification")
        .join(format!("native-{stamp}"));
    fs::create_dir_all(&tests)?;
    let folder = packaged.unwrap_or(&tests);
    println!("Graphics checks  {}", folder.display());
    let host =
        Host::new().context("Close any running ButterCap controller before graphics checks")?;
    let mut completed = 0;
    let mut staged = [false; 2];
    for (name, api, bits, target) in selected {
        let build = artifacts.join("rust").join(target).join("release");
        let vulkan = api == FrameSource::Vulkan;
        if packaged.is_none() {
            if vulkan {
                crate::package::stage_layer(root, folder, bits)?;
            } else if !staged[usize::from(bits == 64)] {
                crate::package::stage_graphics(root, folder, bits)?;
                staged[usize::from(bits == 64)] = true;
            }
        }
        // 'folder' is either a new test directory or a disposable ZIP
        // extraction. The cooperating renderer loads from its parent package.
        let dir = folder.join(&name);
        fs::create_dir(&dir)?;
        let renderer = dir.join("Local Graphics Test.exe");
        let fixture = if vulkan {
            "vulkan_test.exe"
        } else {
            "graphics_test.exe"
        };
        fs::copy(build.join(fixture), &renderer)?;
        let image = GameImage::inspect(&renderer)?;
        ensure!(image.bits() == bits, "Wrong fixture architecture");
        let (mode, source) = if vulkan {
            (
                buttercap_controller::LaunchMode::Vulkan,
                FrameSource::VulkanLayer,
            )
        } else {
            (
                buttercap_controller::LaunchMode::Integrated,
                FrameSource::graphics_dll(api as u32).context("Unknown API")?,
            )
        };
        let mut program = image.command(folder, mode, 0)?;
        if !vulkan {
            // These arguments select the test fixture's own renderer and its
            // built-in implementation. ButterCap never sends them to a game.
            program.arg(format!("{api:?}")).arg("--buttercap");
        }
        println!(
            "Testing {name} via {}",
            if vulkan { "Vulkan layer" } else { "native DLL" }
        );
        verify_fixture(&host, &renderer, source, program)
            .with_context(|| format!("{name} failed"))?;
        ensure!(
            fs::read_dir(&dir)?.all(|item| item.is_ok_and(|i| {
                let path = i.path();
                path == renderer || path == dir.join("intervals-us.txt")
            })),
            "Unexpected game-folder changes"
        );
        if matches!(
            api,
            FrameSource::Vulkan | FrameSource::Direct3D12 | FrameSource::OpenGL
        ) {
            verify_inactive(&host, folder, &renderer, bits, api)?;
        }
        println!("PASS {name}");
        completed += 1;
    }
    println!("Passed {completed} graphics checks without ReShade");
    Ok(())
}

fn verify_fixture(
    host: &Host,
    renderer: &Path,
    source: FrameSource,
    mut program: Command,
) -> Result<()> {
    let dir = renderer.parent().context("Missing fixture directory")?;
    let mut child = program.env("TEMP", dir).env("TMP", dir).spawn()?;
    let measured = measure(host, renderer, source, &mut child);
    let closed = close(&mut child);
    measured.and(closed).with_context(|| {
        let error = fs::read_to_string(dir.join("graphics-error.txt")).unwrap_or_default();
        format!("{source} failed in {}. {}", dir.display(), error.trim())
    })?;
    verify_post_present(&fs::read_to_string(dir.join("intervals-us.txt"))?)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while host.sessions().iter().any(|s| s.pid == child.id()) {
        ensure!(Instant::now() < deadline, "Stale session for {source}");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

// Vulkan helpers can inherit a launch environment. For DX and GL the
// application's explicit cooperation is required even if a DLL is available.
// Both controls run a second copy of the fixture with its own 20 FPS profile.
fn verify_inactive(
    host: &Host,
    folder: &Path,
    selected: &Path,
    bits: u8,
    api: FrameSource,
) -> Result<()> {
    let dir = folder.join(format!("inactive-{api:?}-{bits}"));
    fs::create_dir(&dir)?;
    let helper = dir.join("Local Graphics Test.exe");
    fs::copy(selected, &helper)?;
    host.set_limit(&helper, 20_000);
    let image = GameImage::inspect(&helper)?;
    let mut command = if api == FrameSource::Vulkan {
        let mut launch = image.command(folder, buttercap_controller::LaunchMode::Vulkan, 20_000)?;
        launch.env("BUTTERCAP_VK_IMAGE", selected);
        launch
    } else {
        let mut launch =
            image.command(folder, buttercap_controller::LaunchMode::Integrated, 20_000)?;
        // Select the test renderer, deliberately omitting its opt-in argument.
        launch.arg(format!("{api:?}"));
        launch
    };
    command.env("TEMP", &dir).env("TMP", &dir);
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_millis(2250);
    let mut observed = false;
    while Instant::now() < deadline && child.try_wait()?.is_none() {
        observed |= host.sessions().iter().any(|s| s.pid == child.id());
        thread::sleep(Duration::from_millis(25));
    }
    close(&mut child)?;
    ensure!(!observed, "An inactive renderer established a session");
    let intervals = fs::read_to_string(dir.join("intervals-us.txt"))?;
    let records: Vec<u64> = intervals
        .lines()
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    ensure!(
        records.len() >= 6,
        "The inactive renderer did not draw enough frames"
    );
    let fps = 1e6 * records.len() as f64 / records.iter().sum::<u64>() as f64;
    ensure!(
        fps.is_finite() && fps > 31.,
        "The inactive renderer only measured {fps:.2} FPS"
    );
    let label = if api == FrameSource::Vulkan {
        "different selected path"
    } else {
        "no integration"
    };
    println!("  Control with {label} and saved 20 FPS request: {fps:.2} FPS, no session");
    Ok(())
}

pub fn legacy(root: &Path, cases: &[String]) -> Result<()> {
    ensure!(root.is_absolute(), "Expected an absolute project root");
    let mut selected = Vec::new();
    for bits in [64, 32] {
        for api in APIS {
            let name = format!("{api:?}-{bits}");
            if cases.is_empty() || cases.contains(&name) {
                selected.push((name, api, bits));
            }
        }
    }
    for case in cases {
        ensure!(
            selected.iter().any(|(name, _, _)| name == case),
            "Unknown graphics check {case}. Use names such as Direct3D11-64 or Vulkan-32."
        );
    }
    let artifacts = root.join("artifacts");
    let verification = artifacts.join("verification");
    let supplied = verification.join("reshade");
    ensure!(
        supplied.is_dir(),
        "Missing ReShade test files in {}",
        supplied.display()
    );
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let tests = verification.join(format!("games-{stamp}"));
    fs::create_dir(&tests)?;
    println!("Graphics test files  {}", tests.display());
    let host =
        Host::new().context("Close any running ButterCap controller before graphics checks")?;
    for (name, api, bits) in &selected {
        let dir = tests.join(name);
        fs::create_dir(&dir)?;
        let target = if *bits == 64 {
            "x86_64-pc-windows-msvc"
        } else {
            "i686-pc-windows-msvc"
        };
        let build = artifacts.join("rust").join(target).join("release");
        let renderer = dir.join("LocalGraphicsTest.exe");
        let fixture = if *api == FrameSource::Vulkan {
            "vulkan_test.exe"
        } else {
            "graphics_test.exe"
        };
        let runtime = format!("ReShade{bits}.dll");
        let loader = match api {
            FrameSource::Direct3D9 => "d3d9.dll",
            FrameSource::OpenGL => "opengl32.dll",
            FrameSource::Vulkan => runtime.as_str(),
            _ => "dxgi.dll",
        };
        // Neither CLI arguments nor profiles can select an arbitrary program
        // or destination. Each check gets a fresh, private directory.
        fs::copy(build.join(fixture), &renderer)
            .with_context(|| format!("Build {fixture} for {target} first"))?;
        fs::copy(supplied.join(&runtime), dir.join(loader))
            .with_context(|| format!("Missing {runtime} in {}", supplied.display()))?;
        let extension = format!("ButterCap.addon{bits}");
        let addon = build.join("buttercap_addon.dll");
        fs::copy(addon, dir.join(extension))
            .with_context(|| format!("Build the add-on for {target} first"))?;
        fs::write(
            dir.join("ReShade.ini"),
            "[GENERAL]\nNoReloadOnInit=1\nIntermediateCachePath=.\\cache\n[INPUT]\nKeyOverlay=0,0,0,0\n",
        )?;
        let mut program = Command::new(&renderer);
        program
            .current_dir(&dir)
            .arg(format!("{api:?}"))
            .env("TEMP", &dir)
            .env("TMP", &dir);
        if *api == FrameSource::Vulkan {
            let manifest = format!("ReShade{bits}.json");
            fs::copy(supplied.join(&manifest), dir.join(&manifest))
                .with_context(|| format!("Missing {manifest} in {}", supplied.display()))?;
            // Apply only to this child. No Vulkan registration or driver edits.
            program
                .env("VK_ADD_LAYER_PATH", &dir)
                .env("VK_LOADER_LAYERS_ENABLE", "VK_LAYER_reshade");
        }
        println!("Testing {name}");
        let mut child = program
            .spawn()
            .context("Could not launch local graphics test")?;
        let measured = measure(&host, &renderer, *api, &mut child);
        let closed = close(&mut child);
        measured.and(closed).with_context(|| {
            let error = fs::read_to_string(dir.join("graphics-error.txt")).unwrap_or_default();
            format!("{name} failed. Logs in {}. {}", dir.display(), error.trim())
        })?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.sessions().iter().any(|s| s.pid == child.id()) {
            ensure!(Instant::now() < deadline, "Stale add-on session for {name}");
            thread::sleep(Duration::from_millis(20));
        }
        let path = dir.join("intervals-us.txt");
        verify_post_present(&fs::read_to_string(&path)?)
            .with_context(|| format!("Post-present checks failed in {}", path.display()))?;
        println!("PASS {name}");
    }
    println!("Passed {} graphics checks", selected.len());
    Ok(())
}

fn until<T>(
    child: &mut Child,
    timeout_ms: u64,
    what: &str,
    mut poll: impl FnMut() -> Option<T>,
) -> Result<T> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("Renderer exited with {status} while waiting for {what}");
        }
        if let Some(result) = poll() {
            return Ok(result);
        }
        ensure!(Instant::now() < deadline, "Timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn measure(
    host: &Host,
    image: &Path,
    api: FrameSource,
    child: &mut Child,
) -> Result<()> {
    measure_with_startup(host, image, api, child, 6500)
}

pub(crate) fn measure_with_startup(
    host: &Host,
    image: &Path,
    api: FrameSource,
    child: &mut Child,
    startup_ms: u64,
) -> Result<()> {
    let pid = child.id();
    let start = Instant::now();
    let session = until(child, startup_ms, "the frame limiter to connect", || {
        host.sessions().into_iter().find(|s| s.pid == pid)
    })?;
    println!("  Connected after {:.2} s", start.elapsed().as_secs_f32());
    ensure!(
        session.source == api && session.ceiling == 0,
        "Unexpected source or local ceiling"
    );
    ensure!(
        fs::canonicalize(&session.image_path)? == fs::canonicalize(image)?,
        "Wrong renderer profile"
    );
    let engine_plugin = matches!(api, FrameSource::GodotOpenGl | FrameSource::GodotD3D12);
    let mut capture = |rate, count| -> Result<Arc<FrameSnapshot>> {
        until(
            child,
            if engine_plugin { 5_500 } else { 3_500 },
            &format!("{count} frames at request {rate}"),
            || {
                let r = session.read(rate);
                (r.applied && r.receiving && r.frames.samples.len() >= count).then_some(r.frames)
            },
        )
    };
    let before = capture(0, 12)?;
    ensure!(
        before.mean_wait_ms == 0.0,
        "The fixture should start without a cap"
    );
    for request in [30_000, 20_500] {
        host.set_limit(image, request);
        let fps = f64::from(request) / 1000.0;
        // For engine plug-ins include full one-second engine FPS intervals.
        let frames = capture(
            request,
            if engine_plugin {
                (fps * 2.25).ceil() as usize
            } else {
                15
            },
        )?;
        ensure!(
            host.sessions().iter().filter(|s| s.pid == pid).count() == 1,
            "More than one live limiter for the same test renderer"
        );
        println!(
            "  {fps} requested, {:.2} FPS, {:.2} ms mean wait, {} intervals",
            frames.fps,
            frames.mean_wait_ms,
            frames.samples.len()
        );
        ensure!(
            frames.dropped == 0
                && frames.mean_wait_ms > 0.0
                && frames.fps <= fps * 1.04
                && frames.fps > fps * 0.75,
            "Live measurements did not reflect a {fps} FPS limit"
        );
    }
    host.set_limit(image, 0);
    let after = capture(0, 14)?;
    println!(
        "  off, {:.2} FPS, {:.2} ms mean wait",
        after.fps, after.mean_wait_ms
    );
    ensure!(
        after.mean_wait_ms == 0.0 && after.fps > 31.0,
        "Disabling the limit did not release the renderer"
    );
    // These fixtures lend real swap chains to the DLL via Present1 (11) and
    // Present (12), or through the matching ReShade add-on callback.
    let expected_api = match session.source {
        FrameSource::Direct3D11Dll | FrameSource::Direct3D11 => Some(11),
        FrameSource::Direct3D12Dll | FrameSource::Direct3D12 => Some(12),
        _ => None,
    };
    if let Some(version) = expected_api {
        let reported = session.driver_status().map(|status| status.api);
        ensure!(
            reported == Some(version),
            "{api} expected Direct3D {version} from the swap chain over IPC, got {reported:?}"
        );
        println!("  Swap chain reported Direct3D {version} over IPC");
    }
    Ok(())
}

// The test window writes these after the real graphics calls, independently
// of the pacing code. Find both requested rates in order, followed by uncapped
// frames. Allow individual display refresh or scheduling jitter.
fn verify_post_present(text: &str) -> Result<()> {
    let times = text
        .lines()
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(times.iter().all(|&us| us > 0), "Zero frame interval");
    let fps = |t: &[u64]| 1_000_000.0 * t.len() as f64 / t.iter().map(|&x| x as f64).sum::<f64>();
    let mut rest = &times[..];
    const SPAN: usize = 8;
    for target in [30.0, 20.5] {
        let near = |us: u64| (us as f64 - 1_000_000.0 / target).abs() < 12_000.0;
        let start = rest
            .windows(SPAN)
            .position(|window| {
                near(window[0])
                    && near(window[SPAN - 1])
                    && (fps(window) - target).abs() < 1.5
                    && window.iter().filter(|&&us| near(us)).count() >= SPAN - 1
            })
            .with_context(|| format!("No sustained {target} FPS segment"))?;
        println!(
            "  independent {target} FPS check, {:.2} FPS over {SPAN} intervals",
            fps(&rest[start..start + SPAN])
        );
        rest = &rest[start + SPAN..];
    }
    ensure!(rest.len() >= 6, "No uncapped segment at exit");
    let released = fps(&rest[rest.len() - 6..]);
    println!("  independent off check, {released:.2} FPS over 6 intervals");
    ensure!(released > 31.0, "Renderer stayed capped at exit");
    Ok(())
}

fn close(child: &mut Child) -> Result<()> {
    unsafe extern "system" fn close_fixture(window: HWND, expected_pid: LPARAM) -> i32 {
        let mut pid = 0;
        let mut name = [0u16; 64];
        // SAFETY: EnumWindows supplies a top-level HWND. Both buffers are local.
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            if pid != expected_pid as u32 {
                return 1;
            }
            let n = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) as usize;
            if name[..n]
                .iter()
                .copied()
                .eq("LocalGraphicsTest".encode_utf16())
            {
                PostMessageW(window, WM_CLOSE, 0, 0);
                return 0;
            }
        }
        1
    }

    if child.try_wait()?.is_none() {
        // SAFETY: Pass only our child PID. That child's fixture also exits by
        // itself after nine seconds if its window is not yet available.
        unsafe { EnumWindows(Some(close_fixture), child.id() as LPARAM) };
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            // Only the workspace's own renderer, started by this check.
            child.kill()?;
            child.wait()?;
            bail!("Renderer did not shut down");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait()?;
    ensure!(status.success(), "Renderer exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_timing_requires_both_caps_and_release() {
        let fast = "13000\n".repeat(12);
        let thirty = "33333\n".repeat(14);
        let fractional = "48780\n".repeat(14);
        assert!(verify_post_present(&format!("{fast}{thirty}{fractional}{fast}")).is_ok());
        assert!(verify_post_present(&format!("{fast}{fractional}{thirty}{fast}")).is_err());
        assert!(verify_post_present(&format!("{thirty}{fractional}")).is_err());
        assert!(verify_post_present(&format!("{thirty}{fractional}0\n0\n0\n0\n0\n0\n")).is_err());
        assert!(verify_post_present(&fast).is_err());
    }
}
