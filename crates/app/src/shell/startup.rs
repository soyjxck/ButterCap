//! Only an explicit change in Settings may alter this user's startup entry.
use std::{env, ffi::OsString, io, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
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
    env::current_exe()
        .and_then(|exe| command(&exe))
        .is_ok_and(|cmd| saved == cmd)
}

pub fn set_startup(enabled: bool) -> io::Result<()> {
    let cmd = command(&env::current_exe()?)?;
    let existing = current()?;
    if existing.as_ref().is_some_and(|value| *value != cmd) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "A different startup command already uses the ButterCap name.",
        ));
    }
    if existing.is_some() == enabled {
        return Ok(());
    }
    // SAFETY: Only touch our named value. The command includes a trailing NUL.
    let result = unsafe {
        if enabled {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ,
                cmd.as_ptr().cast(),
                size_of_val(cmd.as_slice()) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        }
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
}
