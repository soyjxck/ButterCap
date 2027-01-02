//! Install only after the user chose Install & restart and the GUI closed.
//! The verified archive stays in memory until then. No shell or helper EXE.
use super::lock::Lock;
use crate::i18n::tr;
use anyhow::{Context, Result, bail, ensure};
use buttercap_controller::{WINDOWS_FILES, same_path};
use semver::Version;
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    os::windows::ffi::OsStrExt,
    os::windows::fs::MetadataExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows_sys::Win32::System::LibraryLoader::{
    FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW,
    LoadResource, LockResource, SizeofResource,
};
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::RT_VERSION;

pub(super) const APP: &str = "ButterCap.exe";
const MARKER: &str = "ButterCap.update-pending";

/// How long the helper waits for the previous process, and for its lock.
const CLOSE_WAIT: Duration = Duration::from_secs(30);
/// Longer than a copy opened during the update takes to notice it and leave.
const EXE_WAIT: Duration = Duration::from_secs(5);

const NEW_FOLDER: &str = "Extract the full ButterCap ZIP into a new folder. Copy profiles.json, ButterCap.settings.json, ButterCap.theme and ButterCap.updates from this folder if they exist, then start the new copy. Keep this folder until that works.";

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let (source, target) = (wide(from), wide(to));
    // SAFETY: Both UTF-16 paths are terminated and live through the call.
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// Windows can't replace a running EXE. A copy opened during the update finds
// the lock taken and leaves, so give it time to do that.
fn replace_app(from: &Path, to: &Path) -> io::Result<()> {
    let deadline = Instant::now() + EXE_WAIT;
    loop {
        match replace(from, to) {
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            result => return result,
        }
    }
}

// Recovery relies on these copies, so they must survive a power cut. A new
// file also avoids a read-only attribute, which would prevent the flush.
fn back_up(from: &Path, to: &Path) -> io::Result<()> {
    let mut copy = File::create_new(to)?;
    io::copy(&mut File::open(from)?, &mut copy)?;
    copy.sync_all()
}

