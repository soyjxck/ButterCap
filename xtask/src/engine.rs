//! Optional integration test against an unmodified, pinned engine. A tiny
//! declarative scene has no scripts. Live DX/GL cases enable the two project
//! extensions and require a single matching session. No game installations,
//! downloads or global editor settings are touched by this command.

use anyhow::{Context, Result, bail, ensure};
use buttercap_controller::{GameImage, LaunchMode};
use buttercap_ipc::{FrameSource, Host};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const NAME: &str = "Godot_v4.5.1-stable_win64.exe";
const DIGEST: &str = "a829242096d640007de9fa93ea923d0f666d13d6a3b472a0231c820be6dc7627";

fn engine(root: &Path) -> Result<PathBuf> {
    let folder = root.join("artifacts/verification/godot-4.5.1");
    let exe = folder.join(NAME);
    let meta = fs::symlink_metadata(&exe)
        .context("See docs/Verification.md for the optional Godot test binary")?;
    ensure!(
        meta.is_file() && meta.len() == 163358216,
        "Unexpected engine file"
    );
    let bytes = fs::read(&exe)?;
    let mut digest = [0u8; 32];
    // SAFETY: A bounded, read-only file and a fixed writable SHA-256 result.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            bytes.len() as u32,
            digest.as_mut_ptr(),
            32,
        )
    };
    ensure!(
        status >= 0
            && digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == DIGEST,
        "Engine hash mismatch"
    );
    let marker = folder.join("_sc_");
    if !marker.try_exists()? {
        fs::File::create_new(&marker)?.sync_all()?;
    }
    ensure!(marker.is_file(), "Missing portable mode marker");
    Ok(exe)
}

const SCENE: &str = r#"[gd_scene format=3]

[node name="ButterCapLocalScene" type="ColorRect"]
offset_right = 304.0
offset_bottom = 176.0
color = Color(1, 0.82, 0.23, 1)
"#;
const PROJECT: &str = r#"config_version=5

[application]
config/name="ButterCap local verification"
run/main_scene="res://main.tscn"
run/max_fps=60

[display]
window/size/viewport_width=304
window/size/viewport_height=176
window/size/resizable=false

[rendering]
renderer/rendering_method="mobile"

[threading]
worker_pool/max_threads=1

[navigation]
pathfinding/max_threads=1
"#;

