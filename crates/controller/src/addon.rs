use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AddonStatus {
    NeedsReShade,
    CustomFolder,
    Ready,
    Installed,
    Conflict,
    MissingPackage,
}

/// A user-selected game, never a process handle. Nothing is changed by inspection.
#[derive(Clone, Debug)]
pub struct GameAddon {
    image: PathBuf,
    bits: u8,
    source: PathBuf,
    destination: PathBuf,
    status: AddonStatus,
}

impl GameAddon {
    pub fn inspect(image: &Path, addons: &Path) -> io::Result<Self> {
        let bits = crate::GameImage::inspect(image)?.bits();
        let folder = image.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let file = format!("ButterCap.addon{bits}");
        let source = addons.join(&file);
        let destination = folder.join(file);
        let config = folder.join("ReShade.ini");
        let status = if !source.is_file() {
            AddonStatus::MissingPackage
        } else if destination.try_exists()? {
            // Removing the exact installed file must remain possible after
            // ReShade is uninstalled or its configured folder changes.
            if identical_files(&source, &destination)? {
                AddonStatus::Installed
            } else {
                AddonStatus::Conflict
            }
        } else if !config.is_file() {
            AddonStatus::NeedsReShade
        } else if custom_folder(&config)? {
            AddonStatus::CustomFolder
        } else {
            AddonStatus::Ready
        };
        Ok(Self {
            image: image.to_owned(),
            bits,
            source,
            destination,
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
        &self.destination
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
    pub fn install(&self) -> io::Result<()> {
        crate::check_game(&self.image)?;
        self.require_closed()?;
        let current = Self::inspect(
            &self.image,
            self.source.parent().ok_or(io::ErrorKind::InvalidInput)?,
        )?;
        if self.status != AddonStatus::Ready
            || current.status != AddonStatus::Ready
            || self.bits != current.bits
        {
            return Err(io::Error::other(
                "Check the game setup again. The destination changed.",
            ));
        }
        let bytes = read_small(&self.source, 4 * 1024 * 1024)?;
        if bytes.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut target = File::create_new(&self.destination)?;
        if let Err(error) = target.write_all(&bytes).and_then(|_| target.sync_all()) {
            drop(target);
            let _ = std::fs::remove_file(&self.destination);
            return Err(error);
        }
        Ok(())
    }

    /// Only remove a regular file that still matches this exact build.
    pub fn remove(&self) -> io::Result<()> {
        self.require_closed()?;
        if self.status != AddonStatus::Installed
            || !identical_files(&self.source, &self.destination)?
        {
            return Err(io::Error::other(
                "This add-on has changed. It was left in place.",
            ));
        }
        std::fs::remove_file(&self.destination)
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

fn read_small(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn identical_files(left: &Path, right: &Path) -> io::Result<bool> {
    let meta = right.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 || meta.len() != left.metadata()?.len() {
        return Ok(false);
    }
    Ok(read_small(left, meta.len())? == read_small(right, meta.len())?)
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
    use std::fs;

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