fn restore_file(backup: &Path, target: &Path) -> io::Result<()> {
    let original = fs::read(backup)?;
    // The file that stopped the update may be read-only or still in use.
    // It can stay in place if it already has the original contents.
    match fs::read(target) {
        Ok(current) if current == original => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut temporary = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
    temporary.write_all(&original)?;
    temporary.as_file().sync_all()?;
    replace(temporary.path(), target)
}

/// Resolve a recorded transaction before opening the controller or loading DLLs.
pub(super) fn recover(folder: &Path) -> Result<()> {
    let marker = folder.join(MARKER);
    let content = match fs::read_to_string(&marker) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let name = content.trim();
    // Starting anyway could run a mix of two versions. Extracting the ZIP over
    // this folder wouldn't help either, because the record would remain.
    let manual = |reason: &str| {
        format!(
            "{} {}\n\n{} {}",
            tr(reason),
            tr(NEW_FOLDER),
            tr("Update record:"),
            marker.display()
        )
    };
    ensure!(
        name.starts_with("ButterCap-backup-")
            && name.len() < 128
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.'),
        manual("An update was interrupted and its record is damaged.")
    );
    let backup = folder.join(name);
    ensure!(
        complete(&backup),
        "{}\n{} {}",
        manual("An update was interrupted and its backup is incomplete."),
        tr("Backup:"),
        backup.display()
    );
    let current = folder.join(APP);
    // The executable is committed last. If it is unchanged, replacement was
    // interrupted and any changed package files must be restored. A changed
    // executable means all preceding file replacements completed.
    if fs::read(&current)? == fs::read(backup.join(APP))? {
        for &name in WINDOWS_FILES {
            if name != APP {
                restore_file(&backup.join(name), &folder.join(name)).with_context(|| {
                    format!(
                        "{} {name}.",
                        tr(
                            "An update was interrupted. Close games and programs that use this folder, then start ButterCap again. Could not restore"
                        )
                    )
                })?;
            }
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

fn complete(folder: &Path) -> bool {
    missing(folder).is_none()
}

/// The first package file that an update of this folder would not find.
pub(super) fn missing(folder: &Path) -> Option<&'static str> {
    WINDOWS_FILES.iter().copied().find(|name| {
        let mut path = folder.to_owned();
        for component in Path::new(name).components() {
            path.push(component);
            let Ok(meta) = path.symlink_metadata() else {
                return true;
            };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return true;
            }
        }
        !path.is_file()
    })
}

/// The project signature covers the ZIP but not the release that offers it.
/// Without this check a genuine old build could be published as a new version.
pub(super) fn verify(bytes: &[u8], version: &Version, folder: &Path) -> Result<()> {
    let staged = TempDir::with_prefix_in(".buttercap-check-", folder)?;
    unpack(bytes, staged.path())?;
    let expected = [version.major, version.minor, version.patch, 0];
    ensure!(
        file_version(&staged.path().join(APP)) == Some(expected),
        "The downloaded version doesn’t match the release. It won’t be installed."
    );
    Ok(())
}

// Read the fixed part of the version resource without running the EXE. This
// avoids version.dll, which Windows could load from the portable folder.
fn file_version(exe: &Path) -> Option<[u64; 4]> {
    // VS_VERSIONINFO starts with three WORDs and its name, padded to 40 bytes.
    const FIXED: usize = 40;
    let path = wide(exe);
    // SAFETY: The terminated path is mapped as data only. The resource belongs
    // to that mapping and is copied before the mapping is released.
    let info = unsafe {
        let module = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        if module.is_null() {
            return None;
        }
        let entry = FindResourceW(module, 1 as _, RT_VERSION);
        let data = if entry.is_null() {
            std::ptr::null_mut()
        } else {
            LockResource(LoadResource(module, entry))
        };
        let info = (!data.is_null()).then(|| {
            std::slice::from_raw_parts(data.cast::<u8>(), SizeofResource(module, entry) as usize)
                .to_vec()
        });
        FreeLibrary(module);
        info?
    };
    let field = |index: usize| {
        let at = FIXED + index * 4;
        Some(u32::from_le_bytes(info.get(at..at + 4)?.try_into().ok()?))
    };
    if field(0)? != 0xfeef_04bd {
        return None;
    }
    let (high, low) = (u64::from(field(2)?), u64::from(field(3)?));
    Some([high >> 16, high & 0xffff, low >> 16, low & 0xffff])
}

pub(super) fn unpack(bytes: &[u8], destination: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        zip.len() == WINDOWS_FILES.len(),
        "The package layout changed. Use the full ZIP."
    );
    let mut remaining = 192 * 1024 * 1024u64;
    for &name in WINDOWS_FILES {
        let key = format!("ButterCap/{name}");
        let item = zip.by_name(&key)?;
        let size = item.size();
        ensure!(
            item.is_file() && item.name_raw() == key.as_bytes() && (1..=remaining).contains(&size),
            "Unexpected package entry for {name}."
        );
        let path = destination.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = File::create_new(path)?;
        ensure!(
            io::copy(&mut item.take(size + 1), &mut file)? == size,
            "Incomplete file {name}."
        );
        file.sync_all()?;
        remaining -= size;
    }
    Ok(())
}

pub(super) fn apply(bytes: &[u8]) -> Result<()> {
    let exe = std::env::current_exe()?;
    let folder = exe.parent().context("Missing portable folder.")?;
    ensure!(
        same_path(&exe, &folder.join(APP)) && complete(folder),
        "Use the complete Windows ZIP to update this copy."
    );
    // The helper waits for this lock, so no new copy can start in between.
    let _lock = claim(folder)?;
    let worker = TempDir::with_prefix_in(".buttercap-worker-", folder)?;
    let helper = worker.path().join("ButterCap-update-worker.exe");
    fs::copy(&exe, &helper)?;
    let mut payload = File::create(worker.path().join("update.zip"))?;
    payload.write_all(bytes)?;
    payload.sync_all()?;
    let worker = worker.keep();
    Command::new(&helper)
        .arg("--buttercap-update-worker")
        .arg(std::process::id().to_string())
        .current_dir(folder)
        .spawn()
        .with_context(|| format!("Unable to start the updater in {}", worker.display()))?;
    Ok(())
}

fn claim(folder: &Path) -> Result<Lock> {
    Lock::take(folder, CLOSE_WAIT)?.context("Another update of this copy is still running.")
}

pub(super) fn worker(pid: u32) -> Result<()> {
    let helper = std::env::current_exe()?;
    let worker = helper.parent().context("Missing updater folder.")?;
    ensure!(
        worker
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(".buttercap-worker-"))
            && helper
                .file_name()
                .is_some_and(|n| n == "ButterCap-update-worker.exe"),
        "Invalid updater location."
    );
    let folder = worker.parent().context("Missing application folder.")?;
    install(folder, &worker.join("update.zip"), pid, |exe| {
        Command::new(exe).current_dir(folder).spawn().map(|_| ())
    })
}

