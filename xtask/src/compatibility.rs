//! Verify presentation pacing with and without a game-local ReShade runtime.
//! Use only the workspace's test renderer and never install a separate add-on.
use crate::{X64, X86, cargo, runtime_game};
use anyhow::{Context, Result, ensure};
use buttercap_ipc::{FrameSource, Host};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Renderer {
    name: &'static str,
    /// The argument that selects it in the fixture.
    api: &'static str,
    source: FrameSource,
    /// The name of ReShade's DLL beside the EXE. Empty if it has none.
    loader: &'static str,
    fixture: &'static str,
}

const fn renderer(
    name: &'static str,
    source: FrameSource,
    loader: &'static str,
    fixture: &'static str,
) -> Renderer {
    Renderer {
        name,
        api: name,
        source,
        loader,
        fixture,
    }
}

const DX_GL: &str = "graphics_test.exe";
const LATE: &str = "late_test.exe";
const RENDERERS: [Renderer; 9] = [
    renderer("Direct3D9", FrameSource::D3d9Injection, "d3d9.dll", DX_GL),
    renderer(
        "OpenGL",
        FrameSource::OpenGlInjection,
        "opengl32.dll",
        DX_GL,
    ),
    renderer("Direct3D10", FrameSource::DxgiInjection, "dxgi.dll", DX_GL),
    renderer("Direct3D11", FrameSource::DxgiInjection, "dxgi.dll", DX_GL),
    renderer("Direct3D12", FrameSource::DxgiInjection, "dxgi.dll", DX_GL),
    // Many engines open their graphics DLLs by name long after they start. The
    // hook must leave that choice to them, or it replaces a ReShade beside the EXE.
    Renderer {
        api: "Direct3D9",
        ..renderer(
            "LateDirect3D9",
            FrameSource::D3d9Injection,
            "d3d9.dll",
            LATE,
        )
    },
    Renderer {
        api: "Direct3D11",
        ..renderer(
            "LateDirect3D11",
            FrameSource::DxgiInjection,
            "dxgi.dll",
            LATE,
        )
    },
    // The system D3D8 runtime is optional. There is no ReShade D3D8 proxy.
    renderer("Direct3D8", FrameSource::D3d8Injection, "", DX_GL),
    renderer(
        "DirectDraw",
        FrameSource::DirectDrawInjection,
        "",
        "directdraw_test.exe",
    ),
];

const LATE_START: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq)]
enum Setup {
    /// The runtime hook alone.
    Control,
    /// The runtime hook, with ReShade beside the EXE.
    Reshade,
    /// The managed proxy beside the EXE as dxgi.dll, and no hook.
    Proxy,
}

impl Setup {
    const ALL: [(Self, &str); 3] = [
        (Self::Control, "control"),
        (Self::Reshade, "reshade"),
        (Self::Proxy, "proxy"),
    ];

    fn applies(self, renderer: &Renderer) -> bool {
        match self {
            Self::Control => true,
            Self::Reshade => !renderer.loader.is_empty(),
            Self::Proxy => renderer.fixture == DX_GL && renderer.loader == "dxgi.dll",
        }
    }
}

impl Renderer {
    /// The longest acceptable time from starting the program to its first
    /// capped frame. Until then the game runs without a limit.
    fn startup_limit(&self) -> Duration {
        let limit = Duration::from_secs(6);
        match self.name {
            _ if self.fixture == LATE => limit + LATE_START,
            // Windows itself can take about nine seconds to create the first
            // Direct3D 8 device for an EXE that it has not seen before.
            "Direct3D8" => limit + Duration::from_secs(12),
            _ => limit,
        }
    }
}

pub fn validate(cases: &[String]) -> Result<()> {
    for name in cases {
        ensure!(
            RENDERERS.iter().any(|renderer| [32, 64]
                .iter()
                .any(|bits| name == &format!("{}-{bits}", renderer.name))),
            "Unknown compatibility case {name}. Try Direct3D9-64 or OpenGL-32."
        );
    }
    Ok(())
}

