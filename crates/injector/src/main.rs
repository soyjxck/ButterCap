//! Architecture-matched remote loader used for 32-bit game processes.
//!
//! The shipping controller is x64. Windows keeps the x86 and x64 system DLL
//! mappings separate under WOW64, so the LoadLibraryW address must come from
//! a 32-bit helper when the selected game is 32-bit.

use std::{
    ffi::{OsStr, OsString, c_void},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
    process::ExitCode,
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
        SystemInformation::{IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_UNKNOWN},
        Threading::{
            CreateRemoteThread, GetExitCodeThread, IsWow64Process2, OpenProcess,
            PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION,
            PROCESS_VM_READ, PROCESS_VM_WRITE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
    },
};

const WAIT_MS: u32 = 10_000;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn ensure_x86(process: HANDLE) -> io::Result<()> {
    let (mut process_machine, mut native_machine) = (0u16, 0u16);
    if unsafe { IsWow64Process2(process, &mut process_machine, &mut native_machine) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = if process_machine == IMAGE_FILE_MACHINE_UNKNOWN {
        native_machine
    } else {
        process_machine
    };
    if actual != IMAGE_FILE_MACHINE_I386 {
        return Err(io::Error::other("The target process is not 32-bit."));
    }
    Ok(())
}

fn check_image(process: HANDLE, expected: &Path) -> io::Result<()> {
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = Path::new(&OsString::from_wide(&path[..length as usize])).to_owned();
    let equal = actual
        .as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy());
    if !equal {
        return Err(io::Error::other(format!(
            "PID belongs to {}, not the selected game {}.",
            actual.display(),
            expected.display()
        )));
    }
    Ok(())
}

fn inject(pid: u32, dll: &Path, expected: &Path) -> io::Result<()> {
    if pid == 0 || !dll.is_absolute() || !dll.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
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
    ensure_x86(process.0)?;
    check_image(process.0, expected)?;

    let kernel_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let kernel = unsafe { GetModuleHandleW(kernel_name.as_ptr()) };
    if kernel.is_null() {
        return Err(io::Error::last_os_error());
    }
    let load_library = unsafe {
        GetProcAddress(kernel, c"LoadLibraryW".as_ptr().cast())
            .ok_or_else(io::Error::last_os_error)?
    };
    let path = wide(dll.as_os_str());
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
    let copied = unsafe {
        WriteProcessMemory(process.0, remote, path.as_ptr().cast(), bytes, &mut written) != 0
            && written == bytes
    };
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
            io::Error::new(io::ErrorKind::TimedOut, "The remote DLL load timed out.")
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
            "LoadLibraryW rejected the ButterCap runtime graphics hook.",
        ));
    }
    Ok(())
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let pid = args
        .next()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_string_lossy()
        .parse::<u32>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "PID must be numeric."))?;
    let dll = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let expected = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    if args.next().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    inject(pid, Path::new(&dll), Path::new(&expected))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ButterCapInjector32: {error}");
            ExitCode::FAILURE
        }
    }
}
