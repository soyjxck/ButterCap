//! Install only after the user chose Install & restart and the GUI closed.
//! The verified archive stays in memory until then. No shell or helper EXE.
use anyhow::{Context, Result, bail, ensure};
use buttercap_controller::WINDOWS_FILES;
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    os::windows::ffi::OsStrExt,
    os::windows::fs::MetadataExt,
    path::Path,
    process::Command,
};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

const APP: &str = "ButterCap.exe";
const MARKER: &str = "ButterCap.update-pending";

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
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
    ensure!(
        name.starts_with("ButterCap-backup-")
            && name.len() < 128
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.'),
        "Invalid update recovery record. Restore from the backup folder manually."
    );
    let backup = folder.join(name);
    ensure!(
        complete(&backup),
        "Update backup is incomplete: {}",
        backup.display()
    );
    let current = folder.join(APP);
    // The executable is committed last. If it is unchanged, replacement was
    // interrupted and any changed package files must be restored. A changed
    // executable means all preceding file replacements completed.
    if fs::read(&current)? == fs::read(backup.join(APP))? {
        for &name in WINDOWS_FILES {
            if name != APP {
                restore_file(&backup.join(name), &folder.join(name))
                    .with_context(|| format!("Could not restore {name}"))?;
            }
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

pub(super) fn complete(folder: &Path) -> bool {
    WINDOWS_FILES.iter().all(|name| {
        let mut path = folder.to_owned();
        for component in Path::new(name).components() {
            path.push(component);
            let Ok(meta) = path.symlink_metadata() else {
                return false;
            };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
        path.is_file()
    })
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
        exe == folder.join(APP) && complete(folder),
        "Use the complete Windows ZIP to update this copy."
    );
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
    // Wait for the original controller to release its executable and DLLs.
    let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
    if !handle.is_null() {
        let outcome = unsafe { WaitForSingleObject(handle, 30_000) };
        unsafe { CloseHandle(handle) };
        ensure!(
            outcome == WAIT_OBJECT_0,
            "ButterCap did not close. Update cancelled."
        );
    }
    let bytes = fs::read(worker.join("update.zip"))?;
    ensure!(
        bytes.len() <= 64 * 1024 * 1024,
        "Update package is too large."
    );
    apply_in_folder(folder, &bytes)
}

fn apply_in_folder(folder: &Path, bytes: &[u8]) -> Result<()> {
    let exe = folder.join(APP);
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
        fs::copy(folder.join(name), old)?;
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
    let update = (|| -> io::Result<()> {
        for &name in WINDOWS_FILES {
            replace(&staged.path().join(name), &folder.join(name))?;
        }
        Ok(())
    })();
    if let Err(error) = update {
        if let Err(recovery) = recover(folder) {
            bail!(
                "Update could not be restored. Keep the backup at {}. {error}; {recovery:#}",
                previous.display()
            );
        }
        bail!(
            "Update cancelled. The previous version is in place. Close games and check write permissions. {error}"
        );
    }
    fs::remove_file(marker)?;
    Command::new(&exe)
        .current_dir(folder)
        .spawn()
        .context("The update is installed. Open ButterCap.exe to restart.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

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
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &name in WINDOWS_FILES {
            zip.start_file(
                format!("ButterCap/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"new").unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        // Several files are replaced before the updater reaches Usage.md.
        let path = folder.join("Usage.md");
        let permissions = make_read_only(&path);
        let failure = apply_in_folder(folder, &bytes).unwrap_err();
        let backup = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ButterCap-backup-")
            })
            .unwrap();
        let pending = folder.join(MARKER).exists();
        let startup = recover(folder);
        // Windows copies the read-only attribute to the backup too.
        fs::set_permissions(&path, permissions.clone()).unwrap();
        fs::set_permissions(backup.join("Usage.md"), permissions).unwrap();
        assert!(!pending, "{failure:#}");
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
        assert!(recover(dir.path()).is_err());
        assert!(dir.path().join(MARKER).exists());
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
