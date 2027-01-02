//! The files ButterCap puts beside a game: recognise them, replace them and
//! take them away again without losing anyone else's file.
//!
//! Every build has different bytes, so an install also records the SHA-256 of
//! what it wrote. Versions up to 0.6.1 recorded no hash. A name inside their
//! files is enough to move such a file aside, but never to delete it.
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const MAX_RECORD: u64 = 16 * 1024;

/// Who put a file beside the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Nobody,
    /// Not ButterCap's. Never deleted, and saved before it is replaced.
    Other,
    /// Only a name inside the file points to ButterCap.
    Named,
    /// Identical to this build, or verified with no newer package available.
    Current,
    /// The digest of the installed file, verified against the install record.
    Outdated(String),
}

impl Owner {
    pub(crate) fn ours(&self) -> bool {
        matches!(self, Self::Named | Self::Current | Self::Outdated(_))
    }

    /// `name` is text that only ButterCap's own file contains. The file is
    /// read as data and never loaded.
    pub(crate) fn of(
        path: &Path,
        limit: u64,
        package: Option<&[u8]>,
        recorded: Option<&str>,
        previous: Option<&str>,
        name: &[u8],
    ) -> io::Result<Self> {
        let meta = match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Nobody),
            meta => meta?,
        };
        if !meta.is_file() || meta.len() > limit {
            return Ok(Self::Other);
        }
        let bytes = read_file(path, limit)?;
        Ok(if package.is_some_and(|package| package == bytes) {
            Self::Current
        } else if let Some(recorded) = recorded {
            let hash = digest(&bytes);
            if recorded != hash && previous != Some(hash.as_str()) {
                Self::Other
            } else if package.is_none() {
                Self::Current
            } else {
                Self::Outdated(hash)
            }
        } else if bytes.starts_with(b"MZ") && contains(&bytes, name) {
            Self::Named
        } else {
            Self::Other
        })
    }
}

/// Only inspect plain files. Bound both the initial allocation and the actual
/// read in case a file is still growing.
pub(crate) fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(crate) fn read_record(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match read_file(path, MAX_RECORD) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Check the version before requiring any fields specific to today's format.
/// A damaged record conveys no ownership. An unsupported version must be left alone.
pub(crate) fn parse_record<T: DeserializeOwned>(
    bytes: &[u8],
    version: u32,
    unsupported: &'static str,
) -> io::Result<Option<T>> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Ok(None);
    };
    let Some(found) = value.get("Version") else {
        return Ok(None);
    };
    if found.as_u64() != Some(version.into()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, unsupported));
    }
    Ok(serde_json::from_value(value).ok())
}

fn encode_record(record: &impl Serialize) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec_pretty(record)?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(io::Error::other(
            "The game path is too long for the install record.",
        ));
    }
    Ok(bytes)
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn contains(bytes: &[u8], text: &[u8]) -> bool {
    bytes.windows(text.len()).any(|window| window == text)
}

/// One of ButterCap's files and the record that proves who wrote it. All
/// three paths share the game's folder.
#[derive(Clone, Debug)]
pub(crate) struct OwnedFile {
    pub(crate) target: PathBuf,
    pub(crate) record: PathBuf,
    /// Unfinished files. A leftover is overwritten by the next attempt.
    pub(crate) temporary: PathBuf,
}

