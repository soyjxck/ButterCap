use crate::{LaunchMode, MAX, MIN};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const MAX_FILE: u64 = 2 * 1024 * 1024;
static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

pub use buttercap_ipc::same_path;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Profile {
    pub milli_fps: u32,
    pub enabled: bool,
}

impl Profile {
    pub fn request(self) -> u32 {
        if self.enabled { self.milli_fps } else { 0 }
    }
    pub fn effective(self, ceiling: u32) -> u32 {
        match (self.request(), ceiling) {
            (0, ceiling) => ceiling,
            (request, 0) => request,
            (request, ceiling) => request.min(ceiling),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    executable: PathBuf,
    #[serde(default)]
    launch_mode: LaunchMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launcher: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_multiplier: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    auto_frame_generation: bool,
    #[serde(flatten)]
    value: Profile,
}

impl Entry {
    // Stable lookup key, not an authorization token. Derive it from the
    // spelling stored on disk even if a connected client uses different case.
    fn shortcut_id(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(self.executable.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(
            serde_json::to_vec(&self.launch_mode).expect("Launch mode serializes as a name"),
        );
        format!("{:x}", hash.finalize())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    version: u32,
    profiles: Vec<Entry>,
    #[serde(default, rename = "OrbitOpenGL")]
    orbit_gl: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_game: Option<PathBuf>,
}

pub struct Book {
    file: PathBuf,
    demo: PathBuf,
    doc: Document,
    read_only: bool,
}

impl Book {
    pub fn open(folder: &Path) -> Self {
        let file = folder.join("profiles.json");
        let mut book = Self {
            demo: folder.join("ButterCapDemo.exe"),
            doc: Document {
                version: 1,
                profiles: vec![],
                orbit_gl: false,
                selected_game: None,
            },
            file,
            read_only: false,
        };
        match book.load() {
            Ok(doc) => book.doc = doc,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => book.read_only = true,
        }
        book
    }

    fn load(&self) -> io::Result<Document> {
        let mut bytes = Vec::new();
        File::open(&self.file)?
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut doc: Document = serde_json::from_slice(&bytes)?;
        if doc.version != 1 || doc.profiles.len() > 4096 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for (i, item) in doc.profiles.iter().enumerate() {
            if !valid_path(&item.executable)
                || item.frame_multiplier.is_some_and(|n| !(2..=8).contains(&n))
                || item.launcher.as_ref().is_some_and(|p| {
                    !valid_path(p)
                        || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                        || same_path(p, &item.executable)
                })
                || !(MIN..=MAX).contains(&item.value.milli_fps)
                || doc.profiles[..i]
                    .iter()
                    .any(|e| same_path(&e.executable, &item.executable))
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        if let Some(p) = &doc.selected_game
            && !doc.profiles.iter().any(|e| same_path(&e.executable, p))
        {
            doc.selected_game = None;
        }
        Ok(doc)
    }

    pub fn demo(&self) -> &Path {
        &self.demo
    }
    pub fn orbit_gl(&self) -> bool {
        self.doc.orbit_gl
    }
    pub fn set_orbit_gl(&mut self, gl: bool) {
        self.doc.orbit_gl = gl;
    }
    pub fn read_only(&self) -> bool {
        self.read_only
    }
    pub fn selected_game(&self) -> Option<&Path> {
        self.doc.selected_game.as_deref()
    }
    pub fn entries(&self) -> impl Iterator<Item = (&Path, Profile)> {
        self.doc
            .profiles
            .iter()
            .map(|entry| (entry.executable.as_path(), entry.value))
    }
    pub fn shortcut_id(&self, path: &Path) -> Option<String> {
        self.doc
            .profiles
            .iter()
            .find(|entry| same_path(path, &entry.executable))
            .map(Entry::shortcut_id)
    }
    pub fn shortcut_target(&self, id: &str) -> Option<(&Path, LaunchMode, u32)> {
        let entry = self
            .doc
            .profiles
            .iter()
            .find(|entry| entry.shortcut_id() == id)?;
        let base =
            buttercap_ipc::base_rate(entry.value.request(), entry.frame_multiplier.unwrap_or(1));
        Some((&entry.executable, entry.launch_mode, base))
    }
    pub fn get(&self, path: &Path) -> Profile {
        self.entries()
            .find(|(p, _)| same_path(path, p))
            .map(|(_, value)| value)
            .unwrap_or(Profile {
                milli_fps: 117_000,
                enabled: same_path(path, &self.demo),
            })
    }
    pub fn launch_mode(&self, path: &Path) -> LaunchMode {
        self.doc
            .profiles
            .iter()
            .find(|p| same_path(path, &p.executable))
            .map(|p| p.launch_mode)
            .unwrap_or_default()
    }
    pub fn multiplier(&self, path: &Path) -> u32 {
        self.doc
            .profiles
            .iter()
            .find(|p| same_path(path, &p.executable))
            .and_then(|e| e.frame_multiplier)
            .unwrap_or(1)
    }
    pub fn auto_frame_generation(&self, path: &Path) -> bool {
        !same_path(path, self.demo())
            && self
                .doc
                .profiles
                .iter()
                .any(|p| p.auto_frame_generation && same_path(path, &p.executable))
    }
    pub fn set_auto_frame_generation(&mut self, path: &Path, value: bool) -> io::Result<()> {
        if same_path(path, self.demo()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let entry = self
            .doc
            .profiles
            .iter_mut()
            .find(|p| same_path(path, &p.executable))
            .ok_or(io::ErrorKind::NotFound)?;
        entry.auto_frame_generation = value;
        Ok(())
    }
    pub fn launcher(&self, path: &Path) -> Option<&Path> {
        self.doc
            .profiles
            .iter()
            .find(|p| same_path(path, &p.executable))
            .and_then(|e| e.launcher.as_deref())
    }
    pub fn redirects(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.doc
            .profiles
            .iter()
            .filter_map(|entry| Some((entry.launcher.as_deref()?, entry.executable.as_path())))
    }
    pub fn set_options(
        &mut self,
        path: &Path,
        launcher: Option<PathBuf>,
        multiplier: u32,
    ) -> io::Result<()> {
        if !(1..=8).contains(&multiplier)
            || same_path(path, self.demo())
            || launcher.as_ref().is_some_and(|p| {
                !valid_path(p)
                    || same_path(p, path)
                    || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            })
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let entry = self
            .doc
            .profiles
            .iter_mut()
            .find(|p| same_path(path, &p.executable))
            .ok_or(io::ErrorKind::NotFound)?;
        entry.launcher = launcher;
        entry.frame_multiplier = (multiplier > 1).then_some(multiplier);
        Ok(())
    }
    pub fn set_launch_mode(&mut self, path: &Path, mode: LaunchMode) -> io::Result<()> {
        if same_path(path, self.demo()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let item = self
            .doc
            .profiles
            .iter_mut()
            .find(|p| same_path(path, &p.executable))
            .ok_or(io::ErrorKind::NotFound)?;
        item.launch_mode = mode;
        Ok(())
    }
    pub fn set(&mut self, path: &Path, value: Profile) -> io::Result<()> {
        if !valid_path(path) || !(MIN..=MAX).contains(&value.milli_fps) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(item) = self
            .doc
            .profiles
            .iter_mut()
            .find(|e| same_path(path, &e.executable))
        {
            item.value = value;
        } else {
            if self.doc.profiles.len() >= 4096 {
                return Err(io::Error::other("Profile list full"));
            }
            self.doc.profiles.push(Entry {
                executable: path.to_owned(),
                launch_mode: LaunchMode::default(),
                launcher: None,
                frame_multiplier: None,
                auto_frame_generation: false,
                value,
            });
            self.doc
                .profiles
                .sort_by(|a, b| a.executable.cmp(&b.executable));
        }
        Ok(())
    }
    pub fn select_game(&mut self, image: &Path) -> io::Result<()> {
        if same_path(image, &self.demo) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.set(image, self.get(image))?;
        self.doc.selected_game = Some(image.to_owned());
        Ok(())
    }
    /// Remember an explicit picker choice without turning every short-lived
    /// SDK connection into a saved game profile.
    pub fn remember(&mut self, path: &Path) -> bool {
        let next = if same_path(path, &self.demo) {
            None
        } else if let Some((stored, _)) = self.entries().find(|(p, _)| same_path(path, p)) {
            Some(stored.to_path_buf())
        } else {
            return false;
        };
        if self.doc.selected_game == next {
            return false;
        }
        self.doc.selected_game = next;
        true
    }

    pub fn forget(&mut self, path: &Path) {
        self.doc
            .profiles
            .retain(|e| !same_path(path, &e.executable));
        if self.selected_game().is_some_and(|p| same_path(path, p)) {
            self.doc.selected_game = None;
        }
    }
    pub fn save(&self) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::other(
                "Unreadable profiles.json was left unchanged",
            ));
        }
        let data = serde_json::to_vec_pretty(&self.doc)?;
        if data.len() as u64 > MAX_FILE {
            return Err(io::Error::other("Profile file too large"));
        }
        let seq = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .file
            .with_file_name(format!("profiles.json.{}.{seq}.tmp", std::process::id()));
        let mut output = File::create_new(&tmp)?;
        let result = (|| {
            output.write_all(&data)?;
            output.sync_all()?;
            drop(output);
            let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
            let (from, to) = (wide(&tmp), wide(&self.file));
            // SAFETY: both buffers are NUL-terminated and owned until the move returns.
            unsafe {
                if MoveFileExW(
                    from.as_ptr(),
                    to.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

fn valid_path(p: &Path) -> bool {
    p.is_absolute() && !p.as_os_str().as_encoded_bytes().contains(&0) && p.to_str().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_frame_generation_preserves_manual_options_and_selected_game() {
        let dir = crate::test_dir("profiles-auto-generation");
        let game = dir.join("Game.exe");
        let other = dir.join("Other").join("Game.exe");
        let launcher = dir.join("Start.exe");
        let mut book = Book::open(&dir);
        assert!(book.set_auto_frame_generation(&game, true).is_err());
        assert!(
            book.set_auto_frame_generation(&dir.join("ButterCapDemo.exe"), true)
                .is_err()
        );
        book.select_game(&game).unwrap();
        assert!(!book.auto_frame_generation(&game));
        book.set_launch_mode(&game, LaunchMode::GodotLimit).unwrap();
        book.set_options(&game, Some(launcher.clone()), 3).unwrap();
        book.select_game(&other).unwrap();
        book.set_auto_frame_generation(&dir.join("GAME.exe"), true)
            .unwrap();
        book.set(
            &game,
            Profile {
                milli_fps: 90_000,
                enabled: true,
            },
        )
        .unwrap();
        book.save().unwrap();

        let mut reopened = Book::open(&dir);
        assert!(reopened.auto_frame_generation(&game));
        assert!(!reopened.auto_frame_generation(&other));
        assert_eq!(reopened.selected_game(), Some(other.as_path()));
        assert_eq!(reopened.launch_mode(&game), LaunchMode::GodotLimit);
        assert_eq!(reopened.multiplier(&game), 3);
        assert_eq!(reopened.launcher(&game), Some(launcher.as_path()));
        assert_eq!(reopened.get(&game).request(), 90_000);
        reopened.set_auto_frame_generation(&game, false).unwrap();
        reopened.save().unwrap();
        let disabled = Book::open(&dir);
        assert!(!disabled.auto_frame_generation(&game));
        assert_eq!(disabled.multiplier(&game), 3);
        assert!(
            !fs::read_to_string(&disabled.file)
                .unwrap()
                .contains("AutoFrameGeneration")
        );
    }

    #[test]
    fn renderer_options_are_scoped_to_the_exact_profile() {
        let dir = crate::test_dir("renderer-options");
        let path = dir.join("Game.exe");
        let launcher = dir.join("Start.exe");
        let mut book = Book::open(&dir);
        book.select_game(&path).unwrap();
        assert!(book.set_options(&path, Some(path.clone()), 2).is_err());
        assert!(book.set_options(&path, None, 9).is_err());
        book.set_options(&path, Some(launcher.clone()), 3).unwrap();
        book.save().unwrap();
        let mut b = Book::open(&dir);
        assert_eq!(b.launcher(&path), Some(launcher.as_path()));
        assert_eq!(b.multiplier(&path), 3);
        assert_eq!(b.multiplier(&launcher), 1);
        b.forget(&path);
        assert_eq!(b.redirects().count(), 0);
    }

    #[test]
    fn launch_mode_survives_rate_edits_and_reopening() {
        let dir = crate::test_dir("launch-mode");
        let path = Path::new(r"F:\Sample\test.exe");
        let mut b = Book::open(&dir);
        b.select_game(path).unwrap();
        assert_eq!(b.launch_mode(path), LaunchMode::Vulkan);
        assert!(!b.orbit_gl());
        b.set_orbit_gl(true);
        b.set_launch_mode(path, LaunchMode::GodotLimit).unwrap();
        b.set(
            path,
            Profile {
                milli_fps: 30_000,
                enabled: true,
            },
        )
        .unwrap();
        b.save().unwrap();
        let reopened = Book::open(&dir);
        assert!(reopened.orbit_gl());
        assert_eq!(reopened.launch_mode(path), LaunchMode::GodotLimit);
        assert_eq!(reopened.get(path).request(), 30_000);
    }

    #[test]
    fn old_profile_format_and_independent_caps() {
        let dir = crate::test_dir("profiles");
        let path = dir.join("profiles.json");
        let legacy = r#"{"Version":1,"Profiles":[{"Executable":"F:\\Demos\\Gáme.exe","MilliFps":59940,"Enabled":true}]}"#;
        fs::write(&path, legacy).unwrap();
        let mut b = Book::open(&dir);
        let first = Path::new(r"f:\DEMOS\GÁME.EXE");
        let other = Path::new(r"F:\Other\Gáme.exe");
        assert_eq!(b.get(first).request(), 59_940);
        assert!(!b.auto_frame_generation(first));
        assert_eq!(b.get(Path::new("F:/Demos/Gáme.exe")).request(), 59_940);
        assert_eq!(b.get(Path::new(r"\\?\F:\Demos\Gáme.exe")).request(), 59_940);
        assert_eq!(b.get(b.demo()).request(), 117_000);
        assert_eq!(b.get(other).request(), 0);
        assert_eq!(b.get(other).effective(90_000), 90_000);
        b.select_game(other).unwrap();
        b.set(
            other,
            Profile {
                milli_fps: 120_000,
                enabled: true,
            },
        )
        .unwrap();
        assert_eq!(b.get(other).effective(60_000), 60_000);
        assert_eq!(b.get(other).effective(0), 120_000);
        assert!(b.set(Path::new("relative"), b.get(other)).is_err());
        assert!(
            b.set(
                first,
                Profile {
                    milli_fps: 0,
                    enabled: false
                }
            )
            .is_err()
        );
        b.save().unwrap();
        let mut loaded = Book::open(&dir);
        assert_eq!(loaded.selected_game(), Some(other));
        assert_eq!(loaded.get(first).request(), 59_940);
        assert_eq!(loaded.get(other).request(), 120_000);
        assert!(loaded.remember(first));
        assert!(!loaded.remember(Path::new("F:/Demos/Gáme.exe")));
        assert!(!loaded.remember(Path::new("F:/Demos/NotSaved.exe")));
        assert!(loaded.remember(&dir.join("ButterCapDemo.exe")));
        assert!(loaded.selected_game().is_none());
        assert!(loaded.remember(other));
        loaded.forget(other);
        loaded.save().unwrap();
        let final_book = Book::open(&dir);
        assert!(final_book.selected_game().is_none());
        assert_eq!(final_book.entries().count(), 1);
        assert_eq!(final_book.get(other).request(), 0);
    }

    #[test]
    fn unrecognized_files_are_preserved() {
        let dir = crate::test_dir("damaged");
        let path = dir.join("profiles.json");
        for text in [
            "{broken",
            r#"{"Version":2,"Profiles":[]}"#,
            r#"{"Version":1,"Profiles":[{"Executable":"foo.exe","Enabled":true,"MilliFps":30000}]}"#,
        ] {
            fs::write(&path, text).unwrap();
            let b = Book::open(&dir);
            assert!(b.read_only());
            assert!(b.save().is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }
}
