//! A Windows shortcut is an explicit launch of one saved game and mode.
//! No shell commands, game paths or pass-through game arguments are accepted.
use buttercap_controller::{Book, GameImage, LaunchMode, same_path};
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};

pub fn requested(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<String>> {
    if args.next().as_deref() != Some("--play".as_ref()) {
        return Ok(None);
    }
    args.next()
        .and_then(|id| id.into_string().ok())
        .filter(|id| {
            id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()) && args.next().is_none()
        })
        .map(Some)
        .ok_or_else(|| io::Error::other("Invalid game shortcut. Recreate it in Game options."))
}

pub fn resolve(book: &Book, folder: &Path, id: &str) -> io::Result<(GameImage, LaunchMode, u32)> {
    let (path, mode, base) = book.shortcut_target(id).ok_or_else(|| {
        io::Error::other("This profile or launch mode has changed. Create a new game shortcut.")
    })?;
    let exe = env::current_exe()?;
    if same_path(path, book.demo())
        || same_path(path, &exe)
        || same_path(path, &folder.join("ButterCap.exe"))
    {
        return Err(io::Error::other("Choose a saved game executable."));
    }
    if !mode.live() && base == 0 {
        return Err(io::Error::other(
            "Enable a limit before using this startup-only shortcut.",
        ));
    }
    let image = GameImage::inspect(path)?;
    if image.is_running()? {
        return Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            "The game is already running. Use Running games instead.",
        ));
    }
    if mode.uses_vulkan() || mode.uses_dxgi_proxy() || mode.uses_dxgi_injection() {
        // The launch checks again. Refusing here as well keeps the reason in
        // the error, so the window can explain which rule matched.
        buttercap_controller::check_game(path)?;
    }
    Ok((image, mode, base))
}

pub fn launch(folder: &Path, id: &str) -> io::Result<()> {
    // A controller is already serving the game's profile. Only launch the
    // requested child. Never send other windows a command to run a program.
    let (image, mode, request) = resolve(&Book::open(folder), folder, id)?;
    start(folder, &image, mode, request)?;
    Ok(())
}

pub fn start(
    folder: &Path,
    image: &GameImage,
    mode: LaunchMode,
    request: u32,
) -> io::Result<Child> {
    let child = image.command(folder, mode, request)?.spawn()?;
    if mode.uses_dxgi_injection()
        && let Err(error) = image.inject_dxgi(child.id(), folder)
    {
        // The game already started. A failed integration must not end it.
        return Err(io::Error::other(format!(
            "Game started. ButterCap couldn’t connect. {error}"
        )));
    }
    Ok(child)
}

struct Apartment;
impl Apartment {
    fn init() -> windows::core::Result<Self> {
        // SAFETY: The caller owns a fresh thread and drops COM objects first.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Each successful initialization is balanced on this thread.
        unsafe { CoUninitialize() };
    }
}

fn write_link(path: &Path, exe: &Path, game: &Path, id: &str) -> windows::core::Result<()> {
    let _com = Apartment::init()?;
    // SAFETY: Use Windows' own Shell Link class. Each UTF-16 string lives
    // until the corresponding synchronous call returns.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap()))?;
        link.SetArguments(&HSTRING::from(format!("--play {id}")))?;
        link.SetDescription(&HSTRING::from(format!(
            "Play {} with ButterCap",
            game.display()
        )))?;
        link.SetIconLocation(&HSTRING::from(game), 0)?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(path), true)
    }
}

pub fn create(
    destination: PathBuf,
    game: &Path,
    id: &str,
    cancelled: Arc<AtomicBool>,
) -> io::Result<()> {
    if !destination.is_absolute()
        || !destination
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    {
        return Err(io::Error::other("Choose a Windows shortcut (.lnk) file."));
    }
    let exe = env::current_exe()?;
    let game = game.to_owned();
    let id = id.to_owned();
    std::thread::spawn(move || {
        let file = tempfile::Builder::new()
            .suffix(".lnk")
            .tempfile_in(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?
            .into_temp_path();
        write_link(&file, &exe, &game, &id).map_err(io::Error::other)?;
        if cancelled.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        file.persist_noclobber(destination).map_err(|e| e.error)
    })
    .join()
    .map_err(|_| io::Error::other("Windows shortcut creation failed."))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn link_is_bound_to_a_saved_path_and_method_but_tracks_rate_changes() {
        let dir = tempfile::tempdir_in(env::current_exe().unwrap().parent().unwrap()).unwrap();
        let game = dir.path().join("Test game.exe");
        std::fs::copy(env::current_exe().unwrap(), &game).unwrap();
        assert!(requested(["--play".into(), game.as_os_str().to_owned()].into_iter()).is_err());
        let mut book = Book::open(dir.path());
        assert!(book.shortcut_id(&game).is_none());
        book.select_game(&game).unwrap();
        book.set_launch_mode(&game, LaunchMode::Integrated).unwrap();
        let id = book.shortcut_id(&dir.path().join("TEST GAME.exe")).unwrap();
        assert!(
            requested(["--play".into(), id.clone().into(), "extra".into()].into_iter()).is_err()
        );
        book.set_options(&game, None, 3).unwrap();
        book.set(
            &game,
            buttercap_controller::Profile {
                enabled: true,
                milli_fps: 120_000,
            },
        )
        .unwrap();
        assert_eq!(resolve(&book, dir.path(), &id).unwrap().2, 40_000);
        let link = dir.path().join("My Game.lnk");
        let cancelled = |value| Arc::new(AtomicBool::new(value));
        assert!(create(link.clone(), &game, &id, cancelled(true)).is_err());
        assert!(!link.exists());
        create(link.clone(), &game, &id, cancelled(false)).unwrap();
        book.set_launch_mode(&game, LaunchMode::Vulkan).unwrap();
        assert!(resolve(&book, dir.path(), &id).is_err());
        assert!(create(link.clone(), &game, &id, cancelled(false)).is_err());
        let _com = Apartment::init().unwrap();
        // SAFETY: Load the shortcut we just wrote into a local COM object.
        unsafe {
            let saved: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            saved
                .cast::<IPersistFile>()
                .unwrap()
                .Load(
                    &HSTRING::from(link.as_path()),
                    windows::Win32::System::Com::STGM_READ,
                )
                .unwrap();
            let mut args = [0u16; 128];
            saved.GetArguments(&mut args).unwrap();
            let n = args.iter().position(|&c| c == 0).unwrap();
            assert_eq!(
                String::from_utf16(&args[..n]).unwrap(),
                format!("--play {id}")
            );
        }
    }
}
