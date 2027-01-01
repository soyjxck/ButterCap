//! Explicit runtime loading of the ButterCap graphics hook.
//!
//! This follows the injection primitive used by GlassCap. The controller only
//! uses the PID returned by its own launch call. x64 targets are loaded here,
//! while x86 targets are delegated to the bundled architecture-matched helper.
//! Neither path searches for an unrelated process or writes game code.

use super::launch::pe_bits;
use crate::{GameImage, same_path};
use std::{
    ffi::{OsString, c_void},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::Debug::WriteProcessMemory,
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
        },
        SystemInformation::{
            IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_UNKNOWN,
        },
        Threading::{
            CreateRemoteThread, GetExitCodeThread, IsWow64Process2, OpenProcess,
            PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION,
            PROCESS_VM_READ, PROCESS_VM_WRITE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
    },
};

const HOOK_FILE: &str = "ButterCapDxgiHook.dll";
const X86_HELPER_FILE: &str = "ButterCapInjector32.exe";
const WAIT_MS: u32 = 10_000;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn hook_path(bits: u8, folder: &Path) -> io::Result<PathBuf> {
    let path = folder
        .join("graphics")
        .join(if bits == 64 { "x64" } else { "x86" })
        .join(HOOK_FILE);
    if !path.is_absolute()
        || !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        || pe_bits(&path, true).ok() != Some(bits)
    {
        return Err(io::Error::other(
            "The matching ButterCap runtime graphics injection hook is missing or has the wrong architecture.",
        ));
    }
    Ok(path)
}

fn x86_helper_path(folder: &Path) -> io::Result<PathBuf> {
    let path = folder.join(X86_HELPER_FILE);
    if !path.is_absolute()
        || !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        || pe_bits(&path, false).ok() != Some(32)
    {
        return Err(io::Error::other(
            "The 32-bit ButterCap injection helper is missing or has the wrong architecture.",
        ));
    }
    Ok(path)
}

fn inject_x86(pid: u32, expected_image: &Path, folder: &Path) -> io::Result<()> {
    let helper = x86_helper_path(folder)?;
    let hook = hook_path(32, folder)?;
    let status = Command::new(helper)
        .arg(pid.to_string())
        .arg(hook)
        .arg(expected_image)
        .status()
        .map_err(|error| {
            io::Error::other(format!(
                "Could not start the 32-bit injection helper: {error}"
            ))
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "The 32-bit injection helper exited with {status}."
        )))
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn injector_bits() -> u8 {
    (std::mem::size_of::<usize>() * 8) as u8
}

fn expected_machine() -> u16 {
    if injector_bits() == 64 {
        IMAGE_FILE_MACHINE_AMD64
    } else {
        IMAGE_FILE_MACHINE_I386
    }
}

