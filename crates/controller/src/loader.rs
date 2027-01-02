//! The Vulkan loader that a selected game will use.
//!
//! Live Vulkan enables its layer through VK_LOADER_LAYERS_ENABLE. Loaders
//! before 1.3.234 ignore that variable, so the game would run without a limit
//! and nothing would say why.
use crate::GameImage;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    },
    System::SystemInformation::{GetSystemDirectoryW, GetSystemWow64DirectoryW},
};

const LOADER: &str = "vulkan-1.dll";
const FIRST_SUPPORTED: [u16; 3] = [1, 3, 234];

pub(crate) fn check(image: &GameImage) -> io::Result<()> {
    // Windows looks beside the EXE before it looks in the system folder.
    let local = image.image().with_file_name(LOADER);
    let (path, problem) = if local.is_file() {
        (
            Some(local),
            "This game comes with its own Vulkan loader, which is too old for Live Vulkan.",
        )
    } else {
        (
            system_folder(image.bits()).map(|folder| folder.join(LOADER)),
            "The Vulkan loader on this PC is too old for Live Vulkan. Update your graphics driver.",
        )
    };
    // A missing loader or one without a version proves nothing.
    match path.and_then(|path| version(&path)) {
        Some(version) if version < FIRST_SUPPORTED => Err(io::Error::other(problem)),
        _ => Ok(()),
    }
}

fn system_folder(bits: u8) -> Option<PathBuf> {
    let mut path = [0u16; 261];
    // SAFETY: Both functions write at most the given number of characters.
    let length = unsafe {
        if bits == 64 {
            GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32)
        } else {
            GetSystemWow64DirectoryW(path.as_mut_ptr(), path.len() as u32)
        }
    } as usize;
    (1..path.len())
        .contains(&length)
        .then(|| OsString::from_wide(&path[..length]).into())
}

/// Read the version resource as data. The file is never loaded as a DLL.
fn version(path: &Path) -> Option<[u16; 3]> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: The path is NUL-terminated. Windows writes at most `size` bytes
    // and returns a pointer into `data`, which outlives the copy of the
    // fixed header. That header is copied without assuming its alignment.
    let info = unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        let mut data = vec![0u8; size as usize];
        let (mut info, mut length) = (null_mut(), 0);
        if size == 0
            || GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0
            || VerQueryValueW(
                data.as_ptr().cast(),
                [u16::from(b'\\'), 0].as_ptr(),
                &mut info,
                &mut length,
            ) == 0
            || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        info.cast::<VS_FIXEDFILEINFO>().read_unaligned()
    };
    Some([
        (info.dwFileVersionMS >> 16) as u16,
        info.dwFileVersionMS as u16,
        (info.dwFileVersionLS >> 16) as u16,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, ptr::without_provenance};
    use windows_sys::Win32::System::LibraryLoader::{
        BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW,
    };

    /// Give a copy of this test a version resource, as a Vulkan loader has.
    fn write_loader(path: &Path, [major, minor, patch]: [u16; 3]) {
        fs::copy(std::env::current_exe().unwrap(), path).unwrap();
        let fixed = VS_FIXEDFILEINFO {
            dwSignature: 0xfeef_04bd,
            dwStrucVersion: 0x0001_0000,
            dwFileVersionMS: u32::from(major) << 16 | u32::from(minor),
            dwFileVersionLS: u32::from(patch) << 16,
            ..Default::default()
        };
        // VS_VERSIONINFO: three sizes, its name, padding and the fixed part.
        let size = size_of::<VS_FIXEDFILEINFO>();
        let mut words = vec![(40 + size) as u16, size as u16, 0];
        words.extend("VS_VERSION_INFO\0\0".encode_utf16());
        let mut data: Vec<_> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert_eq!(data.len(), 40);
        // SAFETY: The structure holds plain integers without padding. The
        // path and the data stay valid during these synchronous calls.
        unsafe {
            data.extend_from_slice(std::slice::from_raw_parts((&raw const fixed).cast(), size));
            let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let update = BeginUpdateResourceW(path.as_ptr(), 0);
            assert!(!update.is_null());
            let added = UpdateResourceW(
                update,
                without_provenance(16), // RT_VERSION
                without_provenance(1),
                0,
                data.as_ptr().cast(),
                data.len() as u32,
            );
            assert!(added != 0 && EndUpdateResourceW(update, 0) != 0);
        }
    }

    #[test]
    fn a_loader_that_ignores_the_layer_is_reported_before_launch() {
        let folder = crate::test_dir("vulkan-loader");
        let image = GameImage {
            path: folder.join("game.exe"),
            bits: 64,
        };
        let loader = folder.join(LOADER);
        fs::write(&loader, b"no version").unwrap();
        check(&image).unwrap();
        for (found, supported) in [
            ([1, 1, 0], false),
            ([1, 2, 198], false),
            ([1, 3, 233], false),
            ([1, 3, 234], true),
            ([1, 4, 1], true),
        ] {
            write_loader(&loader, found);
            assert_eq!(version(&loader), Some(found));
            assert_eq!(check(&image).is_ok(), supported, "{found:?}");
        }
    }

    #[test]
    fn each_bitness_has_its_own_system_folder() {
        for (bits, name) in [(64, "System32"), (32, "SysWOW64")] {
            let folder = system_folder(bits).unwrap();
            assert!(
                folder
                    .file_name()
                    .is_some_and(|folder| folder.eq_ignore_ascii_case(name))
            );
            assert!(version(&folder.join("kernel32.dll")).is_some());
        }
    }
}
