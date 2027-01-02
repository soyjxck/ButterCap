//! Include the attribution and license texts distributed with the resolved
//! Windows crates. No user directories or external source code enter the ZIP.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const ACCESSKIT: &[&str] = &[
    include_str!("../../third_party/licenses/accesskit-MIT.txt"),
    include_str!("../../third_party/licenses/accesskit-chromium.txt"),
];
const ANES: &[&str] = &[include_str!("../../third_party/licenses/anes-MIT.txt")];
const LYON: &[&str] = &[include_str!("../../third_party/licenses/lyon-MIT.txt")];
const PLOTTERS: &[&str] = &[include_str!("../../third_party/licenses/plotters-MIT.txt")];
const PROFILING: &[&str] = &[include_str!("../../third_party/licenses/profiling-MIT.txt")];
const SEAHASH: &[&str] = &[include_str!("../../third_party/licenses/seahash-MIT.txt")];
const TAFFY: &[&str] = &[include_str!("../../third_party/licenses/taffy-MIT.txt")];

// Crates published without their license text. The exact version is part of
// the key, so an updated crate needs a new look at its upstream license.
// third_party/licenses/README.md records where each text comes from.
const SUPPLIED: &[(&str, &str, &[&str])] = &[
    ("accesskit", "0.25.2", ACCESSKIT),
    ("accesskit_consumer", "0.39.3", ACCESSKIT),
    ("accesskit_windows", "0.35.3", ACCESSKIT),
    ("anes", "0.1.6", ANES),
    ("lyon_geom", "1.0.20", LYON),
    ("lyon_path", "1.0.19", LYON),
    ("plotters", "0.3.7", PLOTTERS),
    ("plotters-backend", "0.3.7", PLOTTERS),
    ("plotters-svg", "0.3.7", PLOTTERS),
    ("profiling", "1.0.18", PROFILING),
    ("profiling-procmacros", "1.0.18", PROFILING),
    ("seahash", "4.1.0", SEAHASH),
    ("taffy", "0.16.1", TAFFY),
];

// The fork URL and revision in Cargo's source ID can differ from the
// package's upstream repository metadata. Keep the tag as a readable label
// and link to the exact checkout, without Cargo query syntax or local paths.
fn attribution(name: &str, version: &str, source: &str) -> Result<(String, String)> {
    let label = format!("{name} {version}");
    let Some(git) = source.strip_prefix("git+") else {
        return Ok((label, format!("https://crates.io/crates/{name}/{version}")));
    };
    let (url, revision) = git.rsplit_once('#').context("Missing Git revision")?;
    ensure!(
        revision.len() >= 12 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Git revision for {label}"
    );
    let (repo, query) = url.split_once('?').unwrap_or((url, ""));
    let repo = repo.trim_end_matches('/').trim_end_matches(".git");
    ensure!(
        repo.starts_with("https://") && !repo.contains('@'),
        "Expected a public Git source for {label}"
    );
    let reference = query.strip_prefix("tag=").unwrap_or(&revision[..12]);
    Ok((
        format!("{label} [Git {reference}]"),
        format!("{repo}/tree/{revision}"),
    ))
}

fn collect_licenses(dir: &Path, files: &mut BTreeSet<PathBuf>) -> Result<()> {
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
                    files.insert(item?.path());
                }
            } else {
                files.insert(entry.path());
            }
        }
    }
    Ok(())
}

fn license_body(body: &str) -> Option<&str> {
    let body = body.trim();
    // Without native symlinks Git can check out a workspace license link
    // as a one-line path (../../LICENSE-APACHE in GPUI). We collect the
    // checkout's actual licenses separately. Never follow paths from text.
    if body.is_empty() || (body.starts_with("../") && !body.contains('\n')) {
        None
    } else {
        Some(body)
    }
}