// Only the standalone commands stage loose build outputs.
pub fn stage(root: &Path) -> Result<PathBuf> {
    let app = fresh(root, "compatibility")?;
    for bits in [64, 32] {
        stage_runtime(root, &app, bits, &["buttercap-graphics-test"])?;
    }
    Ok(app)
}

/// Build the current hook for one real program. It stays loaded until that
/// program exits, so each run needs a path that no process can still hold.
pub fn stage_hook(root: &Path, bits: u8) -> Result<PathBuf> {
    let app = fresh(root, "runtime")?;
    stage_runtime(root, &app, bits, &[])?;
    println!("Testing the hook in {}", app.display());
    Ok(app)
}

fn fresh(root: &Path, kind: &str) -> Result<PathBuf> {
    let verification = root.join("artifacts").join("verification");
    let ticket = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let run = verification.join(format!("{kind}-{ticket}"));
    fs::create_dir_all(&verification)?;
    fs::create_dir(&run)?;
    Ok(run.join("ButterCap"))
}

fn stage_runtime(root: &Path, app: &Path, bits: u8, others: &[&str]) -> Result<()> {
    let (target, arch) = if bits == 64 {
        (X64, "x64")
    } else {
        (X86, "x86")
    };
    let mut packages = vec!["-p", "buttercap-dxgi-proxy"];
    packages.extend(others.iter().flat_map(|name| ["-p", *name]));
    if bits == 32 {
        packages.extend(["-p", "buttercap-injector"]);
    }
    cargo(root, "build", target, &packages)?;
    let build = root.join("artifacts/rust").join(target).join("release");
    let dest = app.join("graphics").join(arch);
    fs::create_dir_all(&dest)?;
    for name in ["ButterCapDxgiProxy.dll", "ButterCapDxgiHook.dll"] {
        fs::copy(build.join("ButterCapDxgiProxy.dll"), dest.join(name))?;
    }
    if bits == 32 {
        fs::copy(
            build.join("buttercap-injector.exe"),
            app.join("ButterCapInjector32.exe"),
        )?;
    }
    Ok(())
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
    let mut skipped = 0;
    for (bits, target) in [(64, X64), (32, X86)] {
        let build = artifacts.join("rust").join(target).join("release");
        for renderer in &RENDERERS {
            let case = format!("{}-{bits}", renderer.name);
            if !cases.is_empty() && !cases.contains(&case) {
                continue;
            }
            if renderer.loader.is_empty() && cases.is_empty() {
                continue;
            }
            let runtime = supplied.join(format!("ReShade{bits}.dll"));
            for (setup, prefix) in Setup::ALL {
                if !setup.applies(renderer) {
                    continue;
                }
                let name = format!("{prefix}-{case}");
                let line = if setup == Setup::Reshade && !runtime.is_file() {
                    skipped += 1;
                    format!("SKIP {name}, {} is missing", runtime.display())
                } else {
                    let dir = tests.join(&name);
                    fs::create_dir(&dir)?;
                    let exe = dir.join("LocalGraphicsTest.exe");
                    fs::copy(build.join(renderer.fixture), &exe)?;
                    match setup {
                        Setup::Control => {}
                        Setup::Reshade => {
                            fs::copy(&runtime, dir.join(renderer.loader))?;
                            fs::write(
                                dir.join("ReShade.ini"),
                                "[GENERAL]\nNoReloadOnInit=1\nIntermediateCachePath=.\\cache\n[INPUT]\nKeyOverlay=0,0,0,0\n",
                            )?;
                        }
                        Setup::Proxy => {
                            let arch = if bits == 64 { "x64" } else { "x86" };
                            fs::copy(
                                app.join("graphics")
                                    .join(arch)
                                    .join("ButterCapDxgiProxy.dll"),
                                dir.join("dxgi.dll"),
                            )?;
                        }
                    }
                    match check(&host, app, renderer, setup, &dir, &exe) {
                        (true, details) => {
                            passed += 1;
                            format!("PASS {name} {details}")
                        }
                        (false, details) => {
                            failures.push(name.clone());
                            format!("FAIL {name} {details}")
                        }
                    }
                };
                println!("{line}");
                writeln!(report, "{line}")?;
            }
        }
    }
    let summary = format!(
        "{passed} passed, {} failed, {skipped} skipped{}",
        failures.len(),
        if skipped == 0 {
            ""
        } else {
            ". The skipped ReShade checks still need a run"
        }
    );
    writeln!(report, "{summary}")?;
    ensure!(
        failures.is_empty(),
        "Compatibility checks: {summary}. Failures: {}",
        failures.join(", ")
    );
    println!("Compatibility checks: {summary}");
    Ok(())
}