fn check_process_architecture(process: HANDLE, image: &GameImage) -> io::Result<()> {
    if image.bits() != injector_bits() {
        return Err(io::Error::other(
            "Runtime graphics injection requires a same-bitness ButterCap build and game.",
        ));
    }
    let (mut process_machine, mut native_machine) = (0u16, 0u16);
    if unsafe { IsWow64Process2(process, &mut process_machine, &mut native_machine) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = if process_machine == IMAGE_FILE_MACHINE_UNKNOWN {
        native_machine
    } else {
        process_machine
    };
    if actual != expected_machine() {
        return Err(io::Error::other(
            "The launched game architecture does not match the ButterCap hook.",
        ));
    }
    Ok(())
}

fn check_process_image(process: HANDLE, expected: &Path) -> io::Result<()> {
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = Path::new(&OsString::from_wide(&path[..length as usize])).to_owned();
    if !same_path(&actual, expected) {
        return Err(io::Error::other(format!(
            "PID belongs to {}, not the selected game {}.",
            actual.display(),
            expected.display()
        )));
    }
    Ok(())
}

/// Load the matching graphics hook into one explicitly selected, already-launched
/// process.
pub fn inject(image: &GameImage, pid: u32, folder: &Path) -> io::Result<()> {
    crate::check_game(image.image())?;
    if image
        .image()
        .with_file_name(format!("ButterCap.addon{}", image.bits()))
        .try_exists()?
    {
        return Err(io::Error::other(
            "A ButterCap ReShade add-on is present. Use only one limiter.",
        ));
    }
    if pid == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if image.bits() != injector_bits() {
        if injector_bits() == 64 && image.bits() == 32 {
            return inject_x86(pid, image.image(), folder);
        }
        return Err(io::Error::other(
            "Runtime graphics injection requires a same-bitness ButterCap build and game.",
        ));
    }
    let hook = hook_path(image.bits(), folder)?;
    let process = unsafe {
        OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        )
    };
    if process.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Could not open the launched game process: {}",
                io::Error::last_os_error()
            ),
        ));
    }
    let process = OwnedHandle(process);
    check_process_architecture(process.0, image)?;
    check_process_image(process.0, image.image())?;

    let kernel_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let kernel = unsafe { GetModuleHandleW(kernel_name.as_ptr()) };
    if kernel.is_null() {
        return Err(io::Error::last_os_error());
    }
    let load_library = unsafe {
        GetProcAddress(kernel, c"LoadLibraryW".as_ptr().cast())
            .ok_or_else(io::Error::last_os_error)?
    };
    let path = wide(&hook);
    let bytes = std::mem::size_of_val(path.as_slice());
    let remote = unsafe {
        VirtualAllocEx(
            process.0,
            null_mut(),
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if remote.is_null() {
        return Err(io::Error::last_os_error());
    }

    let mut written = 0;
    let copied =
        unsafe { WriteProcessMemory(process.0, remote, path.as_ptr().cast(), bytes, &mut written) }
            != 0
            && written == bytes;
    if !copied {
        unsafe { VirtualFreeEx(process.0, remote, 0, MEM_RELEASE) };
        return Err(io::Error::last_os_error());
    }

    let start: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { std::mem::transmute(load_library) };
    let thread =
        unsafe { CreateRemoteThread(process.0, null(), 0, Some(start), remote, 0, null_mut()) };
    if thread.is_null() {
        unsafe { VirtualFreeEx(process.0, remote, 0, MEM_RELEASE) };
        return Err(io::Error::last_os_error());
    }
    let thread = OwnedHandle(thread);
    let wait = unsafe { WaitForSingleObject(thread.0, WAIT_MS) };
    if wait != WAIT_OBJECT_0 {
        return Err(if wait == WAIT_TIMEOUT {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "The remote DLL load did not finish within 10 seconds.",
            )
        } else {
            io::Error::last_os_error()
        });
    }

    let mut exit_code = 0;
    let got_code = unsafe { GetExitCodeThread(thread.0, &mut exit_code) } != 0;
    unsafe { VirtualFreeEx(process.0, remote, 0, MEM_RELEASE) };
    if !got_code {
        return Err(io::Error::last_os_error());
    }
    if exit_code == 0 {
        return Err(io::Error::other(
            "LoadLibraryW rejected the ButterCap runtime graphics hook in the game process.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_hook_is_reported_before_process_access() {
        let image = GameImage {
            path: PathBuf::from(r"F:\Games\Demo\game.exe"),
            bits: 64,
        };
        let error = hook_path(image.bits(), Path::new(r"F:\Workspace\ButterCap")).unwrap_err();
        assert!(error.to_string().contains("injection hook"));
    }

    #[test]
    fn cross_bitness_dispatches_to_the_architecture_helper() {
        let image = GameImage {
            path: PathBuf::from(r"F:\Games\Demo\game.exe"),
            bits: if injector_bits() == 64 { 32 } else { 64 },
        };
        let error = inject(&image, 1, Path::new(r"F:\does-not-exist")).unwrap_err();
        if injector_bits() == 64 {
            assert!(
                error
                    .to_string()
                    .contains("32-bit ButterCap injection helper")
            );
        } else {
            assert!(error.to_string().contains("same-bitness"));
        }
    }
}
