use crate::{X64, X86};
use anyhow::{Context, Result, ensure};
use buttercap_controller::{LAYER_DLL, LAYER_JSON, LAYER_MANIFEST, layer_dir};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

const VERSION: &str = env!("CARGO_PKG_VERSION");

// Declarations for hosts with a C-compatible FFI. The functions are
// implemented by crates/native in Rust.
pub(crate) const HEADER: &str = r#"#ifndef BUTTERCAP_H
#define BUTTERCAP_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct fp_context fp_context;
/* Milli-FPS. Pass zero or 10000 through 1000000. One context per render loop. */
__declspec(dllimport) fp_context* __cdecl fp_create(uint32_t local_ceiling);
/* Call before presenting. Returns the effective ceiling in milli-FPS. */
__declspec(dllimport) uint32_t __cdecl fp_wait(fp_context* context);
typedef int32_t (__cdecl *fp_sleep_fn)(void* user, uint32_t base_millifps);
__declspec(dllimport) uint32_t __cdecl fp_begin_frame(fp_context* context, uint32_t multiplier, fp_sleep_fn sleep, void* user);
/* Reset across a pause. Do not race any call with another on one context. */
__declspec(dllimport) void __cdecl fp_reset(fp_context* context);
__declspec(dllimport) void __cdecl fp_destroy(fp_context* context);
#ifdef __cplusplus
}
#endif
#endif
"#;

pub fn stage_layer(root: &Path, output: &Path, bits: u8) -> Result<[PathBuf; 2]> {
    let target = if bits == 64 { X64 } else { X86 };
    let source = root
        .join("artifacts/rust")
        .join(target)
        .join("release/buttercap_vulkan.dll");
    let folder = layer_dir(output, bits);
    fs::create_dir_all(&folder)?;
    let dll = folder.join(LAYER_DLL);
    let manifest = folder.join(LAYER_MANIFEST);
    fs::copy(source, &dll).with_context(|| format!("Build buttercap-vulkan for {target} first"))?;
    fs::write(&manifest, LAYER_JSON)?;
    Ok([dll, manifest])
}

pub fn stage_graphics(root: &Path, output: &Path, bits: u8) -> Result<Vec<PathBuf>> {
    let (target, arch) = if bits == 64 {
        (X64, "x64")
    } else {
        (X86, "x86")
    };
    let build = root.join("artifacts/rust").join(target).join("release");
    let dest = output.join("graphics").join(arch);
    fs::create_dir_all(&dest)?;
    let mut paths = Vec::new();
    for name in ["ButterCapDirectX.dll", "ButterCapOpenGL.dll"] {
        let dll = dest.join(name);
        fs::copy(build.join(name), &dll)
            .with_context(|| format!("Build {name} for {target} first"))?;
        paths.push(dll);
    }
    Ok(paths)
}

pub fn stage(root: &Path) -> Result<Vec<PathBuf>> {
    stage_under(root, &root.join("artifacts"))
}