/// Run one prepared fixture. Returns whether it passed, and what to report.
fn check(
    host: &Host,
    app: &Path,
    renderer: &Renderer,
    setup: Setup,
    dir: &Path,
    exe: &Path,
) -> (bool, String) {
    let started = Instant::now();
    let result = runtime_game::run_case(
        host,
        app,
        &runtime_game::Case {
            image: exe,
            source: if setup == Setup::Proxy {
                FrameSource::DxgiProxy
            } else {
                renderer.source
            },
            working_directory: None,
            args: &[
                renderer.api.into(),
                "--compatibility".into(),
                LATE_START.as_millis().to_string(),
            ],
            device: match renderer.api {
                "Direct3D11" => Some(11),
                "Direct3D12" => Some(12),
                _ => None,
            },
            fixture: true,
        },
    )
    .and_then(|first| check_startup(first, renderer.startup_limit()));
    // Read both sources even on a runtime failure. A renderer can
    // keep presenting without ever establishing a live session.
    let timing = fs::read_to_string(dir.join("intervals-us.txt"))
        .context("Cannot read intervals-us.txt")
        .and_then(|raw| post_present(&raw, 30.));
    let integration = check_reshade(dir, setup == Setup::Reshade);
    let elapsed = started.elapsed().as_secs_f32();
    match (result, integration, timing) {
        (Ok(first), Ok(()), Ok(fps)) => (
            true,
            format!(
                "({elapsed:.2}s), first capped frame after {:.2}s, measured {fps:.2} FPS after presentation",
                first.as_secs_f32()
            ),
        ),
        (runtime, integration, timing) => {
            let mut details = format!("({elapsed:.2}s)");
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
            (false, details)
        }
    }
}

fn check_startup(first: Duration, limit: Duration) -> Result<Duration> {
    ensure!(
        first <= limit,
        "The first capped frame came after {:.2}s. The limit for this renderer is {}s",
        first.as_secs_f32(),
        limit.as_secs()
    );
    Ok(first)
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
// A busy PC delays single frames by any amount, so an average proves little.
// A wrong rate or a double wait instead changes the typical frame, or comes
// back too often to be chance.
pub(crate) fn post_present(raw: &str, target: f64) -> Result<f64> {
    const COUNT: usize = 40;
    let intervals = raw
        .lines()
        .rev()
        .take(COUNT)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("Invalid renderer interval in the final {COUNT} samples"))?;
    ensure!(
        intervals.len() == COUNT && !intervals.contains(&0),
        "Need {COUNT} nonzero renderer intervals, got {intervals:?} µs (newest first)"
    );
    let period = 1e6 / target;
    let around = |centre: f64, share: f64| {
        intervals
            .iter()
            .filter(|&&i| (i as f64 - centre).abs() < centre * share)
            .count()
    };
    let mut sorted = intervals.clone();
    sorted.sort_unstable();
    let typical = (sorted[COUNT / 2 - 1] + sorted[COUNT / 2]) as f64 / 2.;
    let fps = 1e6 / typical;
    let average = COUNT as f64 * 1e6 / intervals.iter().map(|&i| i as f64).sum::<f64>();
    let steady = around(period, 0.25);
    let doubled = around(2. * period, 0.1);
    ensure!(
        (fps - target).abs() < target * 0.05
            // Delays can only lower the average. Extra frames raise it.
            && average < target * 1.05
            && steady >= COUNT * 4 / 5
            && doubled <= 3,
        "Independent renderer measured {fps:.2} FPS at a {target} FPS request. Average {average:.2} FPS, {steady} of {COUNT} intervals on time, {doubled} doubled. Longest interval {} µs, final {COUNT} intervals in µs (newest first): {intervals:?}",
        sorted[COUNT - 1]
    );
    Ok(fps)
}

