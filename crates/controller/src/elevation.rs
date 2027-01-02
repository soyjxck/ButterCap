//! Whether a process runs with administrator rights.
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_INFORMATION_CLASS,
        TOKEN_QUERY, TokenElevation, TokenElevationType, TokenElevationTypeFull,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Elevation {
    /// The local connection is refused unless both processes agree on this.
    pub(crate) elevated: bool,
    /// Someone chose Run as administrator. With User Account Control off, and
    /// in the built-in Administrator account, every program is elevated
    /// without a choice.
    pub(crate) chosen: bool,
}

impl Elevation {
    pub(crate) fn current() -> io::Result<Self> {
        // SAFETY: The pseudo-handle is borrowed and needs no closing.
        Self::of(unsafe { GetCurrentProcess() })
    }

    pub(crate) fn of(process: HANDLE) -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: A query-only token for a borrowed process handle.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            // SAFETY: Windows documents these two types for the two classes.
            let (elevation, kind) = unsafe {
                (
                    query::<TOKEN_ELEVATION>(token, TokenElevation)?,
                    query::<TOKEN_ELEVATION_TYPE>(token, TokenElevationType)?,
                )
            };
            Ok(Self {
                elevated: elevation.TokenIsElevated != 0,
                chosen: kind == TokenElevationTypeFull,
            })
        })();
        // SAFETY: The token was opened above and is closed once.
        unsafe { CloseHandle(token) };
        result
    }
}

// SAFETY: `T` is the fixed-size type that Windows documents for `class`.
unsafe fn query<T: Default>(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<T> {
    let mut value = T::default();
    let mut written = 0;
    // SAFETY: The output is as large as the length passed with it.
    let ok = unsafe {
        GetTokenInformation(
            token,
            class,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
            &mut written,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_elevation_is_always_elevated() {
        let own = Elevation::current().unwrap();
        assert!(own.elevated || !own.chosen);
        assert!(Elevation::of(null_mut()).is_err());
    }
}