fn finish(child: &mut Child) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(18);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Godot exited with {status}");
            return Ok(());
        }
        if Instant::now() >= end {
            // Bound only the pinned test child that this check just launched.
            child.kill()?;
            child.wait()?;
            bail!("Godot did not close after the fixed frame count");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

// A packaged engine test reads only known members. Compare every byte
// with the local build before allowing the engine to load the extension.
fn install_test_extensions(root: &Path, out: &Path, dir: &Path, packaged: bool) -> Result<()> {
    let mut archive = if packaged {
        let zip = root
            .join("artifacts")
            .join(format!("ButterCap-{}-godot.zip", env!("CARGO_PKG_VERSION")));
        let archive = zip::ZipArchive::new(fs::File::open(zip)?)?;
        ensure!(archive.len() == 9, "Unexpected Godot package size");
        Some(archive)
    } else {
        None
    };
    let addon = dir.join("addons/buttercap");
    let mut install = |src: &Path, relative: &str| -> Result<()> {
        let dest = addon.join(relative);
        fs::create_dir_all(dest.parent().unwrap())?;
        let expected = fs::read(src)?;
        let payload = if let Some(zip) = &mut archive {
            let value = zip.by_name(&format!("addons/buttercap/{relative}"))?;
            ensure!(
                value.size() == expected.len() as u64,
                "Different length for {relative}"
            );
            let mut buffer = Vec::new();
            value
                .take(expected.len() as u64 + 1)
                .read_to_end(&mut buffer)?;
            ensure!(buffer == expected, "Unexpected contents of {relative}");
            buffer
        } else {
            expected
        };
        fs::File::create_new(dest)?.write_all(&payload)?;
        Ok(())
    };
    let mut descriptors = String::new();
    for name in ["ButterCapDirectX", "ButterCapOpenGL"] {
        let manifest = format!("{name}.gdextension");
        let dll = format!("{name}.dll");
        let files = if packaged {
            root.join("artifacts/ButterCap/graphics")
        } else {
            out.join("graphics")
        };
        install(&root.join("sdk/godot").join(&manifest), &manifest)?;
        install(&files.join("x64").join(&dll), &format!("x64/{dll}"))?;
        if packaged {
            install(&files.join("x86").join(&dll), &format!("x86/{dll}"))?;
        }
        descriptors.push_str(&format!("res://addons/buttercap/{manifest}\n"));
    }
    if packaged {
        let stage = root.join("artifacts/ButterCap");
        install(
            &stage.join("ThirdPartyNotices.txt"),
            "ThirdPartyNotices.txt",
        )?;
        install(&root.join("docs/Godot.md"), "README.md")?;
        install(&root.join("LICENSE"), "LICENSE")?;
        println!("Verified the Godot ZIP contents before launch");
    }
    fs::create_dir(dir.join(".godot"))?;
    fs::write(dir.join(".godot/extension_list.cfg"), descriptors)?;
    Ok(())
}

pub fn run(root: &Path, cases: &[String], packaged: bool) -> Result<()> {
    let exe = engine(root)?;
    let renderer = GameImage::inspect(&exe)?;
    for case in cases {
        ensure!(
            matches!(
                case.as_str(),
                "vulkan" | "opengl" | "d3d12" | "opengl-live" | "d3d12-live"
            ),
            "Use vulkan, opengl, d3d12, opengl-live or d3d12-live"
        );
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let out = root
        .join("artifacts/verification")
        .join(format!("engine-{stamp}"));
    fs::create_dir(&out)?;
    println!("Engine verification  {}", out.display());
    if !packaged {
        crate::package::stage_layer(root, &out, 64)?;
        crate::package::stage_graphics(root, &out, 64)?;
    }
    let host = Host::new().context("Close ButterCap before the engine checks")?;
    for (label, mode, request) in [
        ("opengl-live", LaunchMode::Integrated, 0),
        ("d3d12-live", LaunchMode::Integrated, 0),
        ("vulkan", LaunchMode::GodotVulkan, 0),
        ("opengl", LaunchMode::GodotLimit, 20_000),
        ("d3d12", LaunchMode::GodotLimit, 20_000),
    ] {
        if !cases.is_empty() && !cases.iter().any(|c| c == label) {
            continue;
        }
        let dir = out.join(format!("scene-{label}"));
        fs::create_dir(&dir)?;
        fs::write(dir.join("project.godot"), PROJECT)?;
        fs::write(dir.join("main.tscn"), SCENE)?;
        let driver = label.strip_suffix("-live").unwrap_or(label);
        if mode == LaunchMode::Integrated {
            // Register extensions only in this disposable project. In a
            // developer project Godot's editor generates this list on import.
            install_test_extensions(root, &out, &dir, packaged)?;
        }
        let mut command = renderer.command(&out, mode, request)?;
        if mode.uses_vulkan() {
            command
                .args(["--rendering-method", "mobile"])
                .env("VK_LOADER_DEBUG", "error,warn,layer");
        }
        if driver == "d3d12" {
            command.args([
                "--rendering-method",
                "mobile",
                "--rendering-driver",
                "d3d12",
            ]);
        } else if driver == "opengl" {
            command.args([
                "--rendering-method",
                "gl_compatibility",
                "--rendering-driver",
                "opengl3",
            ]);
        }
        let log = dir.join("console.txt");
        let scene_args = if mode == LaunchMode::Integrated {
            "305"
        } else if mode.live() {
            "205"
        } else {
            "86"
        };
        command
            .current_dir(&dir)
            .args([
                "--path",
                ".",
                "--audio-driver",
                "Dummy",
                "--single-threaded-scene",
                "--print-fps",
                "--quit-after",
                scene_args,
                "--position",
                "35,55",
            ])
            .env("TEMP", &dir)
            .env("TMP", &dir)
            .env("APPDATA", &dir)
            .env("LOCALAPPDATA", &dir)
            .arg("--log-file")
            .arg(dir.join("engine.log"))
            .stdout(Stdio::from(fs::File::create_new(&log)?))
            .stderr(Stdio::from(fs::File::create_new(dir.join("errors.txt"))?));
        println!("Testing Godot {label}");
        let mut child = command.spawn()?;
        let mut result = Ok(());
        if mode.live() {
            // An engine can spend seconds loading resources before its first present.
            result = crate::graphics::measure_with_startup(
                &host,
                &exe,
                match driver {
                    "opengl" => FrameSource::GodotOpenGl,
                    "d3d12" => FrameSource::GodotD3D12,
                    _ => FrameSource::VulkanLayer,
                },
                &mut child,
                30_000,
            );
        }
        let end = finish(&mut child);
        result.and(end)?;
        let text = fs::read_to_string(&log)?;
        let mut readings = Vec::new();
        for line in text.lines() {
            if line.contains("Vulkan")
                || line.contains("OpenGL")
                || line.contains("D3D12")
                || line.contains("Direct3D")
                || line.contains("FPS:")
            {
                println!("  {line}");
            }
            if let Some((_, rest)) = line.split_once("FPS:")
                && let Some(fps) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<f64>().ok())
            {
                readings.push(fps);
            }
        }
        match driver {
            "vulkan" => ensure!(text.contains("Vulkan"), "Godot did not confirm Vulkan"),
            "opengl" => ensure!(text.contains("OpenGL"), "Godot did not confirm OpenGL"),
            _ => ensure!(
                text.contains("Direct3D 12")
                    || text.contains("D3D12")
                    || text.contains("Direct3D12"),
                "Godot did not confirm Direct3D 12"
            ),
        }
        if mode == LaunchMode::Integrated {
            let errors = fs::read_to_string(dir.join("errors.txt"))?;
            ensure!(
                !errors.contains("ERROR:") && !errors.contains("SCRIPT ERROR"),
                "Engine reported a plug-in problem: {errors}"
            );
            let mut reports = readings.into_iter();
            ensure!(
                reports.any(|fps| (28.0..=32.0).contains(&fps))
                    && reports.any(|fps| (18.0..=22.0).contains(&fps))
                    && reports.any(|fps| fps > 31.0),
                "The engine's independent FPS readings did not show both limits and release"
            );
        } else if !mode.live() {
            ensure!(
                readings
                    .iter()
                    .filter(|&&fps| (18.0..=22.0).contains(&fps))
                    .count()
                    >= 2,
                "Godot did not report two seconds close to 20 FPS"
            );
        }
        println!("PASS Godot {label}");
        writeln!(
            fs::File::create_new(dir.join("result.txt"))?,
            "PASS {label}"
        )?;
    }
    Ok(())
}
