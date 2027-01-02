//! Keep the build, the checks and distribution reproducible with just Cargo.
mod compatibility;
mod desktop;
mod engine;
mod graphics;
mod notices;
mod package;
mod portable;
mod runtime_attach;
mod runtime_demo;
mod runtime_game;
mod sdk;

use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

const X64: &str = "x86_64-pc-windows-msvc";
const X86: &str = "i686-pc-windows-msvc";
/// Every 32-bit file in the Windows ZIP comes from one of these packages.
const X86_PACKAGES: [&str; 6] = [
    "buttercap-injector",
    "buttercap-addon",
    "buttercap-vulkan",
    "buttercap-directx",
    "buttercap-opengl",
    "buttercap-dxgi-proxy",
];
const USAGE: &str = "cargo xtask [build | test | latency-header | proxy-smoke | desktop | package | verify-build | verify-package | graphics [Direct3D11-64 OpenGL-32 Vulkan-64 ...] | compatibility [Direct3D9-64 OpenGL-32 ...] | verify-compatibility [Direct3D9-64 OpenGL-32 ...] | runtime-demo | runtime-game <D3D9|OpenGL> <absolute-exe> [--cwd <absolute-dir>] [--args ...] | runtime-attach <absolute-exe> <pid> | engine [vulkan opengl d3d12 opengl-live d3d12-live] | engine-package | legacy [Direct3D11-64 ...]]";

fn cargo(root: &Path, action: &str, target: &str, extra: &[&str]) -> Result<()> {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command
        .current_dir(root)
        .env("RAYON_NUM_THREADS", "1")
        .env("RUST_TEST_THREADS", "1")
        .args([action, "--locked", "--release", "--target", target])
        .args(extra);
    if target == X86 {
        use_local_x86_std(root, &mut command)?;
    }
    let status = command.status().context("Could not run Cargo")?;
    ensure!(status.success(), "{action} for {target} failed");
    Ok(())
}

// Developers can optionally unpack an official, matching i686 rust-std under
// artifacts/rust-i686 when they cannot modify the global Rust installation.
// Only this child command sees the alternate sysroot. Standard rustup installs
// and explicit target rustflags work without this directory.
fn use_local_x86_std(root: &Path, command: &mut Command) -> Result<()> {
    let sysroot = root.join("artifacts/rust-i686");
    if !sysroot.is_dir()
        || [
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_TARGET_I686_PC_WINDOWS_MSVC_RUSTFLAGS",
        ]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return Ok(());
    }
    let Ok(version) = std::fs::read_to_string(sysroot.join("rustc-version.txt")) else {
        return Ok(());
    };
    let current = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("--version")
        .output()?;
    if current.status.success()
        && String::from_utf8_lossy(&current.stdout).trim() == version.trim()
        && sysroot.join("lib/rustlib").join(X86).join("lib").is_dir()
    {
        let mut flags = std::ffi::OsString::from("--sysroot=");
        flags.push(sysroot);
        flags.push("\u{1f}-Ctarget-feature=+crt-static");
        command.env("CARGO_ENCODED_RUSTFLAGS", flags);
    }
    Ok(())
}

fn build(root: &Path) -> Result<()> {
    cargo(
        root,
        "build",
        X64,
        &[
            "-p",
            "buttercap-app",
            "-p",
            "buttercap-addon",
            "-p",
            "buttercap-orbit",
            "-p",
            "buttercap-native",
            "-p",
            "buttercap-vulkan",
            "-p",
            "buttercap-directx",
            "-p",
            "buttercap-opengl",
            "-p",
            "buttercap-dxgi-proxy",
        ],
    )?;
    let packages: Vec<_> = X86_PACKAGES.iter().flat_map(|name| ["-p", name]).collect();
    cargo(root, "build", X86, &packages)
}