fn install(
    folder: &Path,
    package: &Path,
    pid: u32,
    restart: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<()> {
    let lock = claim(folder)?;
    // Wait for the original controller to release its executable and DLLs.
    // SAFETY: Ask only for the right to wait. Null means it has already ended.
    let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    if !handle.is_null() {
        // SAFETY: The handle was opened above and is closed once after the wait.
        let outcome = unsafe {
            let outcome = WaitForSingleObject(handle, CLOSE_WAIT.as_millis() as u32);
            CloseHandle(handle);
            outcome
        };
        ensure!(
            outcome == WAIT_OBJECT_0,
            "ButterCap did not close. Update cancelled."
        );
    }
    let bytes = fs::read(package)?;
    ensure!(
        bytes.len() <= 64 * 1024 * 1024,
        "Update package is too large."
    );
    apply_in_folder(folder, &bytes)?;
    // The new copy leaves at once if it finds an update still in progress.
    drop(lock);
    restart(&folder.join(APP)).context("The update is installed. Open ButterCap.exe to restart.")
}

fn apply_in_folder(folder: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(complete(folder), "The ButterCap folder is incomplete.");
    let staged = TempDir::with_prefix_in(".buttercap-stage-", folder)?;
    unpack(bytes, staged.path())?;
    let backup = TempDir::with_prefix_in(
        concat!("ButterCap-backup-", env!("CARGO_PKG_VERSION"), "-"),
        folder,
    )?;
    // Keep a complete recovery copy before replacing any installed file.
    for &name in WINDOWS_FILES {
        let old = backup.path().join(name);
        fs::create_dir_all(old.parent().unwrap())?;
        back_up(&folder.join(name), &old)
            .with_context(|| format!("Update cancelled. Could not back up {name}."))?;
    }
    let previous = backup.keep();
    let marker = folder.join(MARKER);
    ensure!(!marker.exists(), "An earlier update requires recovery.");
    let mut record = tempfile::NamedTempFile::new_in(folder)?;
    record.write_all(
        previous
            .file_name()
            .context("Invalid backup name")?
            .to_string_lossy()
            .as_bytes(),
    )?;
    record.as_file().sync_all()?;
    record.persist_noclobber(&marker)?;
    let update = WINDOWS_FILES.iter().try_for_each(|&name| {
        let replace = if name == APP { replace_app } else { replace };
        replace(&staged.path().join(name), &folder.join(name))
            .with_context(|| format!("Could not replace {name}"))
    });
    if let Err(error) = update {
        if let Err(recovery) = recover(folder) {
            bail!(
                "Update could not be restored. Keep the backup at {}. {error:#}. {recovery:#}",
                previous.display()
            );
        }
        bail!(
            "Update cancelled. The previous version is in place. Close games and check write permissions. {error:#}"
        );
    }
    fs::remove_file(marker)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> TempDir {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/update-recovery-tests");
        fs::create_dir_all(&root).unwrap();
        TempDir::new_in(root).unwrap()
    }

    fn write_package(folder: &Path, value: &[u8]) {
        for &name in WINDOWS_FILES {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value).unwrap();
        }
    }

    fn package(content: impl Fn(&str) -> Vec<u8>) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &name in WINDOWS_FILES {
            zip.start_file(
                format!("ButterCap/{name}"),
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(&content(name)).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn only_backup(folder: &Path) -> std::path::PathBuf {
        let mut backups = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.starts_with("ButterCap-backup-")
            });
        let backup = backups.next().unwrap();
        assert!(backups.next().is_none());
        backup
    }

    fn make_read_only(path: &Path) -> fs::Permissions {
        let original = fs::metadata(path).unwrap().permissions();
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions).unwrap();
        original
    }

    #[test]
    fn failed_update_skips_unchanged_read_only_file_during_rollback() {
        let dir = fixture();
        let folder = dir.path();
        write_package(folder, b"old");
        let bytes = package(|_| b"new".to_vec());
        // Several files are replaced before the updater reaches Usage.md.
        let path = folder.join("Usage.md");
        let permissions = make_read_only(&path);
        let failure = apply_in_folder(folder, &bytes).unwrap_err();
        let backup = only_backup(folder);
        let pending = folder.join(MARKER).exists();
        let startup = recover(folder);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(!pending, "{failure:#}");
        assert!(failure.to_string().contains("Usage.md"), "{failure:#}");
        // The attribute would stop the backup from being flushed to disk.
        let saved = fs::metadata(backup.join("Usage.md")).unwrap();
        assert!(!saved.permissions().readonly());
        startup.unwrap();
        assert!(!folder.join(MARKER).exists());
        for &name in WINDOWS_FILES {
            assert_eq!(fs::read(folder.join(name)).unwrap(), b"old");
            assert_eq!(fs::read(backup.join(name)).unwrap(), b"old");
        }
    }

    #[test]
    fn pending_rollback_retries_changed_files_and_restores_missing_files() {
        let dir = fixture();
        let folder = dir.path();
        let backup = "ButterCap-backup-0.5.0-fixture";
        write_package(folder, b"old");
        write_package(&folder.join(backup), b"old");
        let marker = folder.join(MARKER);
        fs::write(&marker, backup).unwrap();
        let changed = folder.join("Usage.md");
        let missing = folder.join("sdk/Integration.md");
        fs::write(&changed, b"new").unwrap();
        fs::remove_file(&missing).unwrap();
        let permissions = make_read_only(&changed);
        let failure = recover(folder);
        fs::set_permissions(&changed, permissions).unwrap();
        assert!(failure.is_err());
        assert_eq!(fs::read_to_string(&marker).unwrap(), backup);
        recover(folder).unwrap();
        assert_eq!(fs::read(changed).unwrap(), b"old");
        assert_eq!(fs::read(missing).unwrap(), b"old");
        assert!(!marker.exists());
        recover(folder).unwrap();
    }

    #[test]
    fn restores_interrupted_update_and_preserves_user_data() {
        let dir = fixture();
        let backup = dir.path().join("ButterCap-backup-0.5.0-fixture");
        write_package(dir.path(), b"old");
        write_package(&backup, b"old");
        fs::write(dir.path().join("profiles.json"), b"user data").unwrap();
        fs::write(dir.path().join(MARKER), "ButterCap-backup-0.5.0-fixture").unwrap();
        for name in &WINDOWS_FILES[..WINDOWS_FILES.len() / 2] {
            fs::write(dir.path().join(name), b"new").unwrap();
        }
        recover(dir.path()).unwrap();
        for &name in WINDOWS_FILES {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"old");
            assert_eq!(fs::read(backup.join(name)).unwrap(), b"old");
        }
        assert_eq!(
            fs::read(dir.path().join("profiles.json")).unwrap(),
            b"user data"
        );
        assert!(!dir.path().join(MARKER).exists());
        recover(dir.path()).unwrap();
    }

    #[test]
    fn completed_update_keeps_new_files_and_backup() {
        let dir = fixture();
        let backup = dir.path().join("ButterCap-backup-0.5.0-fixture");
        write_package(dir.path(), b"new");
        write_package(&backup, b"old");
        fs::write(dir.path().join(MARKER), "ButterCap-backup-0.5.0-fixture").unwrap();
        recover(dir.path()).unwrap();
        for &name in WINDOWS_FILES {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"new");
            assert_eq!(fs::read(backup.join(name)).unwrap(), b"old");
        }
        assert!(!dir.path().join(MARKER).exists());
    }

    #[test]
    fn incomplete_backup_is_preserved_for_recovery() {
        let dir = fixture();
        write_package(dir.path(), b"old");
        fs::write(dir.path().join(MARKER), "ButterCap-backup-0.5.0-missing").unwrap();
        let failure = recover(dir.path()).unwrap_err().to_string();
        assert!(dir.path().join(MARKER).exists());
        // Name the record and the way out, which is not obvious.
        for part in [
            MARKER,
            "new folder",
            "profiles.json",
            "ButterCap-backup-0.5.0-missing",
        ] {
            assert!(failure.contains(part), "{part}: {failure}");
        }
        fs::write(dir.path().join(MARKER), "..\\elsewhere").unwrap();
        let failure = recover(dir.path()).unwrap_err().to_string();
        assert!(failure.contains(MARKER) && failure.contains("new folder"));
        assert!(dir.path().join(MARKER).exists());
    }

    #[test]
    fn update_installs_every_file_and_releases_the_folder_before_restarting() {
        let dir = fixture();
        let folder = dir.path();
        write_package(folder, b"old");
        fs::write(folder.join("profiles.json"), b"user data").unwrap();
        let payload = folder.join("update.zip");
        fs::write(&payload, package(|name| format!("new {name}").into_bytes())).unwrap();
        let mut started = None;
        // An ID that is never a process stands for a controller that has closed.
        install(folder, &payload, u32::MAX, |exe| {
            let folder = folder.to_owned();
            let free = thread::spawn(move || {
                let lock = Lock::take(&folder, Duration::ZERO).unwrap();
                lock.is_some() && recover(&folder).is_ok()
            });
            assert!(free.join().unwrap(), "the new copy would find it locked");
            started = Some(exe.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(started, Some(folder.join(APP)));
        assert!(!folder.join(MARKER).exists());
        let backup = only_backup(folder);
        for &name in WINDOWS_FILES {
            let new = fs::read(folder.join(name)).unwrap();
            assert_eq!(new, format!("new {name}").into_bytes());
            assert_eq!(fs::read(backup.join(name)).unwrap(), b"old");
        }
        assert_eq!(
            fs::read(folder.join("profiles.json")).unwrap(),
            b"user data"
        );
        // Nothing is left behind except the backup.
        let leftovers = fs::read_dir(folder).unwrap().filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with('.')
        });
        assert_eq!(leftovers.count(), 0);
    }

    #[test]
    fn a_copy_opened_during_the_update_does_not_cancel_it() {
        if let Some(signal) = std::env::var_os("BUTTERCAP_LOCK_FIXTURE") {
            let folder = std::env::current_exe().unwrap();
            let folder = folder.parent().unwrap();
            fs::write(signal, b"ready").unwrap();
            // Startup gives up on this folder while the helper has it.
            assert!(!super::super::recover(folder).unwrap());
            return;
        }
        let dir = fixture();
        let folder = dir.path();
        write_package(folder, b"old");
        fs::copy(std::env::current_exe().unwrap(), folder.join(APP)).unwrap();
        let bytes = package(|_| b"new".to_vec());
        let signal = folder.join("ready");
        let _lock = claim(folder).unwrap();
        let mut child = Command::new(folder.join(APP))
            .arg("--exact")
            .arg("updates::install::tests::a_copy_opened_during_the_update_does_not_cancel_it")
            .env("BUTTERCAP_LOCK_FIXTURE", &signal)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !signal.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let result = apply_in_folder(folder, &bytes);
        let status = child.wait().unwrap();
        result.unwrap();
        assert!(status.success());
        for &name in WINDOWS_FILES {
            assert_eq!(fs::read(folder.join(name)).unwrap(), b"new");
        }
        assert!(!folder.join(MARKER).exists());
    }

    #[test]
    fn only_the_offered_version_can_be_installed() {
        let dir = fixture();
        let exe = std::env::current_exe().unwrap();
        // The test program carries the same version resource as ButterCap.exe.
        let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        let bytes = package(|name| {
            if name == APP {
                fs::read(&exe).unwrap()
            } else {
                b"new".to_vec()
            }
        });
        verify(&bytes, &current, dir.path()).unwrap();
        // A genuine but older build is offered as the next release.
        let offered = Version::new(current.major + 1, 0, 0);
        assert!(verify(&bytes, &offered, dir.path()).is_err());
        let unversioned = package(|_| b"new".to_vec());
        assert!(verify(&unversioned, &current, dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = fixture();
        write_package(dir.path(), b"old");
        assert_eq!(missing(dir.path()), None);
        fs::remove_file(dir.path().join("sdk/Godot.md")).unwrap();
        assert_eq!(missing(dir.path()), Some("sdk/Godot.md"));
    }

    #[test]
    fn running_exe_replacement() {
        if let Some(signal) = std::env::var_os("BUTTERCAP_REPLACE_FIXTURE") {
            fs::write(signal, b"ready").unwrap();
            std::thread::sleep(Duration::from_secs(15));
            return;
        }
        let dir = fixture();
        let running = dir.path().join("running.exe");
        let new = dir.path().join("new.exe");
        let signal = dir.path().join("ready");
        fs::copy(std::env::current_exe().unwrap(), &running).unwrap();
        fs::copy(&running, &new).unwrap();
        let mut child = Command::new(&running)
            .arg("--exact")
            .arg("updates::install::tests::running_exe_replacement")
            .arg("--nocapture")
            .env("BUTTERCAP_REPLACE_FIXTURE", &signal)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !signal.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let ready = signal.exists();
        let result = if ready {
            replace(&new, &running)
        } else {
            Err(io::Error::other("child did not start"))
        };
        let _ = child.kill();
        child.wait().unwrap();
        assert!(ready, "fixture process did not start");
        if result.is_err() {
            replace(&new, &running).expect("Replacement should succeed after the child exits");
        }
    }
}
