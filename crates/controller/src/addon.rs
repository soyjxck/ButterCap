use crate::owned::{self, OwnedFile, Owner, read_file as read_small};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

const MAX_ADDON: u64 = 4 * 1024 * 1024;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AddonStatus {
    NeedsReShade,
    CustomFolder,
    Ready,
    Installed,
    /// Installed by another ButterCap version. It still works.
    Outdated,
    Conflict,
    MissingPackage,
}

impl AddonStatus {
    pub fn installed(self) -> bool {
        matches!(self, Self::Installed | Self::Outdated)
    }
}

/// Proves which file an install wrote. ReShade loads only `.addon` files, so
/// it ignores this one and any add-on that was moved aside.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AddonRecord {
    version: u32,
    addon_sha256: String,
    #[serde(default, skip_serializing)]
    previous_sha256: Option<String>,
}

/// A user-selected game, never a process handle. Nothing is changed by inspection.
#[derive(Clone, Debug)]
pub struct GameAddon {
    image: PathBuf,
    bits: u8,
    source: PathBuf,
    file: OwnedFile,
    owner: Owner,
    damaged_record: bool,
    status: AddonStatus,
}

impl GameAddon {
    pub fn inspect(image: &Path, addons: &Path) -> io::Result<Self> {
        let game = crate::GameImage::inspect(image)?;
        let bits = game.bits();
        let image = game.image();
        let folder = image.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = format!("ButterCap.addon{bits}");
        let source = addons.join(&name);
        let file = OwnedFile {
            target: folder.join(&name),
            record: folder.join(format!("{name}.json")),
            temporary: folder.join(format!("{name}.new")),
        };
        let config = folder.join("ReShade.ini");
        let package = read_small(&source, MAX_ADDON)
            .ok()
            .filter(|data| !data.is_empty());
        let raw = owned::read_record(&file.record)?;
        let recorded: Option<AddonRecord> = match &raw {
            Some(bytes) => owned::parse_record(
                bytes,
                1,
                "Use the ButterCap version that installed this add-on to change it.",
            )?,
            None => None,
        };
        let damaged_record = raw.is_some() && recorded.is_none();
        let owner = Owner::of(
            &file.target,
            MAX_ADDON,
            package.as_deref(),
            recorded.as_ref().map(|record| record.addon_sha256.as_str()),
            recorded
                .as_ref()
                .and_then(|record| record.previous_sha256.as_deref()),
            &original_name(&name),
        )?;
        // A damaged record is not proof of ownership. Only an exact match
        // with the package allows removal, and we preserve the damaged data.
        if damaged_record && owner != Owner::Current {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "The add-on record is damaged. Check {} before changing this add-on.",
                    file.record.display()
                ),
            ));
        }
        let status = match owner {
            // Removing an installed file must remain possible after
            // ReShade is uninstalled or its configured folder changes.
            Owner::Current => AddonStatus::Installed,
            Owner::Outdated(_) | Owner::Named => AddonStatus::Outdated,
            Owner::Other => AddonStatus::Conflict,
            Owner::Nobody if package.is_none() => AddonStatus::MissingPackage,
            Owner::Nobody if !config.is_file() => AddonStatus::NeedsReShade,
            Owner::Nobody if custom_folder(&config)? => AddonStatus::CustomFolder,
            Owner::Nobody => AddonStatus::Ready,
        };
        Ok(Self {
            image: image.to_owned(),
            bits,
            source,
            file,
            owner,
            damaged_record,
            status,
        })
    }
    pub fn bits(&self) -> u8 {
        self.bits
    }
    pub fn status(&self) -> AddonStatus {
        self.status
    }
    pub fn image(&self) -> &Path {
        &self.image
    }
    pub fn destination(&self) -> &Path {
        &self.file.target
    }
    pub fn file_name(&self) -> &str {
        if self.bits == 64 {
            "ButterCap.addon64"
        } else {
            "ButterCap.addon32"
        }
    }

    /// A separate explicit install action is required for each game, even if its
    /// profile already exists. Never follow a folder named in a game INI file.
    /// This also updates an add-on from another ButterCap version. Return the
    /// new path of one that could only be recognised by name.
    pub fn install(&self) -> io::Result<Option<PathBuf>> {
        crate::check_game(&self.image)?;
        self.require_closed()?;
        self.install_closed()
    }

    fn install_closed(&self) -> io::Result<Option<PathBuf>> {
        let current = self.inspect_again()?;
        if !matches!(self.status, AddonStatus::Ready | AddonStatus::Outdated)
            || self.status != current.status
        {
            return Err(io::Error::other(
                "Check the game setup again. The destination changed.",
            ));
        }
        let bytes = read_small(&self.source, MAX_ADDON)?;
        if bytes.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let record = AddonRecord {
            version: 1,
            addon_sha256: owned::digest(&bytes),
            previous_sha256: None,
        };
        current.file.install(&current.owner, &bytes, &record)
    }

    /// Take away an add-on from any ButterCap version. Return the new path of
    /// one that could only be recognised by name.
    pub fn remove(&self) -> io::Result<Option<PathBuf>> {
        self.require_closed()?;
        self.remove_closed()
    }

    fn remove_closed(&self) -> io::Result<Option<PathBuf>> {
        let current = self.inspect_again()?;
        if !self.status.installed() || !current.status.installed() {
            return Err(io::Error::other(
                "This add-on has changed. It was left in place.",
            ));
        }
        let damaged = current
            .damaged_record
            .then(|| owned::set_aside(&current.file.record))
            .transpose()?;
        let kept = current.file.take_away(&current.owner)?;
        current.file.forget()?;
        Ok(kept.or(damaged))
    }

    fn inspect_again(&self) -> io::Result<Self> {
        let addons = self.source.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let current = Self::inspect(&self.image, addons)?;
        if current.bits != self.bits || !crate::same_path(&current.image, &self.image) {
            return Err(io::Error::other("The game changed. Select its EXE again."));
        }
        Ok(current)
    }

    fn require_closed(&self) -> io::Result<()> {
        if crate::proxy::process_running(&crate::GameImage::inspect(&self.image)?)? {
            return Err(io::Error::other(
                "Close the game before changing its ReShade add-on.",
            ));
        }
        Ok(())
    }
}