fn verification_build(root: &Path) -> Result<PathBuf> {
    build(root)?;
    let ticket = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    // A packaged fixture's absolute EXE path is checked against the name
    // returned by Windows. Keep native separators throughout the path.
    let dir = root
        .join("artifacts")
        .join("verification")
        .join(format!("build-{ticket}"));
    std::fs::create_dir_all(dir.parent().unwrap())?;
    std::fs::create_dir(&dir)?;
    package::archives(root, &dir)?;
    Ok(dir)
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "build".to_owned());
    let cases = args.collect::<Vec<_>>();
    if !matches!(
        mode.as_str(),
        "graphics"
            | "graphics-only"
            | "legacy"
            | "compatibility"
            | "verify-compatibility"
            | "verify-build"
            | "verify-package"
            | "engine"
            | "runtime-demo"
            | "runtime-game"
            | "runtime-attach"
    ) && !cases.is_empty()
    {
        bail!("{USAGE}");
    }
    match mode.as_str() {
        "build" => {
            build(root)?;
            package::stage(root)?;
        }
        "desktop" => desktop::run(root)?,
        "compatibility" | "verify-compatibility" => {
            compatibility::validate(&cases)?;
            let app = if mode == "verify-compatibility" {
                portable::prepare(root, &verification_build(root)?)?
            } else {
                compatibility::stage(root)?
            };
            compatibility::run(root, &cases, &app)?;
        }
        "engine" => {
            cargo(
                root,
                "build",
                X64,
                &[
                    "-p",
                    "buttercap-vulkan",
                    "-p",
                    "buttercap-directx",
                    "-p",
                    "buttercap-opengl",
                ],
            )?;
            engine::run(root, &cases, false)?;
        }
        "engine-package" => {
            engine::run(root, &["opengl-live".into(), "d3d12-live".into()], true)?;
        }
        "test" => {
            sdk::adapters(root)?;
            cargo(
                root,
                "test",
                X64,
                &["--workspace", "--", "--include-ignored", "--test-threads=1"],
            )?;
            cargo(root, "build", X64, &["-p", "buttercap-native"])?;
            sdk::run(
                &root
                    .join("artifacts/rust")
                    .join(X64)
                    .join("release/ButterCapNative.dll"),
            )?;
        }
        "latency-header" => sdk::adapters(root)?,
        "proxy-smoke" => {
            cargo(
                root,
                "build",
                X64,
                &[
                    "-p",
                    "buttercap-graphics-test",
                    "-p",
                    "buttercap-dxgi-proxy",
                ],
            )?;
            graphics::proxy_smoke(root)?;
        }
        "verify-package" => portable::run(root, &cases, &root.join("artifacts"))?,
        "verify-build" => portable::run(root, &cases, &verification_build(root)?)?,
        "runtime-game" => runtime_game::run(root, &cases)?,
        "runtime-demo" => runtime_demo::run(root)?,
        "runtime-attach" => runtime_attach::run(root, &cases)?,
        "package" => {
            build(root)?;
            package::archives(root, &root.join("artifacts"))?;
        }
        "graphics" | "graphics-only" | "legacy" => {
            if mode != "graphics-only" {
                let mut packages = vec!["-p", "buttercap-graphics-test"];
                if mode == "legacy" {
                    packages.extend(["-p", "buttercap-addon"]);
                } else {
                    packages.extend([
                        "-p",
                        "buttercap-vulkan",
                        "-p",
                        "buttercap-directx",
                        "-p",
                        "buttercap-opengl",
                        "-p",
                        "buttercap-dxgi-proxy",
                    ]);
                }
                for target in [X64, X86] {
                    cargo(root, "build", target, &packages)?;
                }
            }
            if mode == "legacy" {
                graphics::legacy(root, &cases)?;
            } else {
                graphics::run(root, &cases, None)?;
            }
        }
        "--help" | "-h" => println!("{USAGE}"),
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

#[test]
fn ci_builds_every_shipped_32_bit_package_before_a_release() {
    let workflow = include_str!("../../.github/workflows/ci.yml");
    let step = workflow
        .split("- name: ")
        .find(|step| step.contains("cargo build") && step.contains(X86))
        .expect("no 32-bit build step");
    for package in X86_PACKAGES {
        assert!(
            step.split_whitespace().any(|word| word == package),
            "{package} is not built for 32-bit in ci.yml"
        );
    }
}
