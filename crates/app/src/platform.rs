use gpui::{BackgroundExecutor, Task};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM},
        System::Threading::GetCurrentThreadId,
        UI::{
            Controls::Dialogs::*,
            Input::KeyboardAndMouse::IsWindowEnabled,
            Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::*,
        },
    },
    w,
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

/// Shell calls and file dialogs run their own message loop. Inside a click
/// handler that loop would dispatch GPUI's tasks while the app is borrowed, so
/// give each call its own apartment and thread.
fn on_shell_thread<R: Send + 'static>(
    executor: &BackgroundExecutor,
    work: impl FnOnce() -> io::Result<R> + Send + 'static,
) -> Task<io::Result<R>> {
    executor
        .dedicated()
        .name("ButterCap shell")
        .spawn(move |_| async move {
            // SAFETY: This thread is new. The matching release runs after the
            // work has dropped everything it created here.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                .ok()?;
            let result = work();
            // SAFETY: Balances the successful initialization above.
            unsafe { CoUninitialize() };
            result
        })
}

/// Only reveal a bundled folder. No EXE, game directory, or path read from
/// a profile can be passed to the shell through this button.
pub fn show_graphics(
    root: PathBuf,
    bits: u8,
    executor: &BackgroundExecutor,
) -> Task<io::Result<()>> {
    on_shell_thread(executor, move || {
        let folder = root.join("graphics").join(match bits {
            32 => "x86",
            64 => "x64",
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        });
        if !folder.is_absolute() || !folder.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let folder = wide(folder);
        let mut request = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread ends right after the call, so let the shell finish first.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: folder.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: Both strings live throughout the call. No command arguments.
        if unsafe { ShellExecuteExW(&mut request) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

pub fn alert(message: &str) {
    appearance::alert("ButterCap", message);
}

pub fn set_icon(window: HWND) {
    // SAFETY: The process owns both the window and the shared resource icon.
    unsafe {
        let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
        let icon = LoadIconW(module, 101usize as _);
        if !icon.is_null() {
            SendMessageW(window, WM_SETICON, ICON_BIG as usize, icon as LPARAM);
            SendMessageW(window, WM_SETICON, ICON_SMALL as usize, icon as LPARAM);
        }
    }
}

/// A Windows open or save dialog. Prepare it on the UI thread, where the
/// display language is set.
pub struct FileDialog {
    pub save: bool,
    pub title: String,
    pub filter: &'static str,
    pub extension: &'static str,
    pub name: String,
    pub folder: Option<PathBuf>,
}

impl FileDialog {
    /// Returns None when the dialog is dismissed. Setting `cancelled` closes it.
    pub fn open(
        self,
        owner: HWND,
        cancelled: Arc<AtomicBool>,
        executor: &BackgroundExecutor,
    ) -> Task<io::Result<Option<PathBuf>>> {
        let owner = owner as usize;
        on_shell_thread(executor, move || self.show(owner as HWND, cancelled))
    }

    fn show(self, owner: HWND, cancelled: Arc<AtomicBool>) -> io::Result<Option<PathBuf>> {
        // The picker can close before this thread starts.
        if cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        let mut path = vec![0u16; 32768];
        let name = wide(self.name);
        path.get_mut(..name.len())
            .ok_or(io::ErrorKind::InvalidInput)?
            .copy_from_slice(&name);
        let filters = wide(format!("{}\0*.{}\0", self.filter, self.extension));
        let title = wide(self.title);
        let ext = wide(self.extension);
        let initial = self.folder.map(wide);
        let mut config = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner,
            lpstrFilter: filters.as_ptr(),
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            lpstrTitle: title.as_ptr(),
            lpstrDefExt: ext.as_ptr(),
            lpstrInitialDir: initial.as_ref().map_or(null(), |buf| buf.as_ptr()),
            Flags: OFN_EXPLORER
                | OFN_NOCHANGEDIR
                | OFN_DONTADDTORECENT
                | OFN_HIDEREADONLY
                | OFN_PATHMUSTEXIST
                | match (self.save, self.extension) {
                    (true, "lnk") => OFN_NODEREFERENCELINKS,
                    (true, _) => OFN_OVERWRITEPROMPT,
                    (false, _) => OFN_FILEMUSTEXIST,
                },
            ..Default::default()
        };
        let watch = DialogWatch::start(cancelled)?;
        // SAFETY: The native chooser is synchronous and has a bounded output
        // buffer. Every string outlives the call.
        let ok = unsafe {
            if self.save {
                GetSaveFileNameW(&mut config)
            } else {
                GetOpenFileNameW(&mut config)
            }
        };
        // SAFETY: This retrieves the error for the immediately preceding dialog.
        let error = unsafe { CommDlgExtendedError() };
        drop(watch);
        if ok == 0 {
            return if error == 0 {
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
}

thread_local! {
    static CANCELLED: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// The dialog owns this thread until it closes, so a timer in its message loop
/// looks for a cancelled picker or a closing ButterCap.
struct DialogWatch(usize);

impl DialogWatch {
    fn start(cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        CANCELLED.set(Some(cancelled));
        // SAFETY: A thread timer with a static callback. Drop removes it.
        let timer = unsafe { SetTimer(null_mut(), 0, 50, Some(close_cancelled)) };
        if timer == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(timer))
    }
}

impl Drop for DialogWatch {
    fn drop(&mut self) {
        // SAFETY: The timer belongs to this thread.
        unsafe { KillTimer(null_mut(), self.0) };
        CANCELLED.take();
    }
}

unsafe extern "system" fn close_cancelled(_: HWND, _: u32, _: usize, _: u32) {
    if CANCELLED.with_borrow(|flag| flag.as_ref().is_some_and(|f| f.load(Ordering::Acquire))) {
        // SAFETY: The callback runs synchronously and only sees this thread's windows.
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(close_dialog), 0) };
    }
}

fn is_dialog(window: HWND) -> bool {
    let mut class = [0u16; 8];
    // SAFETY: The buffer is writable and its length is passed along.
    let n = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    class[..n as usize] == wide("#32770")[..6]
}

unsafe extern "system" fn close_dialog(window: HWND, _: LPARAM) -> i32 {
    const TDM_CLICK_BUTTON: u32 = WM_USER + 102;
    // SAFETY: The window belongs to this thread. Only post messages, because
    // the dialog is running its own loop further up this stack.
    unsafe {
        // A disabled dialog waits for its own prompt. Close that one first.
        if is_dialog(window) && IsWindowVisible(window) != 0 && IsWindowEnabled(window) != 0 {
            let owner = GetWindow(window, GW_OWNER);
            if !owner.is_null() && is_dialog(owner) {
                // The overwrite question has no Cancel. Never answer Yes.
                PostMessageW(window, TDM_CLICK_BUTTON, IDNO as usize, 0);
            }
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
    }
    1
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        fs,
        os::windows::io::AsRawHandle,
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::System::Threading::GetThreadId;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateDesktopW(
            name: *const u16,
            device: *const u16,
            mode: *const u16,
            flags: u32,
            access: u32,
            security: *const u16,
        ) -> isize;
        fn SetThreadDesktop(desktop: isize) -> i32;
        fn GetThreadDesktop(thread: u32) -> isize;
        fn CloseDesktop(desktop: isize) -> i32;
    }

    /// Run a window test where it can neither appear nor take the focus.
    pub(crate) fn on_private_desktop(work: impl FnOnce() + Send) {
        const GENERIC_ALL: u32 = 0x1000_0000;
        let name = wide(format!(
            "ButterCapTest{:?}{}",
            thread::current().id(),
            std::process::id()
        ));
        // SAFETY: The strings live throughout the call. The scope ends the
        // thread before its desktop is closed.
        unsafe {
            let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert_ne!(desktop, 0);
            thread::scope(|scope| {
                scope.spawn(|| {
                    assert_ne!(SetThreadDesktop(desktop), 0);
                    work();
                });
            });
            CloseDesktop(desktop);
        }
    }

    unsafe extern "system" fn find_ready_dialog(window: HWND, found: LPARAM) -> i32 {
        // SAFETY: EnumThreadWindows is synchronous and `found` outlives it.
        unsafe {
            if is_dialog(window) && IsWindowVisible(window) != 0 && IsWindowEnabled(window) != 0 {
                *(found as *mut HWND) = window;
            }
        }
        1
    }

    fn wait_for_dialog(thread: u32, other_than: HWND) -> HWND {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let mut found: HWND = null_mut();
            // SAFETY: The callback writes one handle while this call waits.
            unsafe {
                EnumThreadWindows(thread, Some(find_ready_dialog), (&raw mut found) as isize)
            };
            if !found.is_null() && found != other_than {
                return found;
            }
            assert!(Instant::now() < deadline, "no dialog");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "Opens the Windows file dialog on a private desktop"]
    fn a_dropped_picker_closes_the_windows_dialog_without_answering_it() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let file = dir.path().join("frames.csv");
        fs::write(&file, "first").unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        on_private_desktop(|| {
            let (flag, folder) = (cancelled.clone(), dir.path().to_owned());
            // SAFETY: Query this thread's own desktop handle.
            let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
            let dialog = thread::spawn(move || {
                // SAFETY: A new thread without windows joins the same desktop.
                unsafe {
                    assert_ne!(SetThreadDesktop(desktop), 0);
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
                }
                let dialog = FileDialog {
                    save: true,
                    title: "Export frame times".into(),
                    filter: "CSV files (*.csv)",
                    extension: "csv",
                    name: "frames.csv".into(),
                    folder: Some(folder),
                };
                let result = dialog.show(null_mut(), flag);
                // SAFETY: Balances this thread's initialization.
                unsafe { CoUninitialize() };
                result
            });
            // SAFETY: The handle stays valid until the thread is joined.
            let id = unsafe { GetThreadId(dialog.as_raw_handle() as _) };
            let window = wait_for_dialog(id, null_mut());
            thread::sleep(Duration::from_secs(1));
            // Saving over the existing file opens the overwrite question.
            // SAFETY: Press Save in the dialog that this test opened.
            unsafe { PostMessageW(window, WM_COMMAND, IDOK as usize, 0) };
            wait_for_dialog(id, window);
            cancelled.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(60);
            while !dialog.is_finished() {
                assert!(Instant::now() < deadline, "the dialog stayed open");
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(dialog.join().unwrap().unwrap(), None);
        });
        assert_eq!(fs::read(&file).unwrap(), b"first");
    }
}