/// The version resource of every ButterCap add-on since 0.2.0 holds its own
/// file name directly after this key.
fn original_name(file: &str) -> Vec<u8> {
    format!("OriginalFilename\0{file}\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn custom_folder(path: &Path) -> io::Result<bool> {
    if !path.symlink_metadata()?.is_file() {
        return Ok(true);
    }
    let bytes = read_small(path, 2 * 1024 * 1024)?;
    if bytes.contains(&0) {
        return Ok(true);
    }
    Ok(String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .lines()
        .any(|line| {
            let Some((key, value)) = line.split_once('=') else {
                return false;
            };
            (key.trim().eq_ignore_ascii_case("AddonPath")
                || key.trim().eq_ignore_ascii_case("BasePath"))
                && !matches!(value.trim(), "" | "." | ".\\" | "./")
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owned::tests::{Stop, stopped};
    use std::{collections::BTreeMap, fs};

    struct Game {
        folder: PathBuf,
        addons: PathBuf,
    }

    impl Game {
        fn new() -> Self {
            let root = crate::test_dir("addon");
            let game = Self {
                folder: root.join("game"),
                addons: root.join("addons"),
            };
            for folder in [&game.folder, &game.addons] {
                fs::create_dir(folder).unwrap();
            }
            // Just enough of a 64-bit program to be selected.
            let mut exe = [0u8; 90];
            exe[..2].copy_from_slice(b"MZ");
            exe[60] = 64;
            exe[64..68].copy_from_slice(b"PE\0\0");
            exe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
            exe[84] = 2;
            exe[86] = 2;
            exe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
            fs::write(game.folder.join("Game.exe"), exe).unwrap();
            fs::write(game.folder.join("ReShade.ini"), "").unwrap();
            game.package("old");
            game
        }

        /// The packaged add-on of one ButterCap version, with the name that
        /// its version resource holds.
        fn build(version: &str) -> Vec<u8> {
            let name = original_name("ButterCap.addon64");
            [b"MZ", name.as_slice(), version.as_bytes()].concat()
        }
        fn package(&self, version: &str) {
            fs::write(self.addons.join("ButterCap.addon64"), Self::build(version)).unwrap();
        }
        fn addon(&self) -> GameAddon {
            GameAddon::inspect(&self.folder.join("Game.exe"), &self.addons).unwrap()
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
            let _ = fs::remove_dir_all(self.addons.parent().unwrap());
        }
    }

    #[test]
    fn an_add_on_from_another_version_can_be_updated_and_removed() {
        let game = Game::new();
        let before = game.files();
        assert_eq!(game.addon().install().unwrap(), None);
        assert_eq!(game.addon().status(), AddonStatus::Installed);
        game.package("new");
        let outdated = game.addon();
        assert_eq!(outdated.status(), AddonStatus::Outdated);
        assert_eq!(outdated.install().unwrap(), None);
        assert_eq!(game.addon().status(), AddonStatus::Installed);
        assert_eq!(
            fs::read(outdated.destination()).unwrap(),
            Game::build("new")
        );
        game.package("newest");
        assert_eq!(game.addon().remove().unwrap(), None);
        assert_eq!(game.files(), before);

        // Neither ReShade nor the package is needed to take it away.
        game.addon().install().unwrap();
        fs::remove_file(game.folder.join("ReShade.ini")).unwrap();
        fs::remove_dir_all(&game.addons).unwrap();
        assert_eq!(game.addon().status(), AddonStatus::Installed);
        game.addon().remove().unwrap();
        assert_eq!(game.addon().status(), AddonStatus::MissingPackage);
        assert_eq!(game.files().len(), 1);
    }

    #[test]
    fn an_add_on_without_a_record_is_managed_by_name_and_kept() {
        for update in [false, true] {
            let game = Game::new();
            let mut expected = game.files();
            expected.insert("ButterCap.addon64.kept-1".into(), Game::build("0.6.1"));
            // Versions up to 0.6.1 copied the file and wrote no record.
            fs::write(game.folder.join("ButterCap.addon64"), Game::build("0.6.1")).unwrap();
            let addon = game.addon();
            assert_eq!(addon.status(), AddonStatus::Outdated);
            let kept = Some(game.folder.join("ButterCap.addon64.kept-1"));
            if update {
                assert_eq!(addon.install().unwrap(), kept);
                assert_eq!(game.addon().status(), AddonStatus::Installed);
                assert_eq!(game.addon().remove().unwrap(), None);
            } else {
                assert_eq!(addon.remove().unwrap(), kept);
            }
            assert_eq!(game.files(), expected);
            assert_eq!(game.addon().status(), AddonStatus::Ready);
        }
    }

    #[test]
    fn a_damaged_record_allows_removing_only_the_exact_package() {
        let game = Game::new();
        game.addon().install_closed().unwrap();
        let installed = game.addon();
        fs::write(&installed.file.record, b"{").unwrap();
        game.package("new");
        let before = game.files();
        assert!(installed.inspect_again().is_err());
        assert!(installed.remove_closed().is_err());
        assert_eq!(game.files(), before);

        game.package("old");
        assert_eq!(game.addon().status(), AddonStatus::Installed);
        let kept = game.addon().remove_closed().unwrap().unwrap();
        assert_eq!(fs::read(kept).unwrap(), b"{");
        assert!(!installed.destination().exists());
        assert_eq!(game.addon().status(), AddonStatus::Ready);
    }

    #[test]
    fn a_newer_addon_record_is_preserved_even_with_different_fields() {
        let game = Game::new();
        game.addon().install_closed().unwrap();
        let installed = game.addon();
        fs::write(&installed.file.record, br#"{"Version":2}"#).unwrap();
        let before = game.files();
        assert!(installed.inspect_again().is_err());
        assert!(installed.remove_closed().is_err());
        assert_eq!(game.files(), before);
    }

    #[test]
    fn an_interrupted_change_can_be_repeated() {
        let scenes: [fn(&Game); 4] = [
            |_| {},
            |game| drop(game.addon().install_closed().unwrap()),
            |game| {
                game.addon().install_closed().unwrap();
                game.package("new");
            },
            |game| {
                fs::write(game.folder.join("ButterCap.addon64"), Game::build("0.6.1")).unwrap();
            },
        ];
        for (scene, prepare) in scenes.into_iter().enumerate() {
            for (stop, install) in [
                (Stop::Crash, true),
                (Stop::Crash, false),
                (Stop::Refuse, true),
                (Stop::Refuse, false),
            ] {
                for at in 0.. {
                    let case = format!("scene {scene}, {stop:?} {at}, install {install}");
                    let game = Game::new();
                    prepare(&game);
                    let addon = game.addon();
                    let reached = stopped(at, stop, || {
                        if install {
                            drop(addon.install_closed());
                        } else {
                            drop(addon.remove_closed());
                        }
                    });
                    let kept = || game.files().values().any(|f| *f == Game::build("0.6.1"));
                    assert!(scene != 3 || kept(), "{case}");
                    if scene == 2 && install {
                        // Recover with neither package from the interrupted update.
                        game.package("newest");
                        assert_eq!(game.addon().status(), AddonStatus::Outdated, "{case}");
                    }
                    if game.addon().status() != AddonStatus::Installed {
                        game.addon().install_closed().unwrap();
                    }
                    assert_eq!(game.addon().status(), AddonStatus::Installed, "{case}");
                    if scene == 2 && install {
                        let record: AddonRecord =
                            serde_json::from_slice(&fs::read(&addon.file.record).unwrap()).unwrap();
                        assert!(record.previous_sha256.is_none(), "{case}");
                        assert_eq!(record.addon_sha256, owned::digest(&Game::build("newest")));
                    }
                    game.addon().remove_closed().unwrap();
                    assert!(scene != 3 || kept(), "{case}");
                    let left = game.files();
                    assert!(!left.contains_key("ButterCap.addon64"), "{case}");
                    assert!(
                        !left
                            .keys()
                            .any(|name| name.ends_with(".json") || name.ends_with(".new")),
                        "{case}"
                    );
                    if !reached {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn installation_requires_the_user_action_and_never_overwrites() {
        let dir = crate::test_dir("install");
        let game = std::env::current_exe().unwrap();
        let path = dir.join("Game.exe");
        fs::copy(game, &path).unwrap();
        let package = dir.join("addons");
        fs::create_dir(&package).unwrap();
        let inspect = || GameAddon::inspect(&path, &package).unwrap();
        assert_eq!(inspect().status(), AddonStatus::MissingPackage);
        fs::write(package.join(inspect().file_name()), b"test data").unwrap();
        assert_eq!(inspect().status(), AddonStatus::NeedsReShade);
        let ini = dir.join("ReShade.ini");
        fs::write(&ini, "[ADDON]\nAddonPath=../other").unwrap();
        let custom = inspect();
        assert_eq!(custom.status(), AddonStatus::CustomFolder);
        assert!(custom.install().is_err());
        fs::write(&ini, "[GENERAL]\n").unwrap();
        let ready = inspect();
        assert_eq!(ready.status(), AddonStatus::Ready);
        assert!(!ready.destination().exists());
        fs::write(&ini, "[INSTALL]\nBasePath=elsewhere").unwrap();
        assert!(ready.install().is_err());
        fs::write(&ini, "[ADDON]\nAddonPath=.\\").unwrap();
        inspect().install().unwrap();
        assert_eq!(inspect().status(), AddonStatus::Installed);
        assert!(ready.install().is_err());
        fs::remove_file(&ini).unwrap();
        inspect().remove().unwrap();
        assert_eq!(inspect().status(), AddonStatus::NeedsReShade);
        fs::write(&ini, "[ADDON]\nAddonPath=.\\").unwrap();
        assert_eq!(inspect().status(), AddonStatus::Ready);
        inspect().install().unwrap();
        let installed = inspect();
        fs::write(ready.destination(), b"existing mod").unwrap();
        assert!(installed.remove().is_err());
        assert_eq!(inspect().status(), AddonStatus::Conflict);
        assert!(ready.install().is_err());
        assert_eq!(fs::read(ready.destination()).unwrap(), b"existing mod");
        assert_eq!(fs::read_to_string(ini).unwrap(), "[ADDON]\nAddonPath=.\\");
    }

    #[test]
    fn no_invalid_images_or_remote_destinations() {
        let dir = crate::test_dir("images");
        let image = dir.join("bad.exe");
        fs::write(&image, [0u8; 100]).unwrap();
        for path in [
            image.as_path(),
            Path::new("game.exe"),
            Path::new(r"\\host\share\game.exe"),
            Path::new(r"C:\bad.txt"),
        ] {
            assert!(GameAddon::inspect(path, &dir).is_err());
        }
    }
}
