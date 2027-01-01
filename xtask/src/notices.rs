//! Include the attribution and license texts distributed with the resolved
//! Windows crates. No user directories or external source code enter the ZIP.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    process::Command,
};

pub fn write(root: &Path, output: &Path) -> Result<()> {
    let mut packages = BTreeMap::new();
    for target in [super::X64, super::X86] {
        let data = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .current_dir(root)
            .args([
                "metadata",
                "--locked",
                "--format-version=1",
                "--filter-platform",
                target,
            ])
            .output()?;
        ensure!(
            data.status.success(),
            "Cargo metadata failed. {}",
            String::from_utf8_lossy(&data.stderr)
        );
        let metadata: Value = serde_json::from_slice(&data.stdout)?;
        for pkg in metadata["packages"]
            .as_array()
            .context("Missing package list")?
        {
            if pkg["source"].is_null() {
                continue;
            }
            let label = format!(
                "{} {}",
                pkg["name"].as_str().unwrap(),
                pkg["version"].as_str().unwrap()
            );
            packages.insert(label, pkg.clone());
        }
    }
    let mut out = String::from(
        "ButterCap uses the following third-party Rust packages, including build and test dependencies.\nEach is distributed under its own terms.\n\n",
    );
    let mut texts = BTreeMap::<String, BTreeSet<String>>::new();
    for (label, pkg) in packages {
        let name = pkg["name"].as_str().unwrap();
        let version = pkg["version"].as_str().unwrap();
        let license = pkg["license"].as_str().unwrap_or("See license text");
        out.push_str(&format!(
            "{label}  ({license})\nhttps://crates.io/crates/{name}/{version}\n"
        ));
        if let Some(authors) = pkg["authors"].as_array() {
            for author in authors.iter().filter_map(|v| v.as_str()) {
                out.push_str(author);
                out.push('\n');
            }
        }
        out.push('\n');
        let dir = Path::new(pkg["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap();
        let mut files = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if [
                "LICENSE",
                "LICENCE",
                "COPYING",
                "NOTICE",
                "COPYRIGHT",
                "UNLICENSE",
            ]
            .iter()
            .any(|prefix| file.starts_with(prefix))
            {
                if entry.file_type()?.is_dir() {
                    for item in fs::read_dir(entry.path())? {
                        files.push(item?.path());
                    }
                } else {
                    files.push(entry.path());
                }
            }
        }
        if let Some(path) = pkg["license_file"].as_str() {
            files.push(dir.join(path));
        }
        for file in files {
            if !file.is_file() {
                continue;
            }
            let body = fs::read_to_string(&file)
                .with_context(|| format!("Cannot read license for {label}"))?
                .replace("\r\n", "\n");
            if !body.trim().is_empty() {
                texts
                    .entry(body.trim().to_owned())
                    .or_default()
                    .insert(label.clone());
            }
        }
    }
    for (body, labels) in texts {
        out.push_str("\n\n==========================================================\n");
        out.push_str(&labels.into_iter().collect::<Vec<_>>().join(", "));
        out.push_str("\n\n");
        out.push_str(&body);
        out.push('\n');
    }
    out.push_str("\n\n==========================================================\n");
    out.push_str("MinHook and its HDE32/HDE64 components\n\n");
    out.push_str(include_str!("../../third_party/minhook/LICENSE.txt"));
    out.push('\n');
    out.push_str("\n\n==========================================================\n");
    out.push_str("GlassCap runtime injection technique\n\n");
    out.push_str(include_str!("../../third_party/glasscap/LICENSE.txt"));
    out.push_str("\n\nReShade add-on interface\n\n");
    out.push_str(include_str!("../../third_party/reshade/LICENSE.md"));
    out.push('\n');
    fs::write(output, out)?;
    Ok(())
}
