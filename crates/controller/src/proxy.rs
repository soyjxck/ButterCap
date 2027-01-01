//! Managed, reversible installation of the launch-time DXGI proxy.
//!
//! The controller only touches a selected game's directory after an explicit
//! install/remove click. It never opens the game for writing, starts a helper
//! in the game, or modifies a running process. A copy of an existing local
//! `dxgi.dll` is kept beside the game and is restored only when the installed
//! file still matches the ButterCap proxy byte-for-byte.

use super::launch::pe_bits;
use crate::GameImage;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

const PROXY_FILE: &str = "ButterCapDxgiProxy.dll";
const GAME_DLL: &str = "dxgi.dll";
const ORIGINAL_DLL: &str = "dxgi.dll.buttercap-original";
const MANIFEST: &str = "ButterCap.dxgi.proxy.json";
const MANIFEST_VERSION: u32 = 1;
const MAX_MANIFEST: u64 = 16 * 1024;
const MAX_COMPARE: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DxgiProxyState {
    NotInstalled,
    Installed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProxyManifest {
    version: u32,
    executable: PathBuf,
    had_original: bool,
}

struct Paths {
    target: PathBuf,
    original: PathBuf,
    manifest: PathBuf,
    temporary: PathBuf,
}

fn paths(image: &GameImage) -> io::Result<Paths> {
    let directory = image
        .image()
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_owned();
    let temporary = directory.join(format!("{GAME_DLL}.buttercap-new-{}", std::process::id()));
    Ok(Paths {
        target: directory.join(GAME_DLL),
        original: directory.join(ORIGINAL_DLL),
        manifest: directory.join(MANIFEST),
        temporary,
    })
}

fn package_proxy(image: &GameImage, folder: &Path) -> io::Result<PathBuf> {
    let source = folder
        .join("graphics")
        .join(if image.bits() == 64 { "x64" } else { "x86" })
        .join(PROXY_FILE);
    if !source.is_absolute()
        || !source.symlink_metadata().is_ok_and(|m| m.is_file())
        || pe_bits(&source, true).ok() != Some(image.bits())
    {
        return Err(io::Error::other(
            "The matching ButterCap DXGI proxy is missing or has the wrong architecture.",
        ));
    }
    Ok(source)
}

fn read_manifest(path: &Path) -> io::Result<ProxyManifest> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ButterCap proxy manifest is too large.",
        ));
    }
    let manifest: ProxyManifest = serde_json::from_slice(&bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid ButterCap proxy manifest.",
        )
    })?;
    if manifest.version != MANIFEST_VERSION || !manifest.executable.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported ButterCap proxy manifest.",
        ));
    }
    Ok(manifest)
}

fn verify_manifest(manifest: &ProxyManifest, image: &GameImage) -> io::Result<()> {
    if !super::profiles::same_path(&manifest.executable, image.image()) {
        return Err(io::Error::other(
            "This folder already has a ButterCap proxy for another executable.",
        ));
    }
    Ok(())
}

fn read_dll(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_COMPARE {
        return Err(io::Error::other(
            "Expected a regular, reasonably sized DLL.",
        ));
    }
    fs::read(path)
}

fn same_bytes(left: &Path, right: &Path) -> io::Result<bool> {
    Ok(read_dll(left)? == read_dll(right)?)
}

// ReShade commonly owns the game's dxgi.dll. Renaming it as an inert backup
// would disable it. Check the adjacent config and the add-on API export name
// (including before first launch) without loading an untrusted game DLL.
fn check_unmanaged(target: &Path, source: &Path) -> io::Result<()> {
    let bytes = read_dll(target)?;
    if bytes == read_dll(source)? {
        return Err(io::Error::other(
            "A matching dxgi.dll exists without ButterCap ownership metadata. Check the game folder.",
        ));
    }
    const EXPORT: &[u8] = b"ReShadeRegisterAddon\0";
    if target.with_file_name("ReShade.ini").try_exists()?
        || bytes.windows(EXPORT.len()).any(|window| window == EXPORT)
    {
        return Err(io::Error::other(
            "ReShade may use this dxgi.dll. Choose Runtime hook to keep ReShade in place.",
        ));
    }
    Ok(())
}

fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: The paths are NUL-terminated local paths owned until the move
    // returns. Both files stay within the selected game directory.
    unsafe {
        if MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn copy_verified(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    if !same_bytes(from, to)? {
        let _ = fs::remove_file(to);
        return Err(io::Error::other("Copied proxy bytes did not verify."));
    }
    Ok(())
}

/// Return whether this exact game has an intact managed proxy.
pub fn state(image: &GameImage, folder: &Path) -> io::Result<DxgiProxyState> {
    let paths = paths(image)?;
    let source = package_proxy(image, folder)?;
    if !paths.manifest.symlink_metadata().is_ok_and(|m| m.is_file()) {
        if paths.target.try_exists()? {
            check_unmanaged(&paths.target, &source)?;
        }
        return Ok(DxgiProxyState::NotInstalled);
    }
    let manifest = read_manifest(&paths.manifest)?;
    verify_manifest(&manifest, image)?;
    if !paths.target.symlink_metadata().is_ok_and(|m| m.is_file())
        || !same_bytes(&paths.target, &source)?
    {
        return Err(io::Error::other(
            "The managed dxgi.dll was changed or removed; refusing to claim it is active.",
        ));
    }
    if manifest.had_original && !paths.original.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(io::Error::other(
            "The original dxgi.dll backup is missing; refusing to modify this folder.",
        ));
    }
    Ok(DxgiProxyState::Installed)
}

pub fn is_installed(image: &GameImage, folder: &Path) -> io::Result<bool> {
    Ok(state(image, folder)? == DxgiProxyState::Installed)
}

pub(crate) fn process_running(image: &GameImage) -> io::Result<bool> {
    // This is a read-only snapshot used only to avoid replacing a DLL while
    // its selected executable is alive.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut entry = unsafe { std::mem::zeroed::<PROCESSENTRY32W>() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    let mut found = false;
    while more {
        let process =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
        if !process.is_null() {
            let mut buffer = [0u16; 32768];
            let mut length = buffer.len() as u32;
            let ok = unsafe {
                QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    buffer.as_mut_ptr(),
                    &mut length,
                )
            } != 0;
            unsafe { CloseHandle(process) };
            if ok {
                let path = PathBuf::from(OsString::from_wide(&buffer[..length as usize]));
                if super::profiles::same_path(&path, image.image()) {
                    found = true;
                    break;
                }
            }
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    Ok(found)
}

pub fn install(image: &GameImage, folder: &Path) -> io::Result<()> {
    if process_running(image)? {
        return Err(io::Error::other(
            "Close the selected game before installing the DXGI proxy.",
        ));
    }
    let paths = paths(image)?;
    let source = package_proxy(image, folder)?;
    if paths.manifest.exists() {
        if state(image, folder)? == DxgiProxyState::Installed {
            return Ok(());
        }
        return Err(io::Error::other(
            "The existing ButterCap proxy needs repair before it can be replaced.",
        ));
    }
    if paths.original.exists() || paths.temporary.exists() {
        return Err(io::Error::other(
            "A ButterCap backup or temporary proxy already exists in this folder; inspect it before continuing.",
        ));
    }
    let had_original = paths.target.symlink_metadata().is_ok();
    if had_original && !paths.target.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(io::Error::other(
            "The game's dxgi.dll is not a regular file.",
        ));
    }
    if had_original {
        check_unmanaged(&paths.target, &source)?;
        copy_verified(&paths.target, &paths.original)?;
    }
    let result = (|| {
        copy_verified(&source, &paths.temporary)?;
        replace_file(&paths.temporary, &paths.target)?;
        let manifest = ProxyManifest {
            version: MANIFEST_VERSION,
            executable: image.image().to_owned(),
            had_original,
        };
        let data = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| io::Error::other("Could not encode proxy metadata."))?;
        fs::write(&paths.manifest, data)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&paths.temporary);
        let _ = fs::remove_file(&paths.manifest);
        if had_original {
            let _ = fs::copy(&paths.original, &paths.target);
        } else {
            let _ = fs::remove_file(&paths.target);
        }
    }
    result
}