impl OwnedFile {
    /// Put this build's file in place and record it. Return the new path of
    /// an older file that was recognised by name only.
    pub(crate) fn install(
        &self,
        owner: &Owner,
        bytes: &[u8],
        record: &impl Serialize,
    ) -> io::Result<Option<PathBuf>> {
        let final_record = encode_record(record)?;
        match owner {
            // Write the record first and swap the file in last. Until then
            // the game's own file is untouched, and a leftover record can be
            // installed again or removed.
            Owner::Nobody | Owner::Other => {
                let previous = read_record(&self.record)?;
                self.put(&final_record, &self.record, previous.is_some())?;
                let result = self.put(bytes, &self.target, *owner == Owner::Other);
                if result.is_err() {
                    let _ = match previous {
                        Some(previous) => self.put(&previous, &self.record, true),
                        None => delete(&self.record),
                    };
                }
                result.map(|()| None)
            }
            // An interruption on either side of the swap must leave the file
            // verifiable even after another ButterCap update. Keep both hashes
            // until the new file is in place, then retire the old one.
            Owner::Current | Owner::Outdated(_) => {
                if let Owner::Outdated(previous) = owner {
                    #[derive(Serialize)]
                    struct Update<'a, T> {
                        #[serde(flatten)]
                        record: &'a T,
                        #[serde(rename = "PreviousSha256")]
                        previous: &'a str,
                    }
                    let pending = encode_record(&Update { record, previous })?;
                    self.put(&pending, &self.record, true)?;
                    self.put(bytes, &self.target, true)?;
                }
                self.put(&final_record, &self.record, true)?;
                Ok(None)
            }
            Owner::Named => {
                let old = set_aside(&self.target)?;
                if let Err(error) = self.put(bytes, &self.target, false) {
                    let _ = move_file(&old, &self.target, false);
                    return Err(error);
                }
                self.put(&final_record, &self.record, true)?;
                Ok(Some(old))
            }
        }
    }

    /// Take ButterCap's file away. Return its new path if it was recognised by
    /// name only. Call `forget` last, so an interrupted removal can be repeated.
    pub(crate) fn take_away(&self, owner: &Owner) -> io::Result<Option<PathBuf>> {
        match owner {
            Owner::Nobody | Owner::Other => Ok(None),
            Owner::Named => set_aside(&self.target).map(Some),
            Owner::Current | Owner::Outdated(_) => delete(&self.target).map(|()| None),
        }
    }

    pub(crate) fn forget(&self) -> io::Result<()> {
        let _ = delete(&self.temporary);
        delete(&self.record)
    }

    // Write a complete file first, then move it into place. An interruption
    // leaves the old file or the new one, never half of one.
    fn put(&self, bytes: &[u8], to: &Path, replace: bool) -> io::Result<()> {
        self.staged(to, replace, || {
            let mut file = File::create_new(&self.temporary)?;
            step()?;
            file.write_all(bytes)?;
            file.sync_all()
        })
    }

    /// Copy someone else's file, including its dates and attributes. The copy
    /// must be on disk before its original is replaced.
    pub(crate) fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.staged(to, false, || {
            fs::copy(from, &self.temporary)?;
            step()?;
            File::options()
                .write(true)
                .open(&self.temporary)?
                .sync_all()?;
            if fs::read(&self.temporary)? != fs::read(from)? {
                return Err(io::Error::other("The copied file did not verify."));
            }
            Ok(())
        })
    }

    fn staged(
        &self,
        to: &Path,
        replace: bool,
        write: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        delete(&self.temporary)?;
        let result = write().and_then(|()| move_file(&self.temporary, to, replace));
        if result.is_err() {
            let _ = delete(&self.temporary);
        }
        result
    }
}

