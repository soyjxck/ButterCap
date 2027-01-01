//! Verify presentation pacing with and without a game-local ReShade runtime.
//! Use only the workspace's test renderer and never install a separate add-on.
use crate::{X64, X86, cargo, runtime_game};
use anyhow::{Context, Result, ensure};
use buttercap_ipc::{FrameSource, Host};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const CASES: [(&str, FrameSource, &str); 7] = [
    ("Direct3D9", FrameSource::D3d9Injection, "d3d9.dll"),
    ("OpenGL", FrameSource::OpenGlInjection, "opengl32.dll"),
    ("Direct3D10", FrameSource::DxgiInjection, "dxgi.dll"),
    ("Direct3D11", FrameSource::DxgiInjection, "dxgi.dll"),
    ("Direct3D12", FrameSource::DxgiInjection, "dxgi.dll"),
    // The system D3D8 runtime is optional. There is no ReShade D3D8 proxy.
    ("Direct3D8", FrameSource::D3d8Injection, ""),
    ("DirectDraw", FrameSource::DirectDrawInjection, ""),
];

pub fn validate(cases: &[String]) -> Result<()> {
    for name in cases {
        ensure!(
            CASES
                .iter()
                .any(|(api, ..)| [32, 64].iter().any(|bits| name == &format!("{api}-{bits}"))),
            "Unknown compatibility case {name}. Try Direct3D9-64 or OpenGL-32."
        );
    }
    Ok(())
}

// Only the standalone compatibility command stages loose build outputs.
pub fn stage(root: &Path) -> Result<PathBuf> {
    let artifacts = root.join("artifacts");
    let verification = artifacts.join("verification");
    let ticket = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let tests = verification.join(format!("compatibility-{ticket}"));
    let app = tests.join("ButterCap");
    fs::create_dir_all(&verification)?;
    fs::create_dir(&tests)?;
    for (target, arch) in [(X64, "x64"), (X86, "x86")] {
        let mut packages = vec![
            "-p",
            "buttercap-graphics-test",
            "-p",
            "buttercap-dxgi-proxy",
        ];
        if target == X86 {
            packages.extend(["-p", "buttercap-injector"]);
        }
        cargo(root, "build", target, &packages)?;
        let build = artifacts.join("rust").join(target).join("release");
        let dest = app.join("graphics").join(arch);
        fs::create_dir_all(&dest)?;
        fs::copy(
            build.join("ButterCapDxgiProxy.dll"),
            dest.join("ButterCapDxgiHook.dll"),
        )?;
        if target == X86 {
            fs::copy(
                build.join("buttercap-injector.exe"),
                app.join("ButterCapInjector32.exe"),
            )?;
        }
    }
    Ok(app)
}

pub fn run(root: &Path, cases: &[String], app: &Path) -> Result<()> {
    let artifacts = root.join("artifacts");
    let supplied = artifacts.join("verification/reshade");
    // Keep the fixtures and diagnostics beside the private payload.
    let tests = app
        .parent()
        .context("Missing compatibility run directory")?;
    println!("Compatibility checks  {}", tests.display());
    let mut report = fs::File::create_new(tests.join("compatibility.txt"))?;
    writeln!(report, "Runtime files: {}", app.display())?;
    let host = Host::new().context("Close ButterCap before compatibility checks")?;
    let mut failures = Vec::new();
    let mut passed = 0;
    for (bits, target) in [(64, X64), (32, X86)] {
        let build = artifacts.join("rust").join(target).join("release");
        for (api, source, loader) in CASES {
            let case = format!("{api}-{bits}");
            if !cases.is_empty() && !cases.contains(&case) {
                continue;
            }
            if loader.is_empty() && cases.is_empty() {
                continue;
            }
            let runtime = supplied.join(format!("ReShade{bits}.dll"));
            for overlay in [false, true] {
                if overlay && loader.is_empty() {
                    continue;
                }
                let name = format!("{}-{case}", if overlay { "reshade" } else { "control" });
                let dir = tests.join(&name);
                fs::create_dir(&dir)?;
                let exe = dir.join("LocalGraphicsTest.exe");
                let fixture = if source == FrameSource::DirectDrawInjection {
                    "directdraw_test.exe"
                } else {
                    "graphics_test.exe"
                };
                fs::copy(build.join(fixture), &exe)?;
                if overlay {
                    ensure!(runtime.is_file(), "Missing {}", runtime.display());
                    fs::copy(&runtime, dir.join(loader))?;
                    fs::write(
                        dir.join("ReShade.ini"),
                        "[GENERAL]\nNoReloadOnInit=1\nIntermediateCachePath=.\\cache\n[INPUT]\nKeyOverlay=0,0,0,0\n",
                    )?;
                }
                let started = Instant::now();
                let result = runtime_game::run_case(
                    &host,
                    app,
                    source,
                    &exe,
                    None,
                    &[api.into(), "--compatibility".into()],
                    match api {
                        "Direct3D11" => Some(11),
                        "Direct3D12" => Some(12),
                        _ => None,
                    },
                );
                // Read both sources even on a runtime failure. A renderer can
                // keep presenting without ever establishing a live session.
                let timing = fs::read_to_string(dir.join("intervals-us.txt"))
                    .context("Cannot read intervals-us.txt")
                    .and_then(|raw| post_present(&raw, 30.));
                let integration = check_reshade(&dir, overlay);
                let elapsed = started.elapsed().as_secs_f32();
                let line = match (result, integration, timing) {
                    (Ok(()), Ok(()), Ok(fps)) => {
                        passed += 1;
                        format!(
                            "PASS {name} ({elapsed:.2}s), measured {fps:.2} FPS after presentation"
                        )
                    }
                    (runtime, integration, timing) => {
                        let mut details = format!("FAIL {name} ({elapsed:.2}s)");
                        for e in [runtime.err(), integration.err()].into_iter().flatten() {
                            details.push_str(&format!("\n  {e:#}"));
                        }
                        match timing {
                            Ok(fps) => details.push_str(&format!("\n  Renderer: {fps:.2} FPS")),
                            Err(e) => details.push_str(&format!("\n  {e:#}")),
                        }
                        if let Ok(error) = fs::read_to_string(dir.join("graphics-error.txt")) {
                            details.push_str(&format!("\n  {}", error.trim()));
                        }
                        failures.push(name);
                        details
                    }
                };
                println!("{line}");
                writeln!(report, "{line}")?;
            }
        }
    }
    ensure!(
        failures.is_empty(),
        "Compatibility failures: {}",
        failures.join(", ")
    );
    println!("Passed {passed} compatibility checks");
    Ok(())
}

