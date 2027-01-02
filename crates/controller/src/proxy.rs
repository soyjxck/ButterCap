//! Managed, reversible installation of the launch-time DXGI proxy.
//!
//! The controller only touches a selected game's directory after an explicit
//! install/remove click. It never opens the game for writing, starts a helper
//! in the game, or modifies a running process. An existing local `dxgi.dll`
//! is saved beside the game and comes back on removal. Each decision rests on
//! what `dxgi.dll` is at that moment, so a proxy from another ButterCap
//! version stays manageable and a file from anyone else is never lost.

use super::launch::pe_bits;
use crate::{
    GameImage,
    owned::{self, OwnedFile, Owner},
    same_path,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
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
// The linker puts this name in the export table of every proxy so far.
const EXPORT_NAME: &[u8] = b"ButterCapDxgiProxy.dll\0";
const GAME_DLL: &str = "dxgi.dll";
const ORIGINAL_DLL: &str = "dxgi.dll.buttercap-original";
const MANIFEST: &str = "ButterCap.dxgi.proxy.json";
const MANIFEST_VERSION: u32 = 1;
const MAX_DLL: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DxgiProxyState {
    /// `replaces` means that another `dxgi.dll` is here and would stop loading.
    NotInstalled {
        replaces: bool,
    },
    Installed,
    /// Installed by another ButterCap version. It still works.
    Outdated,
    /// The record is here, but ButterCap's `dxgi.dll` is gone or was replaced.
    Stale {
        replaces: bool,
    },
}

impl DxgiProxyState {
    pub fn installed(self) -> bool {
        matches!(self, Self::Installed | Self::Outdated)
    }

    pub fn replaces(self) -> bool {
        matches!(
            self,
            Self::NotInstalled { replaces: true } | Self::Stale { replaces: true }
        )
    }
}

/// What a removal did besides taking the proxy away.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProxyRemoval {
    /// The game has its own `dxgi.dll` back.
    pub restored: bool,
    /// A legacy proxy kept under another name, or an unverified backup.
    pub kept: Option<PathBuf>,
}

// Older versions ignore unknown fields. Keep the version and the full path,
// which they check.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProxyManifest {
    version: u32,
    executable: PathBuf,
    had_original: bool,
    /// Missing in records from versions up to 0.6.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_sha256: Option<String>,
    /// Present only during an update, while either file might be in place.
    #[serde(default, skip_serializing)]
    previous_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_sha256: Option<String>,
}

/// Everything a decision needs, read once.
struct Found {
    dll: OwnedFile,
    original: PathBuf,
    /// Removal must work even if the packaged proxy is missing.
    package: Option<Vec<u8>>,
    manifest: Option<ProxyManifest>,
    owner: Owner,
}

impl Found {
    fn read(image: &GameImage, folder: &Path) -> io::Result<Self> {
        let (dll, original) = paths(image)?;
        let package = package_proxy(image, folder);
        let manifest = read_manifest(&dll.record, image)?;
        let owner = Owner::of(
            &dll.target,
            MAX_DLL,
            package.as_deref(),
            manifest.as_ref().and_then(|m| m.proxy_sha256.as_deref()),
            manifest.as_ref().and_then(|m| m.previous_sha256.as_deref()),
            EXPORT_NAME,
        )?;
        Ok(Self {
            dll,
            original,
            package,
            manifest,
            owner,
        })
    }

    fn package(&self) -> io::Result<&[u8]> {
        self.package.as_deref().ok_or_else(|| {
            io::Error::other(
                "The matching ButterCap DXGI proxy is missing or has the wrong architecture.",
            )
        })
    }

