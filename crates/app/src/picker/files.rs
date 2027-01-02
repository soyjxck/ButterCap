//! The file browser's filesystem and Windows shell operations.
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Desktop, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME, Storage::FileSystem::GetLogicalDrives,
    System::SystemInformation::GetLocalTime,
};

pub(super) struct Entry {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) directory: bool,
}

pub(super) fn desktop() -> Option<PathBuf> {
    // SAFETY: Ask for the current user's redirected Desktop. Copy the shell's
    // NUL-terminated path before releasing its COM allocation.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DONT_VERIFY, None).ok()?;
        let folder = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Some(folder.into())
    }
}

pub(super) fn entries(folder: Option<&Path>, ext: &str) -> io::Result<Vec<Entry>> {
    let Some(folder) = folder else {
        // SAFETY: This parameterless query returns a bit for each mounted drive.
        let drives = unsafe { GetLogicalDrives() };
        if drives == 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok((b'A'..=b'Z')
            .filter(|letter| drives & (1 << (*letter - b'A')) != 0)
            .map(|letter| {
                let name = format!("{}:\\", char::from(letter));
                Entry {
                    path: PathBuf::from(&name),
                    name,
                    directory: true,
                }
            })
            .collect());
    };
    let mut rows = Vec::new();
    for item in fs::read_dir(folder)? {
        let item = item?;
        let path = item.path();
        let kind = item.file_type()?;
        let directory = kind.is_dir() || (kind.is_symlink() && path.is_dir());
        if directory
            || path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case(ext))
        {
            rows.push(Entry {
                path,
                name: item.file_name().to_string_lossy().into_owned(),
                directory,
            });
        }
    }
    rows.sort_by_cached_key(|e| (!e.directory, e.name.to_lowercase()));
    Ok(rows)
}

pub(super) fn export_name() -> String {
    let mut now = SYSTEMTIME::default();
    // SAFETY: GetLocalTime fills the caller-owned structure.
    unsafe { GetLocalTime(&mut now) };
    format!(
        "ButterCap-{:04}{:02}{:02}-{:02}{:02}{:02}.csv",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
}

pub(super) fn resolve_path(folder: Option<&Path>, name: &str) -> io::Result<PathBuf> {
    let name = name.trim().trim_matches('"');
    if name.is_empty() {
        return Err(io::Error::other("Enter a file name or path."));
    }
    let path = Path::new(name);
    let path = folder.map_or_else(|| path.to_owned(), |dir| dir.join(path));
    if !path.is_absolute() {
        return Err(io::Error::other("Choose a drive or enter a full path."));
    }
    std::path::absolute(path)
}

pub(super) fn validate_extension(path: &mut PathBuf, ext: &str) -> io::Result<()> {
    // "Orbit 59.94" and "Mr. Racer" are names without an extension.
    let missing = path.extension().is_none_or(|found| {
        let found = found.as_encoded_bytes();
        found.contains(&b' ') || (!found.is_empty() && found.iter().all(u8::is_ascii_digit))
    });
    if missing {
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(".");
        name.push(ext);
        path.set_file_name(name);
    }
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case(ext))
        || path
            .file_name()
            .is_none_or(|name| name.to_string_lossy().contains(':'))
    {
        return Err(io::Error::other(format!("Choose a .{ext} file.")));
    }
    Ok(())
}

pub(super) fn save_csv(
    path: &Path,
    data: &[u8],
    replace: bool,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    // Publish a complete file, without truncating the old capture on failure.
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    file.write_all(data)?;
    file.flush()?;
    // A slow drive may only answer after the picker was closed.
    if cancelled.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if replace {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .map_err(|err| err.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths_must_resolve_to_a_file_on_a_drive() {
        let folder = Path::new(r"F:\Games");
        assert_eq!(
            resolve_path(Some(folder), r#" "Test.EXE" "#).unwrap(),
            folder.join("Test.EXE")
        );
        assert!(resolve_path(None, "Test.EXE").is_err());
        assert!(resolve_path(Some(folder), "   ").is_err());
        assert_eq!(
            resolve_path(None, r"E:\Games\New.exe").unwrap(),
            Path::new(r"E:\Games\New.exe")
        );
    }

    #[test]
    fn only_add_a_missing_extension() {
        let mut name = PathBuf::from("capture");
        validate_extension(&mut name, "csv").unwrap();
        assert_eq!(name, Path::new("capture.csv"));
        let mut uppercase = PathBuf::from("GAME.EXE");
        validate_extension(&mut uppercase, "exe").unwrap();
        assert_eq!(uppercase, Path::new("GAME.EXE"));
        assert!(validate_extension(&mut uppercase, "csv").is_err());
        for (typed, saved) in [
            ("Orbit 59.94", "Orbit 59.94.csv"),
            ("Mr. Racer", "Mr. Racer.csv"),
        ] {
            let mut name = PathBuf::from(typed);
            validate_extension(&mut name, "csv").unwrap();
            assert_eq!(name, Path::new(saved));
        }
        assert!(validate_extension(&mut PathBuf::from("capture.csv:stream.csv"), "csv").is_err());
    }

    #[test]
    fn listing_includes_folders_and_only_matching_files() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        fs::create_dir(dir.path().join("Games")).unwrap();
        fs::write(dir.path().join("A.EXE"), []).unwrap();
        fs::write(dir.path().join("B.txt"), []).unwrap();
        let rows = entries(Some(dir.path()), "exe").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].directory && rows[0].name == "Games");
        assert!(!rows[1].directory && rows[1].name == "A.EXE");
    }

    #[test]
    fn new_csv_cannot_overwrite_an_existing_capture_without_confirmation() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let file = dir.path().join("frames.csv");
        let (open, cancelled) = (AtomicBool::new(false), AtomicBool::new(true));
        save_csv(&file, b"first", false, &open).unwrap();
        assert!(save_csv(&file, b"second", false, &open).is_err());
        assert!(save_csv(&file, b"second", true, &cancelled).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"first");
        save_csv(&file, b"second", true, &open).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