/// Rename a file to the first free `.kept-N` name beside it.
pub(crate) fn set_aside(path: &Path) -> io::Result<PathBuf> {
    for n in 1..1000 {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".kept-{n}"));
        let kept = PathBuf::from(name);
        match move_file(path, &kept, false) {
            Ok(()) => return Ok(kept),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

pub(crate) fn move_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    step()?;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(from), wide(to));
    let replace = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        0
    };
    // SAFETY: The paths are NUL-terminated local paths owned until the move
    // returns. Both files stay within the selected game directory.
    unsafe {
        if MoveFileExW(from.as_ptr(), to.as_ptr(), replace | MOVEFILE_WRITE_THROUGH) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Delete one of ButterCap's own files. A missing file is already gone.
pub(crate) fn delete(path: &Path) -> io::Result<()> {
    step()?;
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

// Every change to a game folder passes here first, so the tests can stop an
// operation at each of them.
fn step() -> io::Result<()> {
    #[cfg(test)]
    tests::step()?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Stop {
        /// Nothing after this point runs, as when the PC loses power.
        Crash,
        /// Windows refuses one change. ButterCap can still clean up.
        Refuse,
    }

    thread_local! {
        static STOP: Cell<Option<(usize, Stop)>> = const { Cell::new(None) };
    }

    pub(super) fn step() -> io::Result<()> {
        match STOP.take() {
            Some((0, Stop::Crash)) => resume_unwind(Box::new(Stop::Crash)),
            Some((0, Stop::Refuse)) => Err(io::ErrorKind::PermissionDenied.into()),
            Some((left, stop)) => {
                STOP.set(Some((left - 1, stop)));
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Run `work` and stop it just before change number `at`. Return false
    /// once `work` finishes without making that many changes.
    pub(crate) fn stopped(at: usize, stop: Stop, work: impl FnOnce()) -> bool {
        STOP.set(Some((at, stop)));
        let _ = catch_unwind(AssertUnwindSafe(work));
        STOP.take().is_none()
    }

    fn fixture(case: &str) -> OwnedFile {
        let folder = crate::test_dir(case);
        OwnedFile {
            target: folder.join("file.dll"),
            record: folder.join("file.json"),
            temporary: folder.join("file.new"),
        }
    }

    #[test]
    fn ownership_rests_on_the_bytes_before_the_name() {
        let file = fixture("owner");
        let owner = |package, recorded| {
            Owner::of(&file.target, 100, package, recorded, None, b"ButterCap\0").unwrap()
        };
        assert_eq!(owner(None, None), Owner::Nobody);
        let old = b"MZ old ButterCap\0 build".as_slice();
        fs::write(&file.target, old).unwrap();
        let hash = digest(old);
        assert_eq!(hash.len(), 64);
        for (package, recorded, expected) in [
            (Some(old), None, Owner::Current),
            (
                Some(b"new".as_slice()),
                Some(hash.as_str()),
                Owner::Outdated(hash.clone()),
            ),
            (None, Some(hash.as_str()), Owner::Current),
            (Some(b"new"), None, Owner::Named),
            (Some(b"new"), Some("0123"), Owner::Other),
        ] {
            assert_eq!(owner(package, recorded), expected);
        }
        // No record or hash makes someone else's file ButterCap's.
        fs::write(&file.target, b"a mod for ButterCap\0").unwrap();
        assert_eq!(owner(Some(b"new"), None), Owner::Other);
        assert_eq!(owner(Some(b"new"), Some(&hash)), Owner::Other);
        fs::write(&file.target, [0; 101]).unwrap();
        assert_eq!(owner(None, None), Owner::Other);
        fs::remove_file(&file.target).unwrap();
        fs::create_dir(&file.target).unwrap();
        assert_eq!(owner(None, None), Owner::Other);
    }

    #[test]
    fn files_are_set_aside_under_the_first_free_name() {
        let file = fixture("aside");
        for (n, text) in ["first", "second"].into_iter().enumerate() {
            fs::write(&file.target, text).unwrap();
            let kept = set_aside(&file.target).unwrap();
            assert_eq!(
                kept,
                file.target
                    .with_file_name(format!("file.dll.kept-{}", n + 1))
            );
        }
        let kept = |n| fs::read(file.target.with_file_name(format!("file.dll.kept-{n}"))).unwrap();
        assert_eq!((kept(1), kept(2)), (b"first".into(), b"second".into()));
        assert!(!file.target.exists());
    }

    #[test]
    fn a_file_that_appeared_meanwhile_is_not_replaced() {
        let file = fixture("no-replace");
        fs::write(&file.target, "someone else's").unwrap();
        let error = file
            .install(&Owner::Nobody, b"ours", &serde_json::json!({}))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&file.target).unwrap(), b"someone else's");
        assert!(!file.record.exists() && !file.temporary.exists());
    }
}
