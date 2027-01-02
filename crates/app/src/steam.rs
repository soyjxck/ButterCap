//! Read-only status reported by the current user's Steam client.

use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{Foundation::ERROR_SUCCESS, System::Registry::*},
    core::w,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub id: u32,
    pub name: String,
    pub folder: Option<PathBuf>,
}

impl Game {
    pub fn contains(&self, path: &Path) -> bool {
        self.folder.as_deref().is_some_and(|folder| {
            path.ancestors()
                .skip(1)
                .any(|parent| buttercap_controller::same_path(parent, folder))
        })
    }
}

/// Owned by the status worker. Refresh status every time, but only read
/// manifests after a change or when the metadata is a minute old.
#[derive(Default)]
pub struct Catalog {
    games: Vec<Game>,
    updated: Option<Instant>,
}

impl Catalog {
    pub fn running(&mut self) -> Vec<Game> {
        let ids = running_ids();
        if ids.is_empty() {
            self.games.clear();
        } else if !self
            .games
            .iter()
            .map(|game| game.id)
            .eq(ids.iter().copied())
            || self
                .updated
                .is_none_or(|when| when.elapsed() >= Duration::from_secs(60))
        {
            let libraries = libraries();
            self.games = ids.into_iter().map(|id| game(id, &libraries)).collect();
            self.updated = Some(Instant::now());
        }
        self.games.clone()
    }
}

fn running_ids() -> Vec<u32> {
    let mut apps = null_mut();
    // SAFETY: NUL-terminated key path and a writable handle slot.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam\Apps"),
            0,
            KEY_READ,
            &mut apps,
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut ids = Vec::new();
    let mut key = [0u16; 256];
    for index in 0.. {
        let mut len = key.len() as u32;
        // SAFETY: The key is open and len includes space for the trailing NUL.
        let status = unsafe {
            RegEnumKeyExW(
                apps,
                index,
                key.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let flag = |field| {
            let mut value = 0u32;
            let mut bytes = size_of::<u32>() as u32;
            // SAFETY: key and the field literals are NUL-terminated. The
            // output is restricted to a single DWORD.
            let status = unsafe {
                RegGetValueW(
                    apps,
                    key.as_ptr(),
                    field,
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&raw mut value).cast(),
                    &mut bytes,
                )
            };
            (status == ERROR_SUCCESS).then_some(value)
        };
        // Steam can leave a stale Running flag after uninstalling an app.
        if flag(w!("Running")) == Some(1)
            && flag(w!("Installed")) != Some(0)
            && let Ok(id) = String::from_utf16_lossy(&key[..len as usize]).parse::<u32>()
            && id != 0
        {
            ids.push(id);
        }
    }
    // SAFETY: This is the single handle returned by RegOpenKeyExW above.
    unsafe { RegCloseKey(apps) };
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn libraries() -> Vec<PathBuf> {
    let mut path = [0u16; 32768];
    let mut bytes = std::mem::size_of_val(&path) as u32;
    // SAFETY: Both literals are NUL-terminated and bytes is the actual
    // capacity of the UTF-16 destination.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            null_mut(),
            path.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let root = PathBuf::from(OsString::from_wide(&path[..len]));
    if !drive_path(&root) {
        return Vec::new();
    }
    let mut folders = vec![root.join("steamapps")];
    if let Some(text) = read_metadata(&folders[0].join("libraryfolders.vdf")) {
        for path in text.lines().filter_map(|line| field(line, "path")) {
            let folder = Path::new(&path).join("steamapps");
            if drive_path(&folder) && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders
}

fn drive_path(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    path.is_absolute() && matches!(prefix.kind(), Prefix::Disk(_))
}

fn game(id: u32, libraries: &[PathBuf]) -> Game {
    let mut game = Game {
        id,
        name: format!("Steam app {id}"),
        folder: None,
    };
    let file = format!("appmanifest_{id}.acf");
    for library in libraries {
        let Some(text) = read_metadata(&library.join(&file)) else {
            continue;
        };
        let get = |key| text.lines().find_map(|line| field(line, key));
        if get("appid").and_then(|value| value.parse().ok()) != Some(id) {
            continue;
        }
        if let Some(name) = get("name") {
            game.name = name;
        }
        if let Some(dir) = get("installdir")
            && Path::new(&dir)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            let folder = library.join("common").join(dir);
            if folder.is_dir() {
                game.folder = Some(buttercap_controller::resolve_local_path(&folder));
                break;
            }
        }
    }
    game
}

fn read_metadata(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(2 * 1024 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

// Steam writes these KeyValues files with one quoted pair per line.
fn field(line: &str, key: &str) -> Option<String> {
    let (name, value) = line.trim().strip_prefix('"')?.split_once('"')?;
    if !name.eq_ignore_ascii_case(key) {
        return None;
    }
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    (!value.is_empty()).then(|| value.replace(r"\\", r"\").replace("\\\"", "\""))
}
