//! Only one process at a time may replace or recover a folder's files.
//! Windows releases the lock if its owner ends, so a stopped helper can't
//! keep ButterCap from starting and repairing the folder.
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, ptr::null, time::Duration};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

/// A mutex belongs to the thread that took it. The raw handle keeps this
/// value from moving to another one.
pub(super) struct Lock(HANDLE);

impl Lock {
    /// Returns `None` if another process still has the folder after `wait`.
    pub fn take(folder: &Path, wait: Duration) -> io::Result<Option<Self>> {
        // A different letter case or a folder link must find the same lock.
        let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
        let key = folder.to_string_lossy().to_lowercase();
        let name: Vec<u16> = format!("Local\\ButterCap.Update.{:x}\0", Sha256::digest(key))
            .encode_utf16()
            .collect();
        // SAFETY: The terminated name lives through the call. No attributes
        // are passed and the returned handle is owned below.
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            let error = io::Error::last_os_error();
            // An elevated process has it, and it only exists while in use.
            return if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: This is the open mutex handle created above.
        let outcome = unsafe { WaitForSingleObject(handle, wait.as_millis() as u32) };
        if matches!(outcome, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            return Ok(Some(Self(handle)));
        }
        let error = io::Error::last_os_error();
        // SAFETY: We own the handle but never got the mutex, so only close it.
        unsafe { CloseHandle(handle) };
        if outcome == WAIT_TIMEOUT {
            Ok(None)
        } else {
            Err(error)
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: The value can't leave the thread that acquired the mutex,
        // and its handle is closed exactly once.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_folder_has_one_lock_and_an_abandoned_lock_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let folder = dir.path().to_owned();
        let free = |path: &Path| {
            let path = path.to_owned();
            // A thread may take its own mutex twice, so ask from another.
            std::thread::spawn(move || Lock::take(&path, Duration::ZERO).unwrap().is_some())
                .join()
                .unwrap()
        };
        let lock = Lock::take(&folder, Duration::ZERO).unwrap().unwrap();
        assert!(!free(&folder));
        let upper = folder.to_str().unwrap().to_uppercase();
        assert!(!free(Path::new(&upper)));
        assert!(free(other.path()));
        drop(lock);
        assert!(free(&folder));

        // Keep the object alive, as another waiting process would.
        let waiting = Lock::take(&folder, Duration::ZERO).unwrap().unwrap();
        // SAFETY: Release the mutex on its owner thread but keep the handle.
        unsafe { ReleaseMutex(waiting.0) };
        let path = folder.clone();
        std::thread::spawn(move || {
            std::mem::forget(Lock::take(&path, Duration::ZERO).unwrap().unwrap());
        })
        .join()
        .unwrap();
        assert!(free(&folder));
        // SAFETY: The mutex was released above, so only the handle is left.
        unsafe { CloseHandle(waiting.0) };
        std::mem::forget(waiting);
    }
}
