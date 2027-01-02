//! Only an explicit change in Settings may alter this user's startup entry.
use buttercap_ipc::same_path;
use std::{
    env,
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        },
    },
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("ButterCap");

fn command(path: &Path) -> io::Result<Vec<u16>> {
    let mut cmd = OsString::from("\"");
    cmd.push(path);
    cmd.push("\" --tray");
    let buf: Vec<_> = cmd.encode_wide().chain([0]).collect();
    if buf.len() > 261 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ButterCap's path is too long for Windows startup.",
        ));
    }
    Ok(buf)
}

/// The EXE in a command with the form that `command` writes.
fn registered(value: &[u16]) -> Option<PathBuf> {
    let quote = u16::from(b'"');
    let tail: Vec<_> = "\" --tray".encode_utf16().collect();
    let value = value.strip_suffix(&[0]).unwrap_or(value);
    let path = value.strip_prefix(&[quote])?.strip_suffix(&tail[..])?;
    (!path.contains(&quote)).then(|| OsString::from_wide(path).into())
}

#[derive(Debug, PartialEq, Eq)]
enum Change {
    None,
    Write,
    Delete,
}

/// Windows ignores letter case, and ButterCap's folder can move. Take over an
/// entry that another ButterCap folder wrote, but never any other command.
fn plan(existing: Option<&[u16]>, exe: &Path, enabled: bool) -> io::Result<Change> {
    let Some(value) = existing else {
        return Ok(if enabled { Change::Write } else { Change::None });
    };
    let saved = registered(value);
    if saved.as_ref().is_some_and(|path| same_path(path, exe)) {
        return Ok(if enabled {
            Change::None
        } else {
            Change::Delete
        });
    }
    let ours = saved.is_some_and(|path| {
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("ButterCap.exe"))
    });
    match (ours, enabled) {
        (true, true) => Ok(Change::Write),
        // It starts another folder's copy, so this one is already off.
        (true, false) => Ok(Change::None),
        (false, _) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "A different startup command already uses the ButterCap name.",
        )),
    }
}

fn current() -> io::Result<Option<Vec<u16>>> {
    let mut value = [0u16; 261];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: The size matches the UTF-16 output buffer, including its terminator.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        ERROR_SUCCESS => Ok(Some(value[..bytes as usize / 2].to_vec())),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub fn startup_enabled() -> bool {
    let Ok(Some(saved)) = current() else {
        return false;
    };
    registered(&saved)
        .is_some_and(|path| env::current_exe().is_ok_and(|exe| same_path(&path, &exe)))
}

pub fn set_startup(enabled: bool) -> io::Result<()> {
    let exe = env::current_exe()?;
    let change = plan(current()?.as_deref(), &exe, enabled)?;
    let result = match change {
        Change::None => return Ok(()),
        Change::Write => {
            let cmd = command(&exe)?;
            // SAFETY: Only touch our named value. The command includes a
            // trailing NUL and its size is given in bytes.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    NAME,
                    REG_SZ,
                    cmd.as_ptr().cast(),
                    size_of_val(cmd.as_slice()) as u32,
                )
            }
        }
        // SAFETY: Both names are terminated literals. Only our value goes.
        Change::Delete => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) },
    };
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_quotes_the_exact_executable_and_respects_the_windows_limit() {
        let path = Path::new(r"F:\Games & Tools\ゲーム\ButterCap.exe");
        let cmd = command(path).unwrap();
        assert_eq!(
            String::from_utf16(&cmd).unwrap(),
            "\"F:\\Games & Tools\\ゲーム\\ButterCap.exe\" --tray\0"
        );
        assert!(command(Path::new(&"a".repeat(260))).is_err());
    }

    #[test]
    fn startup_follows_a_moved_folder_but_leaves_other_programs_alone() {
        let exe = Path::new(r"F:\Spiele\Übung\ButterCap.exe");
        let plan = |value: Option<&[u16]>, enabled| plan(value, exe, enabled);
        let entry = |path: &str| command(Path::new(path)).unwrap();
        assert_eq!(plan(None, true).unwrap(), Change::Write);
        assert_eq!(plan(None, false).unwrap(), Change::None);

        // The same copy, started with its path typed in a different case.
        for path in [exe.to_str().unwrap(), r"f:\spiele\übung\buttercap.exe"] {
            let saved = entry(path);
            assert_eq!(plan(Some(&saved), true).unwrap(), Change::None);
            assert_eq!(plan(Some(&saved), false).unwrap(), Change::Delete);
        }
        // An older folder, which may still exist as a backup.
        let moved = entry(r"D:\Old tools\buttercap.EXE");
        assert_eq!(plan(Some(&moved), true).unwrap(), Change::Write);
        assert_eq!(plan(Some(&moved), false).unwrap(), Change::None);

        for other in [
            r#""D:\Other\Program.exe" --tray"#,
            r#""D:\Old tools\ButterCap.exe" --tray --extra"#,
            r#""D:\Old tools\ButterCap.exe""#,
            r#""D:\Other\run.exe" "D:\Old tools\ButterCap.exe" --tray"#,
            r#""ButterCap.exe" --tray"#,
            r"D:\ButterCap.exe --tray",
            "",
        ] {
            let value: Vec<_> = other.encode_utf16().chain([0]).collect();
            for enabled in [true, false] {
                let error = plan(Some(&value), enabled).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{other}");
            }
        }
    }
}