/// Every text that applies to one package. A package without any is an error,
/// because most licenses require their text to accompany the binaries.
fn license_texts(
    name: &str,
    version: &str,
    files: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeSet<String>> {
    let mut texts = BTreeSet::new();
    for file in files {
        if !file.is_file() {
            continue;
        }
        let body = fs::read_to_string(&file)
            .with_context(|| format!("Cannot read license for {name} {version}"))?;
        texts.insert(body);
    }
    for (_, _, supplied) in SUPPLIED
        .iter()
        .filter(|(crate_name, at, _)| *crate_name == name && *at == version)
    {
        texts.extend(supplied.iter().map(|text| text.to_string()));
    }
    let texts: BTreeSet<_> = texts
        .iter()
        .filter_map(|body| license_body(&body.replace("\r\n", "\n")).map(str::to_owned))
        .collect();
    ensure!(
        !texts.is_empty(),
        "No license text for {name} {version}. Add the one from its source to third_party/licenses."
    );
    Ok(texts)
}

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
            let Some(source) = pkg["source"].as_str() else {
                continue;
            };
            let name = pkg["name"].as_str().context("Missing package name")?;
            let version = pkg["version"].as_str().context("Missing package version")?;
            // The registry and Git builds of async-task share a name and version.
            let key = (name.to_owned(), version.to_owned(), source.to_owned());
            packages.insert(key, pkg.clone());
        }
    }
    let mut out = String::from(
        "ButterCap uses the following third-party Rust packages, including build and test dependencies.\nEach is distributed under its own terms.\n\n",
    );
    let mut texts = BTreeMap::<String, BTreeSet<String>>::new();
    for ((name, version, source), pkg) in packages {
        let license = pkg["license"].as_str().unwrap_or("See license text");
        let (label, url) = attribution(&name, &version, &source)?;
        out.push_str(&format!("{label}  ({license})\n{url}\n"));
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
        let mut files = BTreeSet::new();
        collect_licenses(dir, &mut files)?;
        if source.starts_with("git+") {
            // The workspace root carries the fork's notices as well as the
            // upstream license shared by the nested crates.
            let checkout = dir
                .ancestors()
                .find(|parent| parent.join(".git").exists())
                .with_context(|| format!("No Git checkout for {label}"))?;
            if checkout != dir {
                collect_licenses(checkout, &mut files)?;
            }
        }
        if let Some(path) = pkg["license_file"].as_str() {
            files.insert(dir.join(path));
        }
        for body in license_texts(&name, &version, files)? {
            texts.entry(body).or_default().insert(label.clone());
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
    out.push_str("\n\n==========================================================\n");
    out.push_str(
        "Rust standard library  (MIT OR Apache-2.0)\nhttps://github.com/rust-lang/rust\n\n",
    );
    out.push_str(include_str!("../../third_party/licenses/rust-MIT.txt"));
    fs::write(output, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_and_registry_attributions_are_distinct() {
        let (registry, url) =
            attribution("async-task", "4.8.0", "registry+https://example.org").unwrap();
        assert_eq!(url, "https://crates.io/crates/async-task/4.8.0");
        let (git, url) = attribution(
            "async-task",
            "4.8.0",
            "git+https://github.com/Veykril/async-task.git?rev=012345abcdef#012345abcdef",
        )
        .unwrap();
        assert_ne!(git, registry);
        assert_eq!(
            url,
            "https://github.com/Veykril/async-task/tree/012345abcdef"
        );
    }

    #[test]
    fn gpui_notice_uses_the_tag_and_full_license_text() {
        let (label, url) = attribution(
            "gpui",
            "0.3.0",
            concat!(
                "git+https://github.com/soyjxck/gpui?tag=v0.3.0-hibiki.1",
                "#dde808e1b48e916968a8e87d6299a87b57ff9852"
            ),
        )
        .unwrap();
        assert!(label.contains("v0.3.0-hibiki.1"));
        assert_eq!(
            url,
            "https://github.com/soyjxck/gpui/tree/dde808e1b48e916968a8e87d6299a87b57ff9852"
        );
        assert_eq!(license_body("../../LICENSE-APACHE\r\n"), None);
        assert_eq!(license_body("../../../LICENSE-APACHE"), None);
        assert_eq!(license_body("Apache License\n"), Some("Apache License"));
    }

    #[test]
    fn a_package_without_a_license_text_is_an_error() {
        assert!(license_texts("unknown", "1.0.0", []).is_err());
        assert_eq!(license_texts("seahash", "4.1.0", []).unwrap().len(), 1);
        // A new version must be compared with its own source first.
        assert!(license_texts("seahash", "4.1.1", []).is_err());
    }

    #[test]
    fn notices_cover_every_package_in_the_lock_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let output = env::current_exe().unwrap().with_file_name("notices.txt");
        write(root, &output).unwrap();
        let notices = fs::read_to_string(&output).unwrap();
        fs::remove_file(output).unwrap();
        let sections: Vec<_> = notices.split("\n\n=====").skip(1).collect();
        for (name, version, texts) in SUPPLIED {
            let label = format!("{name} {version}");
            for text in *texts {
                let body = license_body(text).unwrap();
                assert!(
                    sections
                        .iter()
                        .any(|section| section.contains(&label) && section.contains(body)),
                    "{label} is no longer used, or its text is missing"
                );
            }
        }
        assert!(notices.contains("Copyright (c) 2018 Visly Inc."));
        assert!(notices.contains("Copyright 2015 The Chromium Authors"));
        assert!(notices.contains("Copyright (c) The Rust Project Contributors"));
    }
}
