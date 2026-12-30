//! Build small, unintegrated renderers for exercising the Running games Attach
//! action. The DLL is loaded only when the user selects one of these processes.
use anyhow::{Context, Result};
use std::{fs, path::Path};

pub fn run(root: &Path) -> Result<()> {
    for target in [crate::X64, crate::X86] {
        crate::cargo(
            root,
            "build",
            target,
            &["-p", "buttercap-graphics-test", "--bins"],
        )?;
    }

    let destination = root.join("artifacts/runtime-demo");
    fs::create_dir_all(&destination)?;
    for (bits, target) in [(64, crate::X64), (32, crate::X86)] {
        let release = root.join("artifacts/rust").join(target).join("release");
        for (source, name) in [
            (
                "graphics_test.exe",
                format!("ButterCapRuntimeDemo-{bits}.exe"),
            ),
            ("vulkan_test.exe", format!("ButterCapVulkanDemo-{bits}.exe")),
        ] {
            fs::copy(release.join(source), destination.join(name))
                .with_context(|| format!("Could not stage {source} for {bits}-bit"))?;
        }
    }
    fs::copy(
        root.join("docs/RuntimeDemo.md"),
        destination.join("README.md"),
    )?;
    println!("Runtime demos  {}", destination.display());
    println!("Use --runtime-demo to keep a renderer open until Escape or close.");
    Ok(())
}