fn check_reshade(dir: &Path, overlay: bool) -> Result<()> {
    let path = dir.join("ReShade.log");
    let log = match fs::read_to_string(&path) {
        Err(e) if !overlay && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => result.with_context(|| format!("Cannot read {}", path.display()))?,
    };
    let initialized = log.contains("Initializing crosire's ReShade version");
    let registrations = log.matches("Registered add-on \"ButterCap\"").count();
    let separate = log.contains("ButterCap.addon");
    ensure!(
        initialized == overlay && registrations == usize::from(overlay) && !separate,
        "Expected ReShade={overlay}, found initialized={initialized}, ButterCap registrations={registrations}, separate add-on={separate}. See {}",
        path.display()
    );
    Ok(())
}

// Two callbacks can charge one frame twice despite reporting the right FPS.
// Use the renderer's own clock and exclude startup and hook installation.
pub(crate) fn post_present(raw: &str, target: f64) -> Result<f64> {
    const COUNT: usize = 20;
    let intervals = raw
        .lines()
        .rev()
        .take(COUNT)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .context("Invalid renderer interval in the final 20 samples")?;
    ensure!(
        intervals.len() == COUNT && !intervals.contains(&0),
        "Need {COUNT} nonzero renderer intervals, got {intervals:?} µs (newest first)"
    );
    let fps = COUNT as f64 * 1e6 / intervals.iter().map(|&i| i as f64).sum::<f64>();
    ensure!(
        (fps - target).abs() < target * 0.05,
        "Independent renderer measured {fps:.2} FPS at a {target} FPS request. Longest interval {} µs, final {COUNT} intervals in µs (newest first): {intervals:?}",
        intervals.iter().max().unwrap()
    );
    Ok(fps)
}

#[test]
fn renderer_must_make_a_full_frame_per_tick() {
    assert!(post_present(&"33333\n".repeat(20), 30.).is_ok());
    assert!(post_present(&"66666\n".repeat(20), 30.).is_err());
    assert!(post_present(&"16666\n".repeat(20), 30.).is_err());
    assert!(post_present(&"33333\n".repeat(19), 30.).is_err());
}

#[test]
fn renderer_reports_a_stall_only_in_the_final_window() {
    let steady = "33333\n".repeat(20);
    assert!(post_present(&format!("250000\n{steady}"), 30.).is_ok());
    let error = post_present(&format!("{steady}250000\n"), 30.).unwrap_err();
    assert!(error.to_string().contains("Longest interval 250000"));
    assert!(post_present(&format!("{steady}0\n"), 30.).is_err());
}

#[test]
fn compatibility_accepts_only_named_fixtures() {
    assert!(validate(&[]).is_ok());
    assert!(validate(&["OpenGL-32".into(), "DirectDraw-64".into()]).is_ok());
    assert!(validate(&["Direct3D9-64".into(), "OpenGL-16".into()]).is_err());
    assert!(validate(&["other.exe".into()]).is_err());
}
