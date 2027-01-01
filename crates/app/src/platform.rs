use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    System::SystemInformation::GetLocalTime,
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};

pub fn hwnd(handle: &impl HasWindowHandle) -> HWND {
    match handle.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(w)) => w.hwnd.get() as HWND,
        _ => null_mut(),
    }
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Only reveal a bundled folder. No EXE, game directory, or path read from
/// a profile can be passed to the shell through this button.
pub fn show_graphics(root: &Path, bits: u8) -> io::Result<()> {
    let folder = root.join("graphics").join(match bits {
        32 => "x86",
        64 => "x64",
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    });
    if !folder.is_absolute() || !folder.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotFound.into());
    }
    // SAFETY: Both strings live throughout the call. No command arguments.
    let result = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(folder).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        return Err(io::Error::other("Windows could not open the folder"));
    }
    Ok(())
}

pub fn alert(message: &str) {
    appearance::alert("ButterCap", message);
}

pub fn set_icon(window: HWND) {
    // SAFETY: The process owns both the window and the shared resource icon.
    unsafe {
        let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let icon = LoadIconW(module, 101usize as _);
        if !icon.is_null() {
            SendMessageW(window, WM_SETICON, ICON_BIG as usize, icon as LPARAM);
            SendMessageW(window, WM_SETICON, ICON_SMALL as usize, icon as LPARAM);
        }
    }
}

pub fn choose_csv(owner: HWND, folder: &Path) -> io::Result<Option<PathBuf>> {
    file_dialog(owner, true, Some(folder), None)
}

pub fn choose_exe(owner: HWND, folder: Option<&Path>) -> io::Result<Option<PathBuf>> {
    file_dialog(owner, false, folder, None)
}

pub fn choose_shortcut(owner: HWND, game: &Path) -> io::Result<Option<PathBuf>> {
    let mut name = game.file_stem().unwrap_or_default().to_owned();
    name.push(" - ButterCap.lnk");
    file_dialog(owner, true, None, Some(&name))
}

fn file_dialog(
    owner: HWND,
    save: bool,
    folder: Option<&Path>,
    shortcut: Option<&OsStr>,
) -> io::Result<Option<PathBuf>> {
    let mut path = vec![0u16; 32768];
    if let Some(name) = shortcut {
        let name = wide(name);
        path[..name.len()].copy_from_slice(&name);
    } else if save {
        let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        // SAFETY: Reads the local clock into a caller-owned SYSTEMTIME value.
        unsafe {
            GetLocalTime(&mut now);
        }
        let name = wide(format!(
            "ButterCap-{:04}{:02}{:02}-{:02}{:02}{:02}.csv",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
        ));
        path[..name.len()].copy_from_slice(&name);
    }
    let filters = wide(if shortcut.is_some() {
        "Windows shortcut (*.lnk)\0*.lnk\0"
    } else if save {
        "CSV files (*.csv)\0*.csv\0"
    } else {
        "Windows games (*.exe)\0*.exe\0"
    });
    let title = wide(if shortcut.is_some() {
        crate::i18n::native("Create game shortcut")
    } else if save {
        "Export frame times"
    } else {
        "Select the game's executable"
    });
    let ext = wide(if shortcut.is_some() {
        "lnk"
    } else if save {
        "csv"
    } else {
        "exe"
    });
    let initial = folder.map(wide);
    let mut config = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filters.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: ext.as_ptr(),
        lpstrInitialDir: initial
            .as_ref()
            .map_or(std::ptr::null(), |buf| buf.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_HIDEREADONLY
            | OFN_PATHMUSTEXIST
            | if shortcut.is_some() {
                OFN_NODEREFERENCELINKS
            } else if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    // SAFETY: The native chooser is synchronous and has a bounded output buffer.
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut config)
        } else {
            GetOpenFileNameW(&mut config)
        }
    };
    if ok == 0 {
        // SAFETY: This retrieves the error for the immediately preceding dialog.
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err(io::Error::other("The Windows file picker could not open."))
        };
    }
    let n = path
        .iter()
        .position(|c| *c == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..n]))))
}

/// Send a close request only to the Orbit child whose process handle we own.
pub fn request_orbit_close(pid: u32) {
    orbit_message(pid, WM_CLOSE, 0);
}

pub fn orbit_theme(pid: u32, theme: appearance::Theme) -> bool {
    orbit_message(pid, appearance::ORBIT_THEME_MESSAGE, theme as usize)
}

fn orbit_message(pid: u32, message: u32, value: usize) -> bool {
    struct Request {
        pid: u32,
        message: u32,
        value: usize,
        delivered: bool,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
        let mut owner = 0u32;
        let mut class = [0u16; 64];
        // SAFETY: EnumWindows is synchronous. Only the launched demo's own window receives messages.
        unsafe {
            let request = &mut *(data as *mut Request);
            GetWindowThreadProcessId(window, &mut owner);
            if owner == request.pid
                && GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) > 0
                && class.starts_with(&wide("ButterCap.Motion"))
            {
                request.delivered = PostMessageW(window, request.message, request.value, 0) != 0;
                return 0;
            }
        }
        1
    }
    let mut request = Request {
        pid,
        message,
        value,
        delivered: false,
    };
    // SAFETY: The callback cannot outlive this stack frame.
    unsafe {
        EnumWindows(Some(visit), std::ptr::from_mut(&mut request) as LPARAM);
    }
    request.delivered
}