#[test]
fn renderer_must_make_a_full_frame_per_tick() {
    assert!(post_present(&"33333\n".repeat(40), 30.).is_ok());
    assert!(post_present(&"66666\n".repeat(40), 30.).is_err());
    assert!(post_present(&"16666\n".repeat(40), 30.).is_err());
    assert!(post_present(&"36000\n".repeat(40), 30.).is_err());
    assert!(post_present(&"31000\n".repeat(40), 30.).is_err());
    assert!(post_present(&"33333\n".repeat(39), 30.).is_err());
}

#[test]
fn renderer_timing_ignores_stray_delays_but_not_a_repeated_fault() {
    // These final intervals come from a run on a busy PC, in milliseconds.
    let stalled = [101, 479, 11, 291, 12, 406, 11];
    let busy = |odd: &[u64]| {
        let steady = "33333\n".repeat(40 - odd.len());
        let odd: String = odd.iter().map(|ms| format!("{ms}000\n")).collect();
        format!("{}{odd}{}", &steady[..60], &steady[60..])
    };
    assert!(post_present(&busy(&[250]), 30.).is_ok());
    assert!(post_present(&busy(&stalled), 30.).is_ok());
    assert!(post_present(&busy(&[117, 19, 43, 50, 15, 42, 46]), 30.).is_ok());
    // One uncapped or doubled frame in eight is a fault, not a delay.
    assert!(post_present(&busy(&[11; 5]), 30.).is_err());
    assert!(post_present(&busy(&[66; 5]), 30.).is_err());
    // Half of the frames at each wrong rate still average 30 FPS.
    assert!(post_present(&"16666\n50000\n".repeat(20), 30.).is_err());
    assert!(post_present(&format!("{}0\n", "33333\n".repeat(39)), 30.).is_err());
    // Only the final window counts.
    let steady = "33333\n".repeat(40);
    assert!(post_present(&format!("{}{steady}", "11000\n".repeat(99)), 30.).is_ok());
}

#[test]
fn the_matrix_covers_the_proxy_and_late_loading_for_both_reshade_states() {
    let setups = |name: &str| {
        let renderer = RENDERERS.iter().find(|r| r.name == name).unwrap();
        Setup::ALL.map(|(setup, _)| setup.applies(renderer))
    };
    for api in ["Direct3D10", "Direct3D11", "Direct3D12"] {
        assert_eq!(setups(api), [true, true, true], "{api}");
    }
    for api in ["Direct3D9", "OpenGL", "LateDirect3D9", "LateDirect3D11"] {
        assert_eq!(setups(api), [true, true, false], "{api}");
    }
    assert_eq!(setups("Direct3D8"), [true, false, false]);
}

#[test]
fn a_slow_start_fails() {
    let limit = Duration::from_secs(6);
    assert!(check_startup(Duration::from_millis(1_200), limit).is_ok());
    let error = check_startup(Duration::from_secs(9), limit).unwrap_err();
    assert!(error.to_string().contains("9.00s"));
}

#[test]
fn compatibility_accepts_only_named_fixtures() {
    assert!(validate(&[]).is_ok());
    assert!(validate(&["OpenGL-32".into(), "LateDirect3D11-64".into()]).is_ok());
    assert!(validate(&["Direct3D9-64".into(), "OpenGL-16".into()]).is_err());
    assert!(validate(&["other.exe".into()]).is_err());
}