fn stage_under(root: &Path, artifacts: &Path) -> Result<Vec<PathBuf>> {
    let output = artifacts.join("ButterCap");
    let build = |target: &str| root.join("artifacts/rust").join(target).join("release");
    let x64 = build(X64);
    crate::desktop::check_controls(&x64.join("ButterCap.exe"))?;
    let files = [
        (x64.join("ButterCap.exe"), "ButterCap.exe"),
        (x64.join("ButterCapDemo.exe"), "ButterCapDemo.exe"),
        (x64.join("ButterCapNative.dll"), "ButterCapNative.dll"),
        (
            x64.join("ButterCapNative.dll.lib"),
            "sdk/ButterCapNative.lib",
        ),
        (
            root.join("sdk/buttercap_graphics.h"),
            "sdk/buttercap_graphics.h",
        ),
        (root.join("LICENSE"), "LICENSE"),
        (root.join("docs/Usage.md"), "Usage.md"),
        (root.join("docs/Godot.md"), "sdk/Godot.md"),
        (root.join("docs/Integration.md"), "sdk/Integration.md"),
        (root.join("docs/Latency.md"), "sdk/Latency.md"),
        (
            root.join("sdk/buttercap_latency.hpp"),
            "sdk/buttercap_latency.hpp",
        ),
    ];
    fs::create_dir_all(output.join("sdk"))?;
    let mut staged = Vec::new();
    for bits in [64, 32] {
        staged.extend(stage_layer(root, &output, bits)?);
        staged.extend(stage_graphics(root, &output, bits)?);
        let (target, arch) = if bits == 64 {
            (X64, "x64")
        } else {
            (X86, "x86")
        };
        let dir = output.join("sdk").join(arch);
        fs::create_dir_all(&dir)?;
        let addon = output.join("addons").join(format!("ButterCap.addon{bits}"));
        fs::create_dir_all(output.join("addons"))?;
        fs::copy(build(target).join("buttercap_addon.dll"), &addon)?;
        staged.push(addon);
        for name in ["ButterCapDxgiProxy.dll", "ButterCapDxgiHook.dll"] {
            let path = output.join("graphics").join(arch).join(name);
            fs::copy(build(target).join("ButterCapDxgiProxy.dll"), &path)
                .with_context(|| format!("Build ButterCapDxgiProxy.dll for {target} first"))?;
            staged.push(path);
        }
        for name in ["ButterCapDirectX", "ButterCapOpenGL"] {
            let lib = dir.join(format!("{name}.lib"));
            fs::copy(build(target).join(format!("{name}.dll.lib")), &lib)?;
            staged.push(lib);
        }
    }
    let helper = output.join("ButterCapInjector32.exe");
    fs::copy(build(X86).join("buttercap-injector.exe"), &helper)
        .context("Build the 32-bit ButterCap injection helper first")?;
    staged.push(helper);
    for name in [
        "ButterCapDirectX.gdextension",
        "ButterCapOpenGL.gdextension",
    ] {
        let descriptor = output.join("graphics").join(name);
        fs::copy(root.join("sdk/godot").join(name), &descriptor)?;
        staged.push(descriptor);
    }
    for (source, name) in files {
        let file = output.join(name);
        fs::copy(&source, &file).with_context(|| {
            format!("Could not stage {} as {}", source.display(), file.display())
        })?;
        staged.push(file);
    }
    let header = output.join("sdk/buttercap.h");
    fs::write(&header, HEADER)?;
    staged.push(header);
    let notices = output.join("ThirdPartyNotices.txt");
    crate::notices::write(root, &notices)?;
    staged.push(notices);
    println!("Ready  {}", output.join("ButterCap.exe").display());
    Ok(staged)
}

fn sources(root: &Path) -> Result<Vec<PathBuf>> {
    fn collect(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                collect(&path, paths)?;
            } else if kind.is_file()
                && (path.ends_with("Cargo.toml") || path.extension().is_some_and(|e| e == "rs"))
            {
                paths.push(path);
            }
        }
        Ok(())
    }
    let mut paths: Vec<_> = [
        "Cargo.toml",
        "Cargo.lock",
        "resources.rs",
        ".cargo/config.toml",
        ".gitignore",
        ".gitattributes",
        "LICENSE",
        "README.md",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        "tools/sign-update.ps1",
        "assets/ButterCap.ico",
        "assets/windows.manifest",
        "third_party/reshade/LICENSE.md",
        "third_party/reshade/README.md",
        "third_party/minhook/LICENSE.txt",
        "third_party/glasscap/LICENSE.txt",
        "third_party/glasscap/NOTICE.md",
        "third_party/licenses/README.md",
        "third_party/licenses/accesskit-MIT.txt",
        "third_party/licenses/accesskit-chromium.txt",
        "third_party/licenses/anes-MIT.txt",
        "third_party/licenses/lyon-MIT.txt",
        "third_party/licenses/plotters-MIT.txt",
        "third_party/licenses/profiling-MIT.txt",
        "third_party/licenses/rust-MIT.txt",
        "third_party/licenses/seahash-MIT.txt",
        "third_party/licenses/taffy-MIT.txt",
        "sdk/buttercap_graphics.h",
        "sdk/buttercap_latency.hpp",
        "sdk/tests/latency.cpp",
        "docs/Latency.md",
        "docs/DirectDraw.md",
        "sdk/godot/ButterCapDirectX.gdextension",
        "sdk/godot/ButterCapOpenGL.gdextension",
        "docs/Usage.md",
        "docs/RuntimeDemo.md",
        "docs/Releases.md",
        "docs/ReleaseNotes.md",
        "docs/Godot.md",
        "docs/Integration.md",
        "docs/Design.md",
        "docs/Verification.md",
        "website/assets/ButterCap.svg",
        "website/assets/ButterCap-60.webp",
        "docs/ButterCap.png",
        "docs/ButterCapDark.png",
        "docs/ButterCapLight.png",
        "docs/Orbit.png",
        "docs/OrbitOpenGL.png",
        "docs/DirectX.png",
        "docs/GraphicsSetup.png",
        "docs/GameSetup.png",
        "docs/GameOption.png",
    ]
    .into_iter()
    .map(|name| root.join(name))
    .collect();
    collect(&root.join("crates"), &mut paths)?;
    collect(&root.join("xtask"), &mut paths)?;
    Ok(paths)
}

