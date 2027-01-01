//! Exercise the exported ABI just as a third-party render loop would.
use anyhow::{Context, Result, ensure};
use buttercap_ipc::{FrameSource, Host};
use libloading::Library;
use std::{
    env,
    ffi::c_void,
    path::Path,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Compile as an independent C++ consumer against the actual release header.
/// The vendor calls are test doubles so this also runs on hosted CI machines.
pub fn adapters(root: &Path) -> Result<()> {
    let dir = root.join("artifacts/verification").join(format!(
        "latency-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("buttercap.h"), crate::package::HEADER)?;
    let status = find_msvc_tools::find(crate::X64, "cl.exe")
        .context("Install MSVC with C++17 support for the latency SDK tests")?
        .current_dir(&dir)
        .args([
            "/nologo",
            "/std:c++17",
            "/permissive-",
            "/EHsc",
            "/W4",
            "/WX",
            "/I.",
            "/I",
        ])
        .arg(root.join("sdk"))
        .arg(root.join("sdk/tests/latency.cpp"))
        .status()?;
    ensure!(status.success(), "Could not compile latency adapters");
    let status = std::process::Command::new(dir.join("latency.exe"))
        .current_dir(&dir)
        .status()?;
    ensure!(
        status.success(),
        "Latency adapter tests failed with {status}"
    );
    Ok(())
}

type BeginFrame = unsafe extern "C" fn(
    *mut c_void,
    u32,
    Option<unsafe extern "C" fn(*mut c_void, u32) -> i32>,
    *mut c_void,
) -> u32;

unsafe extern "C" fn fallback(user: *mut c_void, rate: u32) -> i32 {
    // SAFETY: fp_begin_frame only borrows this local for its synchronous callback.
    unsafe { *user.cast::<u32>() = rate };
    0
}

pub fn run(path: &Path) -> Result<()> {
    let host = Host::new().context("Close ButterCap before testing its SDK")?;
    // SAFETY: This test uses our own freshly built DLL at a fixed absolute
    // path. The function types match crates/native and all calls are serial.
    // The DLL stays loaded through the corresponding fp_destroy.
    unsafe {
        let module =
            Library::new(path).with_context(|| format!("Unable to load {}", path.display()))?;
        let create = module.get::<extern "C" fn(u32) -> *mut c_void>(b"fp_create")?;
        let wait = module.get::<unsafe extern "C" fn(*mut c_void) -> u32>(b"fp_wait")?;
        let begin_frame = module.get::<BeginFrame>(b"fp_begin_frame")?;
        let reset = module.get::<unsafe extern "C" fn(*mut c_void)>(b"fp_reset")?;
        let destroy = module.get::<unsafe extern "C" fn(*mut c_void)>(b"fp_destroy")?;
        ensure!(
            create(1).is_null() && wait(std::ptr::null_mut()) == 0,
            "Invalid value accepted"
        );
        let instance = create(60_000);
        ensure!(!instance.is_null(), "fp_create failed");
        let result = (|| -> Result<()> {
            let path = env::current_exe()?;
            for (request, effective) in [
                (0, 60_000),
                (30_000, 30_000),
                (90_000, 60_000),
                (0, 60_000),
                (24_000, 24_000),
            ] {
                host.set_limit(&path, request);
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    ensure!(Instant::now() < deadline, "SDK request {request} timed out");
                    let applied = wait(instance);
                    let Some(session) = host
                        .sessions()
                        .into_iter()
                        .find(|s| s.pid == std::process::id())
                    else {
                        continue;
                    };
                    ensure!(session.source == FrameSource::Sdk && session.ceiling == 60_000);
                    let reading = session.read(request);
                    if applied != effective || !reading.applied || reading.frames.samples.len() < 10
                    {
                        continue;
                    }
                    let measured = reading.frames.fps;
                    let fps = f64::from(effective) / 1000.0;
                    ensure!(
                        measured > fps * 0.75 && measured <= fps * 1.04,
                        "SDK measured {measured} at {fps}"
                    );
                    let mut csv = Vec::new();
                    reading
                        .frames
                        .write_csv(&mut csv, request, session.ceiling)?;
                    ensure!(
                        String::from_utf8(csv)?.lines().count() == reading.frames.samples.len() + 1
                    );
                    println!(
                        "SDK request {request} milli-FPS, effective {fps}, measured {measured:.2} FPS"
                    );
                    break;
                }
                reset(instance);
            }
            // Check the public DLL and actual pipe together. A report of 1
            // overrides the manual multiplier. Zero restores the profile.
            host.set_limit_with_multiplier(&path, 90_000, 2);
            for (factor, expected) in [(3, 30_000), (1, 60_000), (0, 45_000)] {
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    ensure!(
                        Instant::now() < deadline,
                        "SDK multiplier {factor} timed out"
                    );
                    let mut callback_rate = u32::MAX;
                    let rate = begin_frame(
                        instance,
                        factor,
                        Some(fallback),
                        std::ptr::from_mut(&mut callback_rate).cast(),
                    );
                    ensure!(callback_rate == rate, "SDK callback and limiter disagree");
                    if rate == expected
                        && host.sessions().iter().any(|session| {
                            let reading = session.read(90_000);
                            session.pid == std::process::id()
                                && reading.applied
                                && reading.frame_multiplier == factor
                                && reading.frames.samples.len() >= 5
                        })
                    {
                        println!("SDK multiplier {factor}, base rate {rate} milli-FPS");
                        break;
                    }
                }
                reset(instance);
            }
            drop(host);
            let deadline = Instant::now() + Duration::from_secs(2);
            while wait(instance) != 60_000 {
                ensure!(Instant::now() < deadline, "SDK retained the remote cap");
                thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        })();
        destroy(instance);
        result?;
    }
    println!(
        "PASS SDK exports, local ceiling, live profile, CSV, pre-input callback, frame generation, shutdown"
    );
    Ok(())
}