pub fn remove(image: &GameImage, folder: &Path) -> io::Result<()> {
    if process_running(image)? {
        return Err(io::Error::other(
            "Close the selected game before removing the DXGI proxy.",
        ));
    }
    let paths = paths(image)?;
    let source = package_proxy(image, folder)?;
    let manifest = read_manifest(&paths.manifest)?;
    verify_manifest(&manifest, image)?;
    if !paths.target.symlink_metadata().is_ok_and(|m| m.is_file())
        || !same_bytes(&paths.target, &source)?
    {
        return Err(io::Error::other(
            "The installed dxgi.dll differs from this ButterCap build; refusing to overwrite it.",
        ));
    }
    if manifest.had_original {
        if !paths.original.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(io::Error::other("The original dxgi.dll backup is missing."));
        }
        replace_file(&paths.original, &paths.target)?;
    } else {
        fs::remove_file(&paths.target)?;
    }
    fs::remove_file(&paths.manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_reshade_but_allow_removing_an_owned_proxy() {
        let folder = crate::test_dir("reshade-proxy");
        let image = GameImage {
            path: folder.join("game.exe"),
            bits: 64,
        };
        let paths = paths(&image).unwrap();
        let package = folder.join("graphics/x64");
        fs::create_dir_all(&package).unwrap();
        // Only the architecture probe reads this fixture. It is never loaded.
        let mut pe = [0u8; 90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[84] = 2;
        pe[86..88].copy_from_slice(&0x2002u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        fs::write(package.join(PROXY_FILE), pe).unwrap();
        let reshade = b"fixture\0ReShadeRegisterAddon\0more";
        fs::write(&paths.target, reshade).unwrap();
        assert!(
            state(&image, &folder)
                .unwrap_err()
                .to_string()
                .contains("ReShade")
        );
        assert!(
            install(&image, &folder)
                .unwrap_err()
                .to_string()
                .contains("ReShade")
        );
        assert_eq!(fs::read(&paths.target).unwrap(), reshade);
        assert!(!paths.original.exists() && !paths.manifest.exists() && !paths.temporary.exists());

        fs::write(&paths.target, b"old proxy").unwrap();
        fs::write(folder.join("ReShade.ini"), b"").unwrap();
        assert!(
            state(&image, &folder)
                .unwrap_err()
                .to_string()
                .contains("ReShade")
        );
        // Older ButterCap builds could replace ReShade. Existing owners
        // must still be able to restore the original file with this build.
        fs::write(&paths.target, pe).unwrap();
        fs::write(&paths.original, reshade).unwrap();
        fs::write(
            &paths.manifest,
            serde_json::to_vec(&ProxyManifest {
                version: MANIFEST_VERSION,
                executable: image.path.clone(),
                had_original: true,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(state(&image, &folder).unwrap(), DxgiProxyState::Installed);
        remove(&image, &folder).unwrap();
        assert_eq!(fs::read(paths.target).unwrap(), reshade);
        assert!(!paths.manifest.exists() && !paths.original.exists());
    }

    #[test]
    fn managed_names_stay_inside_the_selected_directory() {
        let image = GameImage {
            path: PathBuf::from(r"F:\Games\Demo\game.exe"),
            bits: 64,
        };
        let paths = paths(&image).unwrap();
        assert_eq!(paths.target, Path::new(r"F:\Games\Demo\dxgi.dll"));
        assert_eq!(
            paths.original,
            Path::new(r"F:\Games\Demo\dxgi.dll.buttercap-original")
        );
        assert!(paths.manifest.starts_with(image.image().parent().unwrap()));
        assert!(paths.temporary.starts_with(image.image().parent().unwrap()));
    }
}