type Entry = (PathBuf, String);

fn entries(
    root: &Path,
    prefix: &str,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<Vec<Entry>> {
    paths
        .into_iter()
        .map(|path| {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .context("Non UTF-8 file name")?
                .replace('\\', "/");
            ensure!(
                !name.split('/').any(|part| matches!(part, "" | "." | "..")),
                "Bad archive path"
            );
            Ok((path, format!("{prefix}/{name}")))
        })
        .collect()
}

fn archive(file: &Path, mut files: Vec<Entry>) -> Result<()> {
    files.sort_by(|a, b| a.1.cmp(&b.1));
    ensure!(
        !files.windows(2).any(|pair| pair[0].1 == pair[1].1),
        "Duplicate archive path"
    );
    let mut zip = ZipWriter::new(fs::File::create(file)?);
    for (path, name) in &files {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Expected a file at {}",
            path.display()
        );
        zip.start_file(
            name.as_str(),
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(&fs::read(path)?)?;
    }
    zip.finish()?.sync_all()?;
    let mut verify = zip::ZipArchive::new(fs::File::open(file)?)?;
    ensure!(verify.len() == files.len(), "Wrong file count");
    for (i, (path, name)) in files.iter().enumerate() {
        let mut entry = verify.by_index(i)?;
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut data)?;
        ensure!(
            entry.name()?.as_ref() == name.as_str() && data == fs::read(path)?,
            "Archive mismatch for {}",
            path.display()
        );
    }
    println!("Verified {} files in {}", files.len(), file.display());
    Ok(())
}

pub fn archives(root: &Path, artifacts: &Path) -> Result<()> {
    let dist = stage_under(root, artifacts)?;
    let output = artifacts.join("ButterCap");
    let expected = buttercap_controller::WINDOWS_FILES;
    ensure!(
        dist.len() == expected.len()
            && expected
                .iter()
                .all(|path| dist.contains(&output.join(path))),
        "The portable package differs from the update file list"
    );
    let bundle = |kind| artifacts.join(format!("ButterCap-{VERSION}-{kind}.zip"));
    // The same DLL bytes are used in both archives.
    // This layout matches the res:// paths in the native extension manifests.
    let graphics = output.join("graphics");
    let mut godot = entries(
        &graphics,
        "addons/buttercap",
        dist.iter()
            .filter(|p| {
                p.starts_with(&graphics)
                    && p.file_name().is_none_or(|name| {
                        name != "ButterCapDxgiProxy.dll" && name != "ButterCapDxgiHook.dll"
                    })
            })
            .cloned(),
    )?;
    ensure!(
        godot.len() == 6,
        "Expected two descriptors and four native DLLs"
    );
    for (src, name) in [
        ("LICENSE", "LICENSE"),
        ("ThirdPartyNotices.txt", "ThirdPartyNotices.txt"),
        ("sdk/Godot.md", "README.md"),
    ] {
        godot.push((output.join(src), format!("addons/buttercap/{name}")));
    }
    archive(&bundle("godot"), godot)?;
    archive(&bundle("win-x64"), entries(&output, "ButterCap", dist)?)?;
    archive(
        &bundle("source"),
        entries(root, "ButterCap", sources(root)?)?,
    )
}