    /// A different file may have appeared at the backup path since installation.
    /// Leave it there without putting it into active use.
    fn verified_backup(&self) -> io::Result<Option<String>> {
        let Some(record) = self.manifest.as_ref().filter(|record| record.had_original) else {
            return Ok(None);
        };
        // Only the original, fully hashless format relied on HadOriginal
        // alone. A missing backup hash in a newer record means it is damaged.
        if record.original_sha256.is_none()
            && (record.proxy_sha256.is_some() || record.previous_sha256.is_some())
        {
            return Ok(None);
        }
        if !self.original.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Ok(None);
        }
        let hash = owned::digest(&read_dll(&self.original)?);
        if record
            .original_sha256
            .as_ref()
            .is_some_and(|expected| *expected != hash)
        {
            return Ok(None);
        }
        Ok(Some(hash))
    }

    /// The saved copy and the DLL in place hold the same data.
    fn same_original(&self) -> bool {
        let size = |path: &Path| {
            path.symlink_metadata()
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
        };
        let (left, right) = (&self.original, &self.dll.target);
        size(left).is_some_and(|n| n <= MAX_DLL)
            && size(left) == size(right)
            && matches!((read_dll(left), read_dll(right)), (Ok(a), Ok(b)) if a == b)
    }

    /// Copy the game's own DLL before it is replaced. An older copy with other
    /// contents keeps its data under a new name.
    fn save_original(&self) -> io::Result<Saved> {
        let mut saved = Saved::default();
        if self.same_original() {
            return Ok(saved);
        }
        if let Ok(meta) = self.original.symlink_metadata() {
            if !meta.is_file() {
                return Err(io::Error::other(
                    "The dxgi.dll backup path is not a regular file.",
                ));
            }
            saved.moved = Some(owned::set_aside(&self.original)?);
        }
        let copied = self.dll.copy(&self.dll.target, &self.original);
        saved.copied = copied.is_ok();
        if copied.is_err() {
            self.undo_save(&saved);
        }
        copied.map(|()| saved)
    }

    // A failed install leaves the folder as it was. The copy goes only if the
    // game's own DLL is certainly still in place.
    fn undo_save(&self, saved: &Saved) {
        if saved.copied && self.same_original() {
            let _ = owned::delete(&self.original);
        }
        if let Some(moved) = &saved.moved {
            let _ = owned::move_file(moved, &self.original, false);
        }
    }
}

#[derive(Default)]
struct Saved {
    copied: bool,
    moved: Option<PathBuf>,
}

fn paths(image: &GameImage) -> io::Result<(OwnedFile, PathBuf)> {
    let directory = image.image().parent().ok_or(io::ErrorKind::InvalidInput)?;
    let dll = OwnedFile {
        target: directory.join(GAME_DLL),
        record: directory.join(MANIFEST),
        temporary: directory.join(format!("{GAME_DLL}.buttercap-new")),
    };
    Ok((dll, directory.join(ORIGINAL_DLL)))
}

fn package_proxy(image: &GameImage, folder: &Path) -> Option<Vec<u8>> {
    let source = folder
        .join("graphics")
        .join(if image.bits() == 64 { "x64" } else { "x86" })
        .join(PROXY_FILE);
    (source.is_absolute()
        && source.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && pe_bits(&source, true).ok() == Some(image.bits()))
    .then(|| read_dll(&source).ok())
    .flatten()
}

fn read_manifest(path: &Path, image: &GameImage) -> io::Result<Option<ProxyManifest>> {
    let Some(bytes) = owned::read_record(path)? else {
        return Ok(None);
    };
    // A damaged record can be cleaned up. It cannot establish that a file at
    // the backup path came from this game, even if the proxy itself is known.
    let manifest = owned::parse_record(
        &bytes,
        MANIFEST_VERSION,
        "A newer ButterCap version installed this proxy. Use that version to change it.",
    )?
    .unwrap_or_else(|| ProxyManifest {
        version: MANIFEST_VERSION,
        executable: image.image().to_owned(),
        had_original: false,
        proxy_sha256: None,
        previous_sha256: None,
        original_sha256: None,
    });
    // The record lies beside the game, so only the file name matters. A moved
    // folder keeps its proxy, and so does a game whose EXE got a new name.
    if let Some(name) = manifest.executable.file_name()
        && !same_path(
            Path::new(name),
            Path::new(image.image().file_name().unwrap_or_default()),
        )
        && path.with_file_name(name).exists()
    {
        return Err(io::Error::other(format!(
            "The ButterCap proxy in this folder belongs to {}. Select that EXE to change it.",
            name.display()
        )));
    }
    Ok(Some(manifest))
}

fn read_dll(path: &Path) -> io::Result<Vec<u8>> {
    owned::read_file(path, MAX_DLL)
}

/// A game with an installed proxy can load it under any launch mode.
pub(crate) fn managed(image: &GameImage) -> io::Result<bool> {
    let (dll, _) = paths(image)?;
    Ok(dll.record.try_exists()? && dll.target.try_exists()?)
}

