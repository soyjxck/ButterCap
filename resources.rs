//! Shared version, icon and application manifest for the Windows deliverables.
use std::env;
use winresource::{VersionInfo, WindowsResource};

fn main() {
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let label = env::var("CARGO_PKG_NAME").unwrap();
    let x86 = env::var("CARGO_CFG_TARGET_POINTER_WIDTH").as_deref() == Ok("32");
    let (file, title, is_dll) = match label.as_str() {
        "buttercap-app" => ("ButterCap.exe", "ButterCap", false),
        "buttercap-orbit" => ("ButterCapDemo.exe", "ButterCap Orbit demo", false),
        "buttercap-directx" => (
            "ButterCapDirectX.dll",
            "ButterCap for Direct3D 9 and DXGI",
            true,
        ),
        "buttercap-opengl" => ("ButterCapOpenGL.dll", "ButterCap for Windows OpenGL", true),
        "buttercap-dxgi-proxy" => (
            "dxgi.dll",
            "ButterCap launch-time DirectX frame pacing proxy",
            true,
        ),
        "buttercap-native" => (
            "ButterCapNative.dll",
            "ButterCap native frame limiter",
            true,
        ),
        "buttercap-vulkan" => (
            "ButterCapVulkan.dll",
            "ButterCap Vulkan presentation layer",
            true,
        ),
        "buttercap-addon" if x86 => ("ButterCap.addon32", "ButterCap for ReShade (32-bit)", true),
        "buttercap-addon" => ("ButterCap.addon64", "ButterCap for ReShade (64-bit)", true),
        _ => unreachable!(),
    };
    let mut res = WindowsResource::new();
    res.set("ProductName", "ButterCap")
        .set("CompanyName", "ButterCap contributors")
        .set("OriginalFilename", file)
        .set("FileDescription", title)
        .set_version_info(VersionInfo::FILETYPE, if is_dll { 2 } else { 1 });
    if !is_dll {
        println!("cargo:rerun-if-changed=../../assets/ButterCap.ico");
        println!("cargo:rerun-if-changed=../../assets/windows.manifest");
        res.set_icon_with_id("../../assets/ButterCap.ico", "101")
            .set_manifest_file("../../assets/windows.manifest");
    }
    println!("cargo:rerun-if-changed=../../resources.rs");
    res.compile()
        .expect("Windows SDK resource compilation failed");
}
