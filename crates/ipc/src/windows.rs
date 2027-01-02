//! Win32 boundary for local named pipes. A pipe has one worker and at most one
//! outstanding operation. Closing a worker signals its event and reaps any I/O.

use std::{
    ffi::OsString,
    io::{self, Error, ErrorKind},
    mem::{MaybeUninit, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
    thread::JoinHandle,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Globalization::{CSTR_EQUAL, CompareStringOrdinal, lstrlenW},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_ELEVATION,
        TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
            GetNamedPipeClientSessionId, GetNamedPipeServerProcessId, GetNamedPipeServerSessionId,
            PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateEventW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcess,
            OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

/// The listener waits for every worker and the stop event at once, and
/// WaitForMultipleObjects accepts no more than 64 handles.
pub(crate) const MAX_CLIENTS: usize = 63;

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}

// SAFETY: the caller must transfer sole ownership of a CloseHandle-compatible
// result from a Windows API. Never use this for pseudo-handles or LocalAlloc.
unsafe fn own(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        Err(Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Fold separators and the Win32 extended drive prefix, retaining the full
/// UTF-16 image path. Case matching is ordinal and locale-independent.
pub(crate) struct PathKey(Vec<u16>);

impl PathKey {
    pub(crate) fn new(path: &Path) -> Self {
        let mut text: Vec<_> = path
            .as_os_str()
            .encode_wide()
            .map(|ch| if ch == b'/' as u16 { b'\\' as u16 } else { ch })
            .collect();
        let extended_prefix = *br"\\?\";
        if text.starts_with(&extended_prefix.map(u16::from))
            && text.get(5) == Some(&u16::from(b':'))
        {
            text.drain(..4);
        }
        Self(text)
    }
}

impl PartialEq for PathKey {
    fn eq(&self, other: &Self) -> bool {
        if self.0 == other.0 {
            return true;
        }
        let (Ok(a), Ok(b)) = (i32::try_from(self.0.len()), i32::try_from(other.0.len())) else {
            return false;
        };
        // SAFETY: both slices remain alive for the full length passed.
        unsafe { CompareStringOrdinal(self.0.as_ptr(), a, other.0.as_ptr(), b, 1) == CSTR_EQUAL }
    }
}

/// A manual-reset event. The stop event remains set during shutdown so every
/// outstanding transfer and accept operation can observe it independently.
pub(crate) struct Event(OwnedHandle);

impl Event {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: no name or inherited handle. We own the returned event.
        Ok(Self(unsafe { own(CreateEventW(null(), 1, 0, null()))? }))
    }

    pub(crate) fn signal(&self) {
        // SAFETY: the borrowed event is valid for the duration of this call.
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }

    pub(crate) fn stopped(&self, ms: u32) -> bool {
        // Treat a failed wait as a stop instead of spinning on a bad handle.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), ms) != WAIT_TIMEOUT }
    }

    pub(crate) fn wait_for_slot(&self, workers: &[JoinHandle<()>]) -> io::Result<()> {
        let mut handles = [null_mut(); MAX_CLIENTS + 1];
        handles[0] = self.0.as_raw_handle();
        for (slot, worker) in handles[1..].iter_mut().zip(workers) {
            *slot = worker.as_raw_handle();
        }
        // SAFETY: all handles are borrowed for the duration of the wait.
        let result =
            unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
        if result <= WAIT_OBJECT_0 + MAX_CLIENTS as u32 {
            Ok(())
        } else {
            Err(Error::last_os_error())
        }
    }
}

/// Wait for a worker to end without asking for its result. When a process
/// closes, Windows ends the other threads before any DLL hears about it, and
/// `JoinHandle::join` panics for a thread that left no result.
pub(crate) fn wait_for_exit(worker: &JoinHandle<()>) {
    // SAFETY: the borrowed thread handle stays open during the wait.
    unsafe {
        WaitForSingleObject(worker.as_raw_handle(), INFINITE);
    }
}

#[derive(PartialEq, Eq)]
struct Identity {
    sid: String,
    elevated: bool,
}

impl Identity {
    fn read(process: HANDLE) -> io::Result<Self> {
        #[repr(C)]
        struct UserBuffer {
            user: TOKEN_USER,
            sid: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let mut token = null_mut();
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut user = MaybeUninit::<UserBuffer>::uninit();
        let mut length = 0;
        let mut text = null_mut();
        // SAFETY: the TOKEN_USER header and its trailing SID share one aligned
        // buffer. GetTokenInformation fills both before we read the SID pointer.
        // Keep that buffer in place until Windows has made the textual copy.
        unsafe {
            check(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
            let token = own(token)?;
            check(GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut length,
            ))?;
            check(GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of::<UserBuffer>() as u32,
                &mut length,
            ))?;
            check(ConvertSidToStringSidW(
                (*user.as_ptr()).user.User.Sid,
                &mut text,
            ))?;
            let sid =
                String::from_utf16_lossy(std::slice::from_raw_parts(text, lstrlenW(text) as usize));
            LocalFree(text.cast());
            Ok(Self {
                sid,
                elevated: elevation.TokenIsElevated != 0,
            })
        }
    }
}

pub(crate) struct Endpoint {
    name: Vec<u16>,
    session: u32,
    identity: Identity,
}

impl Endpoint {
    pub(crate) fn local() -> io::Result<Self> {
        let mut session = 0;
        // SAFETY: the pseudo-handle is borrowed, not closed or kept.
        let identity = unsafe {
            check(ProcessIdToSessionId(GetCurrentProcessId(), &mut session))?;
            Identity::read(GetCurrentProcess())?
        };
        #[cfg(feature = "update-verification")]
        let endpoint = if std::env::var_os("BUTTERCAP_UPDATE_VERIFICATION").is_some() {
            format!(r"\\.\pipe\ButterCap.update-test.{session}")
        } else {
            format!(r"\\.\pipe\ButterCap.v2.{session}")
        };
        #[cfg(not(feature = "update-verification"))]
        let endpoint = format!(r"\\.\pipe\ButterCap.v2.{session}");
        Ok(Self {
            name: wide(&endpoint),
            session,
            identity,
        })
    }

    fn verify(&self, session: u32, pid: u32) -> io::Result<OwnedHandle> {
        if session != self.session || pid == 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        // SAFETY: the PID comes only from the local pipe endpoint. Querying
        // identity and image name requires limited-information access only.
        let process = unsafe { own(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))? };
        if Identity::read(process.as_raw_handle())? != self.identity {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(process)
    }

    pub(crate) fn identify_client(&self, pipe: &Pipe) -> io::Result<(u32, PathBuf)> {
        let (mut pid, mut session) = (0, 0);
        let mut path = vec![0u16; 32_768];
        let mut length = path.len() as u32;
        // SAFETY: the pipe and process are borrowed and all output pointers
        // refer to appropriately sized, writable storage.
        unsafe {
            check(GetNamedPipeClientSessionId(pipe.raw(), &mut session))?;
            check(GetNamedPipeClientProcessId(pipe.raw(), &mut pid))?;
            let process = self.verify(session, pid)?;
            check(QueryFullProcessImageNameW(
                process.as_raw_handle(),
                0,
                path.as_mut_ptr(),
                &mut length,
            ))?;
        }
        let path = PathBuf::from(OsString::from_wide(&path[..length as usize]));
        if !path.is_absolute() {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok((pid, path))
    }

    pub(crate) fn connect(&self, stop: Arc<Event>) -> io::Result<Pipe> {
        let (mut pid, mut session) = (0, 0);
        // SAFETY: open only our local named pipe, with identification-only
        // quality of service. No impersonation token is available to the host.
        let handle = unsafe {
            let handle = own(CreateFileW(
                self.name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            ))?;
            check(GetNamedPipeServerSessionId(
                handle.as_raw_handle(),
                &mut session,
            ))?;
            check(GetNamedPipeServerProcessId(
                handle.as_raw_handle(),
                &mut pid,
            ))?;
            self.verify(session, pid)?;
            handle
        };
        Pipe::new(handle, stop)
    }

    pub(crate) fn listen(&self, first: bool, stop: Arc<Event>) -> io::Result<Pipe> {
        let sddl = wide(&format!("D:P(D;;GA;;;NU)(A;;GA;;;{})", self.identity.sid));
        let mut descriptor = null_mut();
        let flags = PIPE_ACCESS_DUPLEX
            | FILE_FLAG_OVERLAPPED
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        // SAFETY: Windows copies the protected DACL during creation. The
        // descriptor returned by the SDDL API is freed on both success and error.
        let handle = unsafe {
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ))?;
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let result = own(CreateNamedPipeW(
                self.name.as_ptr(),
                flags,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CLIENTS as u32 + 1,
                256,
                8192,
                0,
                &security,
            ));
            LocalFree(descriptor);
            result?
        };
        Pipe::new(handle, stop)
    }
}

pub(crate) struct Pipe {
    handle: OwnedHandle,
    ready: Event,
    stop: Arc<Event>,
}

enum Operation<'a> {
    Accept,
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

impl Pipe {
    fn new(handle: OwnedHandle, stop: Arc<Event>) -> io::Result<Self> {
        Ok(Self {
            handle,
            ready: Event::new()?,
            stop,
        })
    }

    fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    pub(crate) fn accept(&mut self) -> io::Result<()> {
        self.execute(Operation::Accept, None).map(|_| ())
    }

    pub(crate) fn read(&mut self, mut bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            let n = self.execute(Operation::Read(bytes), Some(deadline))?;
            if n == 0 || n > bytes.len() {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }

    pub(crate) fn write(&mut self, mut bytes: &[u8], deadline: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            let n = self.execute(Operation::Write(bytes), Some(deadline))?;
            if n == 0 || n > bytes.len() {
                return Err(ErrorKind::WriteZero.into());
            }
            bytes = &bytes[n..];
        }
        Ok(())
    }

    fn execute(
        &mut self,
        operation: Operation<'_>,
        deadline: Option<Instant>,
    ) -> io::Result<usize> {
        if self.stop.stopped(0) {
            return Err(ErrorKind::Interrupted.into());
        }
        if deadline.is_some_and(|t| Instant::now() >= t) {
            return Err(ErrorKind::TimedOut.into());
        }
        let handle = self.raw();
        let mut overlap = OVERLAPPED {
            hEvent: self.ready.0.as_raw_handle(),
            ..Default::default()
        };
        let events = [self.stop.0.as_raw_handle(), overlap.hEvent];
        let op = &raw mut overlap;
        let mut done = 0;
        // SAFETY: the operation, handles, byte slices and OVERLAPPED storage
        // stay live until completion. No return from a pending operation is
        // allowed before GetOverlappedResult reaps it, even during cancellation.
        unsafe {
            check(ResetEvent(events[1]))?;
            let ok = match operation {
                Operation::Accept => {
                    let ok = ConnectNamedPipe(handle, op);
                    if ok != 0 || GetLastError() == ERROR_PIPE_CONNECTED {
                        return Ok(0);
                    }
                    ok
                }
                Operation::Read(bytes) => ReadFile(
                    handle,
                    bytes.as_mut_ptr(),
                    bytes.len() as u32,
                    null_mut(),
                    op,
                ),
                Operation::Write(bytes) => {
                    WriteFile(handle, bytes.as_ptr(), bytes.len() as u32, null_mut(), op)
                }
            };
            if ok == 0 {
                let code = GetLastError();
                if code != ERROR_IO_PENDING {
                    return Err(Error::from_raw_os_error(code as i32));
                }
                let timeout = deadline.map_or(INFINITE, |end| {
                    end.saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(u128::from(INFINITE - 1)) as u32
                });
                let result = WaitForMultipleObjects(2, events.as_ptr(), 0, timeout);
                if result != WAIT_OBJECT_0 + 1 {
                    let error = match result {
                        WAIT_OBJECT_0 => Error::from(ErrorKind::Interrupted),
                        WAIT_TIMEOUT => Error::from(ErrorKind::TimedOut),
                        _ => Error::last_os_error(),
                    };
                    CancelIoEx(handle, op);
                    GetOverlappedResult(handle, op, &mut done, 1);
                    return Err(error);
                }
            }
            check(GetOverlappedResult(handle, op, &mut done, 1))?;
        }
        Ok(done as usize)
    }
}