// ReShade commonly owns the game's dxgi.dll. Renaming it as an inert backup
// would disable it. Check the adjacent config and the add-on API export name
// (including before first launch) without loading an untrusted game DLL.
fn check_replaceable(target: &Path) -> io::Result<()> {
    let bytes = read_dll(target)?;
    if target.with_file_name("ReShade.ini").try_exists()?
        || owned::contains(&bytes, b"ReShadeRegisterAddon\0")
    {
        return Err(io::Error::other(
            "ReShade may use this dxgi.dll. Choose Runtime hook to keep ReShade in place.",
        ));
    }
    if target.metadata()?.permissions().readonly() {
        return Err(io::Error::other(
            "The dxgi.dll in the game folder is read-only. Clear Read-only in its properties first.",
        ));
    }
    Ok(())
}

/// Return what is beside this exact game, whichever ButterCap version put it
/// there.
pub fn state(image: &GameImage, folder: &Path) -> io::Result<DxgiProxyState> {
    let found = Found::read(image, folder)?;
    let replaces = found.owner == Owner::Other;
    Ok(match found.owner {
        Owner::Current => DxgiProxyState::Installed,
        Owner::Outdated(_) | Owner::Named => DxgiProxyState::Outdated,
        _ if found.manifest.is_some() => DxgiProxyState::Stale { replaces },
        _ => {
            found.package()?;
            if replaces {
                check_replaceable(&found.dll.target)?;
            }
            DxgiProxyState::NotInstalled { replaces }
        }
    })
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
                if same_path(&path, image.image()) {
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

fn require_closed(image: &GameImage, action: &str) -> io::Result<()> {
    if process_running(image)? {
        return Err(io::Error::other(format!(
            "Close the selected game before {action} the DXGI proxy."
        )));
    }
    Ok(())
}

// Windows' own text names no file and gives no advice.
fn explain(error: io::Error) -> io::Error {
    if error.get_ref().is_some() {
        return error;
    }
    io::Error::new(
        error.kind(),
        format!(
            "Couldn’t change the game folder. Another program may be using dxgi.dll, or the folder is protected. {error}"
        ),
    )
}

/// Install this build's proxy, or replace one from another version. Return
/// the new path of an older proxy that was recognised by name only.
pub fn install(image: &GameImage, folder: &Path) -> io::Result<Option<PathBuf>> {
    require_closed(image, "installing")?;
    install_closed(image, folder)
}

fn install_closed(image: &GameImage, folder: &Path) -> io::Result<Option<PathBuf>> {
    let found = Found::read(image, folder)?;
    let package = found.package()?;
    let replaces = found.owner == Owner::Other;
    if replaces {
        check_replaceable(&found.dll.target)?;
    }
    let original_sha256 = if replaces {
        Some(owned::digest(&read_dll(&found.dll.target)?))
    } else {
        found.verified_backup()?
    };
    let record = ProxyManifest {
        version: MANIFEST_VERSION,
        executable: image.image().to_owned(),
        had_original: original_sha256.is_some(),
        original_sha256,
        proxy_sha256: Some(owned::digest(package)),
        previous_sha256: None,
    };
    let saved = if replaces {
        found.save_original().map_err(explain)?
    } else {
        Saved::default()
    };
    let result = found.dll.install(&found.owner, package, &record);
    if result.is_err() {
        found.undo_save(&saved);
    }
    result.map_err(explain)
}

/// Take the proxy away and bring back the game's own DLL. This doesn't need
/// the packaged proxy or an anti-cheat check, so it always stays possible.
pub fn remove(image: &GameImage, folder: &Path) -> io::Result<ProxyRemoval> {
    require_closed(image, "removing")?;
    remove_closed(image, folder)
}

fn remove_closed(image: &GameImage, folder: &Path) -> io::Result<ProxyRemoval> {
    let found = Found::read(image, folder)?;
    if found.manifest.is_none() && !found.owner.ours() {
        return Err(io::Error::other(
            "There is no ButterCap DXGI proxy in this game folder.",
        ));
    }
    (|| {
        let (target, original) = (&found.dll.target, &found.original);
        let mut removal = ProxyRemoval::default();
        let restore = found.owner != Owner::Other && found.verified_backup()?.is_some();
        match &found.owner {
            // Someone else's file took the proxy's place. Leave it there and
            // drop the saved copy only if it holds the same data.
            Owner::Other => {
                if found.same_original() && found.verified_backup()?.is_some() {
                    owned::delete(original)?;
                } else if original.is_file() {
                    removal.kept = Some(original.to_owned());
                }
            }
            // One step replaces the proxy with the original.
            Owner::Current | Owner::Outdated(_) if restore => {
                owned::move_file(original, target, true)?;
                removal.restored = true;
            }
            owner => {
                removal.kept = found.dll.take_away(owner)?;
                if restore {
                    owned::move_file(original, target, false)?;
                    removal.restored = true;
                } else if removal.kept.is_none() && original.is_file() {
                    removal.kept = Some(original.to_owned());
                }
            }
        }
        found.dll.forget()?;
        Ok(removal)
    })()
    .map_err(explain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owned::tests::{Stop, stopped};
    use std::{collections::BTreeMap, fs};

    const OWN: &[u8] = b"the game's own dxgi.dll";
    const KEPT: &str = "dxgi.dll.kept-1";

    /// A stand-in for one proxy build. It has the headers and the names that
    /// are read from the file, and it is never loaded.
    fn proxy(version: &str) -> Vec<u8> {
        let mut pe = vec![0u8; 90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[84] = 2;
        pe[86..88].copy_from_slice(&0x2002u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        pe.extend_from_slice(EXPORT_NAME);
        // The runtime looks for this ReShade function, so its name is in
        // every proxy since 0.6.0.
        pe.extend_from_slice(b"ReShadeRegisterAddon\0");
        pe.extend_from_slice(version.as_bytes());
        pe
    }

    struct Game {
        app: PathBuf,
        folder: PathBuf,
        image: GameImage,
    }

    impl Game {
        fn new(own: bool) -> Self {
            let root = crate::test_dir("proxy");
            let folder = root.join("game");
            fs::create_dir(&folder).unwrap();
            let image = GameImage {
                path: folder.join("Game.exe"),
                bits: 64,
            };
            fs::write(image.image(), b"game").unwrap();
            if own {
                fs::write(folder.join(GAME_DLL), OWN).unwrap();
            }
            let game = Self {
                app: root.join("app"),
                folder,
                image,
            };
            game.package("old");
            game
        }

        /// Replace the packaged proxy, as an update of ButterCap does.
        fn package(&self, version: &str) {
            let folder = self.app.join("graphics/x64");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(PROXY_FILE), proxy(version)).unwrap();
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            fs::write(self.folder.join(name), bytes).unwrap();
        }

        /// The files that versions 0.5.0 to 0.6.1 leave after an install.
        fn install_without_hash(&self, version: &str) {
            let own = self.folder.join(GAME_DLL).exists();
            if own {
                fs::rename(self.folder.join(GAME_DLL), self.folder.join(ORIGINAL_DLL)).unwrap();
            }
            self.write(GAME_DLL, &proxy(version));
            let record = serde_json::json!({
                "Version": 1,
                "Executable": self.image.image(),
                "HadOriginal": own,
            });
            self.write(MANIFEST, record.to_string().as_bytes());
        }

        fn state(&self) -> DxgiProxyState {
            state(&self.image, &self.app).unwrap()
        }
        // Skip the slow search for a running game.
        fn install(&self) -> io::Result<Option<PathBuf>> {
            install_closed(&self.image, &self.app)
        }
        fn remove(&self) -> io::Result<ProxyRemoval> {
            remove_closed(&self.image, &self.app)
        }
        fn dll(&self) -> Vec<u8> {
            fs::read(self.folder.join(GAME_DLL)).unwrap()
        }
        fn files(&self) -> BTreeMap<String, Vec<u8>> {
            fs::read_dir(&self.folder)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (
                        entry.file_name().into_string().unwrap(),
                        fs::read(entry.path()).unwrap(),
                    )
                })
                .collect()
        }
    }

    // The interruption test makes hundreds of these.
    impl Drop for Game {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.app.parent().unwrap());
        }
    }

    #[test]
    fn a_changed_or_unrelated_backup_is_never_activated() {
        for own in [true, false] {
            let game = Game::new(own);
            game.install().unwrap();
            game.write(ORIGINAL_DLL, b"replacement");
            game.package("new");
            game.install().unwrap();
            let removed = game.remove().unwrap();
            assert!(!removed.restored);
            assert_eq!(removed.kept, Some(game.folder.join(ORIGINAL_DLL)));
            assert!(!game.folder.join(GAME_DLL).exists());
            assert_eq!(game.files()[ORIGINAL_DLL], b"replacement");
        }
    }

    #[test]
    fn a_changed_proxy_cannot_claim_ownership_by_name_when_its_hash_changed() {
        let game = Game::new(true);
        game.install().unwrap();
        game.write(GAME_DLL, &proxy("edited"));
        assert_eq!(game.state(), DxgiProxyState::Stale { replaces: true });
        let removed = game.remove().unwrap();
        assert!(!removed.restored);
        assert_eq!(game.dll(), proxy("edited"));
        assert_eq!(game.files()[ORIGINAL_DLL], OWN);
    }

    #[test]
    fn a_proxy_from_another_version_can_be_updated_and_removed() {
        for own in [false, true] {
            let game = Game::new(own);
            let before = game.files();
            assert_eq!(game.state(), DxgiProxyState::NotInstalled { replaces: own });
            assert_eq!(game.install().unwrap(), None);
            assert_eq!(game.state(), DxgiProxyState::Installed);

            game.package("new");
            assert_eq!(game.state(), DxgiProxyState::Outdated);
            assert!(game.state().installed());
            let removal = game.remove().unwrap();
            assert_eq!((removal.restored, removal.kept), (own, None));
            assert_eq!(game.files(), before);

            game.package("old");
            game.install().unwrap();
            for version in ["new", "newest"] {
                game.package(version);
                assert_eq!(game.install().unwrap(), None);
                assert_eq!(game.state(), DxgiProxyState::Installed);
                assert_eq!(game.dll(), proxy(version));
            }
            assert_eq!(game.remove().unwrap().restored, own);
            assert_eq!(game.files(), before);
            assert!(game.remove().is_err());
        }
    }

    #[test]
    fn records_without_a_hash_are_managed_by_name_and_the_file_is_kept() {
        for own in [false, true] {
            for update in [false, true] {
                let game = Game::new(own);
                let mut expected = game.files();
                expected.insert(KEPT.into(), proxy("old"));
                game.install_without_hash("old");
                game.package("new");
                assert_eq!(game.state(), DxgiProxyState::Outdated);
                let kept = Some(game.folder.join(KEPT));
                if update {
                    assert_eq!(game.install().unwrap(), kept);
                    assert_eq!(game.state(), DxgiProxyState::Installed);
                    assert_eq!(game.dll(), proxy("new"));
                    // The new record has a hash, so nothing else is kept.
                    let removal = game.remove().unwrap();
                    assert_eq!((removal.restored, removal.kept), (own, None));
                } else {
                    let removal = game.remove().unwrap();
                    assert_eq!((removal.restored, removal.kept), (own, kept));
                }
                assert_eq!(game.files(), expected);
            }
        }
    }

    #[test]
    fn a_proxy_without_a_record_is_not_mistaken_for_the_games_own_dll() {
        let game = Game::new(false);
        game.write(GAME_DLL, &proxy("old"));
        assert_eq!(game.state(), DxgiProxyState::Installed);
        game.package("new");
        assert_eq!(game.state(), DxgiProxyState::Outdated);
        game.install().unwrap();
        assert!(!game.folder.join(ORIGINAL_DLL).exists());
        assert!(!game.remove().unwrap().restored);
        assert_eq!(game.files()[KEPT], proxy("old"));
        assert!(!game.folder.join(GAME_DLL).exists());
    }

    #[test]
    fn a_deleted_or_replaced_proxy_can_be_installed_again_or_cleaned_up() {
        for own in [false, true] {
            for replaced in [false, true] {
                for again in [false, true] {
                    let game = Game::new(own);
                    let mut before = game.files();
                    game.install().unwrap();
                    fs::remove_file(game.folder.join(GAME_DLL)).unwrap();
                    if replaced {
                        game.write(GAME_DLL, b"game update");
                        before.insert(GAME_DLL.into(), b"game update".into());
                        if own {
                            // The saved copy differs from the file in place.
                            let name = if again {
                                format!("{ORIGINAL_DLL}.kept-1")
                            } else {
                                ORIGINAL_DLL.into()
                            };
                            before.insert(name, OWN.into());
                        }
                    }
                    assert_eq!(game.state(), DxgiProxyState::Stale { replaces: replaced });
                    if again {
                        game.install().unwrap();
                        assert_eq!(game.state(), DxgiProxyState::Installed);
                        assert_eq!(game.remove().unwrap().restored, own || replaced);
                    } else {
                        assert_eq!(game.remove().unwrap().restored, own && !replaced);
                    }
                    assert_eq!(game.files(), before);
                    assert_eq!(
                        game.state(),
                        DxgiProxyState::NotInstalled {
                            replaces: own || replaced
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn every_interruption_keeps_each_file_and_leaves_a_way_out() {
        type Prepare = fn(&Game);
        let scenes: [(&str, Prepare); 7] = [
            ("nothing installed", |_| {}),
            ("installed", |game| drop(game.install().unwrap())),
            ("older version", |game| {
                game.install().unwrap();
                game.package("new");
            }),
            ("no hash", |game| {
                game.install_without_hash("old");
                game.package("new");
            }),
            ("deleted", |game| {
                game.install().unwrap();
                fs::remove_file(game.folder.join(GAME_DLL)).unwrap();
            }),
            ("replaced", |game| {
                game.install().unwrap();
                game.write(GAME_DLL, b"game update");
            }),
            // Left behind by a failed install in versions up to 0.6.1.
            ("old copy", |game| {
                if let Ok(own) = fs::read(game.folder.join(GAME_DLL)) {
                    game.write(ORIGINAL_DLL, &own);
                }
            }),
        ];
        for (scene, prepare) in scenes {
            for (own, stop, install) in [
                (false, Stop::Crash, true),
                (false, Stop::Crash, false),
                (true, Stop::Crash, true),
                (true, Stop::Crash, false),
                (true, Stop::Refuse, true),
                (true, Stop::Refuse, false),
            ] {
                for at in 0.. {
                    let case = format!("{scene}, own {own}, install {install}, {stop:?} {at}");
                    let game = Game::new(own);
                    prepare(&game);
                    let before = game.files();
                    // Only a proxy with its bytes on record may disappear.
                    let keep: Vec<_> = before
                        .iter()
                        .filter(|(name, bytes)| {
                            *name != MANIFEST
                                && (scene == "no hash" || !owned::contains(bytes, EXPORT_NAME))
                        })
                        .map(|(_, bytes)| bytes.clone())
                        .collect();
                    let check = |when: &str| {
                        let files = game.files();
                        for bytes in &keep {
                            assert!(files.values().any(|file| file == bytes), "{case}, {when}");
                        }
                    };
                    let mut failed = false;
                    let reached = stopped(at, stop, || {
                        failed = if install {
                            game.install().is_err()
                        } else {
                            game.remove().is_err()
                        };
                    });
                    check("after the interruption");

                    let state = game.state();
                    if install && failed {
                        // A refused update leaves a proxy that works. Any
                        // other refused install changes nothing at all.
                        if matches!(scene, "installed" | "older version" | "no hash") {
                            assert!(state.installed(), "{case}: {state:?}");
                        } else {
                            assert_eq!(game.files(), before, "{case}");
                        }
                    }
                    if !matches!(state, DxgiProxyState::NotInstalled { .. }) {
                        // Removal works from here, without installing again.
                        let other = Game::new(false);
                        for (name, bytes) in game.files() {
                            other.write(&name, &bytes);
                        }
                        // Another update can arrive before recovery. Neither
                        // the old file nor its replacement then matches the package.
                        other.package("newest");
                        if scene == "older version" && install {
                            assert_eq!(other.state(), DxgiProxyState::Outdated, "{case}");
                        }
                        other.remove().unwrap();
                        let state = other.state();
                        assert!(
                            matches!(state, DxgiProxyState::NotInstalled { .. }),
                            "{case}: {state:?}"
                        );
                    }

                    game.install().unwrap();
                    assert_eq!(game.state(), DxgiProxyState::Installed, "{case}");
                    check("after the retry");
                    game.remove().unwrap();
                    check("after the removal");
                    let files = game.files();
                    assert!(
                        !files
                            .keys()
                            .any(|name| name == MANIFEST || name.contains("buttercap-new")),
                        "{case}"
                    );
                    if own {
                        let expected = if scene == "replaced" {
                            b"game update"
                        } else {
                            OWN
                        };
                        assert_eq!(files[GAME_DLL], expected, "{case}");
                    }
                    if !reached {
                        assert!(at >= 3 || !install, "{case}");
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn a_failed_install_can_be_repeated_once_its_cause_is_gone() {
        use std::os::windows::fs::OpenOptionsExt;
        let game = Game::new(true);
        let before = game.files();
        let own = game.folder.join(GAME_DLL);

        // A launcher in the same folder can hold the DLL open.
        const FILE_SHARE_READ: u32 = 1;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&own)
            .unwrap();
        let error = game.install().unwrap_err().to_string();
        assert!(error.contains("may be using dxgi.dll"), "{error}");
        assert_eq!(game.files(), before);
        drop(held);

        let read_only = |value| {
            let mut permissions = fs::metadata(&own).unwrap().permissions();
            permissions.set_readonly(value);
            fs::set_permissions(&own, permissions).unwrap();
        };
        read_only(true);
        assert!(
            game.install()
                .unwrap_err()
                .to_string()
                .contains("read-only")
        );
        assert!(state(&game.image, &game.app).is_err());
        assert_eq!(game.files(), before);
        read_only(false);
        game.install().unwrap();
        assert!(game.remove().unwrap().restored);
        assert_eq!(game.files(), before);
    }

    #[test]
    fn moved_and_renamed_games_keep_their_proxy() {
        for own in [false, true] {
            let mut game = Game::new(own);
            let before = game.files();
            game.install().unwrap();
            let moved = game.folder.with_file_name("moved");
            fs::rename(&game.folder, &moved).unwrap();
            game.image.path = moved.join("GAME.EXE");
            game.folder = moved;
            assert_eq!(game.state(), DxgiProxyState::Installed);
            // Another EXE in the folder doesn't take over the proxy.
            game.image.path = game.folder.join("Editor.exe");
            fs::write(game.image.image(), b"editor").unwrap();
            for error in [
                state(&game.image, &game.app).unwrap_err(),
                game.install().unwrap_err(),
                game.remove().unwrap_err(),
            ] {
                assert!(error.to_string().contains("belongs to Game.exe"), "{error}");
            }
            fs::remove_file(game.image.image()).unwrap();
            // A game update renamed the EXE.
            game.image.path = game.folder.join("Game2.exe");
            fs::rename(game.folder.join("Game.exe"), game.image.image()).unwrap();
            assert_eq!(game.state(), DxgiProxyState::Installed);
            assert_eq!(game.remove().unwrap().restored, own);
            fs::rename(game.image.image(), game.folder.join("Game.exe")).unwrap();
            assert_eq!(game.files(), before);
        }
    }

    #[test]
    fn removal_needs_neither_the_packaged_proxy_nor_the_saved_original() {
        let game = Game::new(true);
        game.install().unwrap();
        fs::remove_dir_all(&game.app).unwrap();
        assert_eq!(game.state(), DxgiProxyState::Installed);
        fs::remove_file(game.folder.join(ORIGINAL_DLL)).unwrap();
        assert_eq!(game.state(), DxgiProxyState::Installed);
        assert_eq!(game.remove().unwrap(), ProxyRemoval::default());
        assert_eq!(game.files().len(), 1);
        let error = state(&game.image, &game.app).unwrap_err().to_string();
        assert!(error.contains("missing"), "{error}");

        let game = Game::new(true);
        game.install_without_hash("old");
        fs::remove_dir_all(&game.app).unwrap();
        assert!(game.state().installed());
        assert!(game.remove().unwrap().restored);
        assert_eq!(game.dll(), OWN);
    }

    #[test]
    fn older_versions_can_read_the_record() {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Before {
            version: u32,
            executable: PathBuf,
            had_original: bool,
        }
        let game = Game::new(true);
        game.install().unwrap();
        let record: Before = serde_json::from_slice(&game.files()[MANIFEST]).unwrap();
        assert!(record.version == 1 && record.had_original);
        assert_eq!(record.executable, game.image.image());
    }

    #[test]
    fn a_damaged_record_never_authorizes_restoring_a_backup() {
        for update in [false, true] {
            for damage in [b"{".as_slice(), br#"{"Version":1,"HadOriginal":true}"#] {
                let game = Game::new(true);
                game.install().unwrap();
                game.write(ORIGINAL_DLL, b"unrelated");
                game.write(MANIFEST, damage);
                if update {
                    game.package("new");
                    assert_eq!(game.state(), DxgiProxyState::Outdated);
                    assert_eq!(game.install().unwrap(), Some(game.folder.join(KEPT)));
                    assert_eq!(game.files()[KEPT], proxy("old"));
                }
                let removal = game.remove().unwrap();
                assert!(!removal.restored);
                assert_eq!(removal.kept, Some(game.folder.join(ORIGINAL_DLL)));
                assert_eq!(game.files()[ORIGINAL_DLL], b"unrelated");
                assert!(!game.folder.join(GAME_DLL).exists());
            }
        }

        // A newer record missing one digest is not a hashless legacy record.
        let game = Game::new(true);
        game.install().unwrap();
        let mut record: ProxyManifest = serde_json::from_slice(&game.files()[MANIFEST]).unwrap();
        record.original_sha256 = None;
        game.write(MANIFEST, &serde_json::to_vec(&record).unwrap());
        assert!(!game.remove().unwrap().restored);
        assert_eq!(game.files()[ORIGINAL_DLL], OWN);
    }

    #[test]
    fn a_newer_record_is_left_alone_even_if_the_schema_changes() {
        let game = Game::new(true);
        game.install().unwrap();
        for record in [
            br#"{"Version":2,"Executable":"C:\\Game.exe","HadOriginal":true}"#.as_slice(),
            br#"{"Version":2}"#,
        ] {
            game.write(MANIFEST, record);
            let before = game.files();
            assert!(state(&game.image, &game.app).is_err());
            assert!(game.install().is_err() && game.remove().is_err());
            assert_eq!(game.files(), before);
        }
    }

    #[test]
    fn a_running_game_is_never_changed() {
        let game = Game::new(true);
        let image = GameImage {
            path: std::env::current_exe().unwrap(),
            bits: 64,
        };
        for error in [
            install(&image, &game.app).unwrap_err(),
            remove(&image, &game.app).unwrap_err(),
        ] {
            assert!(error.to_string().contains("Close the selected game"));
        }
    }

    #[test]
    fn preserve_reshade_but_allow_removing_an_owned_proxy() {
        let game = Game::new(false);
        let reshade = b"fixture\0ReShadeRegisterAddon\0more";
        game.write(GAME_DLL, reshade);
        let before = game.files();
        let refused = || {
            for error in [
                state(&game.image, &game.app).unwrap_err(),
                game.install().unwrap_err(),
            ] {
                assert!(error.to_string().contains("ReShade"), "{error}");
            }
        };
        refused();
        assert_eq!(game.files(), before);
        game.write(GAME_DLL, b"another wrapper");
        game.write("ReShade.ini", b"");
        refused();

        // ReShade's installer replaced the proxy. Only the record can go.
        game.write(GAME_DLL, reshade);
        let before = game.files();
        game.write(
            MANIFEST,
            serde_json::json!({
                "Version": 1, "Executable": game.image.image(), "HadOriginal": false,
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(game.state(), DxgiProxyState::Stale { replaces: true });
        assert!(game.install().unwrap_err().to_string().contains("ReShade"));
        assert_eq!(game.remove().unwrap(), ProxyRemoval::default());
        assert_eq!(game.files(), before);

        // Older ButterCap builds could replace ReShade. Existing owners
        // must still be able to restore the original file with this build.
        game.install_without_hash("old");
        assert_eq!(game.state(), DxgiProxyState::Installed);
        assert!(game.remove().unwrap().restored);
        assert_eq!(game.files(), before);
    }

    #[test]
    fn managed_names_stay_inside_the_selected_directory() {
        let image = GameImage {
            path: PathBuf::from(r"F:\Games\Demo\game.exe"),
            bits: 64,
        };
        let (dll, original) = paths(&image).unwrap();
        assert_eq!(dll.target, Path::new(r"F:\Games\Demo\dxgi.dll"));
        assert_eq!(
            original,
            Path::new(r"F:\Games\Demo\dxgi.dll.buttercap-original")
        );
        for path in [dll.record, dll.temporary] {
            assert_eq!(path.parent(), image.image().parent());
        }
    }
}
