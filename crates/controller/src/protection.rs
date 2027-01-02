//! Refuse optional game integrations when there are signs of protection.
//! Absence of these indicators does not establish that a game is safe.
use std::{fmt, io, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

// Only describe the rule that already refused the operation. A generic
// launcher, game name or suffix doesn't establish which product is present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
    Product(&'static str),
    Unspecified,
}

use Signal::{Product, Unspecified};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Game,
    Folder,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtectionWarning {
    signal: Signal,
    source: Source,
}

impl ProtectionWarning {
    pub fn product_name(self) -> Option<&'static str> {
        match self.signal {
            Product(name) => Some(name),
            Unspecified => None,
        }
    }

    pub fn summary(self) -> String {
        match self.signal {
            Product(name) => format!("Possible match for {name}"),
            Unspecified => "Possible anti-cheat match, product unknown".into(),
        }
    }

    pub fn detail(self) -> &'static str {
        match self.source {
            Source::Game => "The selected executable matched a protection rule.",
            Source::Folder => {
                "The game folder contains a protection indicator. This does not confirm that protection is active."
            }
            Source::System => {
                "The system-wide check found a match. It may be unrelated to the selected game."
            }
        }
    }
}

impl fmt::Display for ProtectionWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Integration blocked. {}. {}",
            self.summary(),
            self.detail()
        )
    }
}

impl std::error::Error for ProtectionWarning {}

fn protected_name(name: &str) -> Option<Signal> {
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "easyanticheat.exe" | "easyanticheat_eos.exe" => Product("Easy Anti-Cheat"),
        "beservice.exe" | "beservice_x64.exe" | "battleye.exe" => Product("BattlEye"),
        "vgc.exe" => Product("Riot Vanguard"),
        "eaanticheat.gameservice.exe" | "eaanticheat.gameservicelauncher.exe" => {
            Product("EA anticheat")
        }
        "faceitservice.exe" | "faceitclient.exe" => Product("FACEIT Anti-Cheat"),
        "start_protected_game.exe"
        | "valorant-win64-shipping.exe"
        | "cs2.exe"
        | "r5apex.exe"
        | "fortniteclient-win64-shipping.exe" => Unspecified,
        _ if lower.ends_with("_be.exe")
            || lower.ends_with("_eac.exe")
            || lower.ends_with("_eac_eos.exe") =>
        {
            Unspecified
        }
        _ => return None,
    })
}

fn refused(signal: Signal, source: Source) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        ProtectionWarning { signal, source },
    )
}

/// Non-authorizing advisory for a proxy that has already started outside the
/// controller (for example through Steam). Install and launch use check_game.
pub fn check_game_files(path: &Path) -> io::Result<()> {
    check_files(path)?;
    let target = crate::resolve_local_path(path);
    if !crate::same_path(&target, path) {
        check_files(&target)?;
    }
    Ok(())
}

fn check_files(path: &Path) -> io::Result<()> {
    if let Some(signal) = path
        .file_name()
        .and_then(|n| protected_name(&n.to_string_lossy()))
    {
        return Err(refused(signal, Source::Game));
    }
    // Cover a game root and common nested layouts such as Game\Binaries\Win64.
    for (depth, dir) in path.ancestors().skip(1).take(4).enumerate() {
        let Some(name) = dir.file_name() else { break };
        // These folders hold unrelated games as well. The EXE's own folder
        // always counts, and a game can use such a name for a subfolder.
        if depth > 0
            && [
                "common",
                "steamapps",
                "games",
                "program files",
                "program files (x86)",
                "windowsapps",
                "xboxgames",
            ]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
        {
            continue;
        }
        for (marker, signal) in [
            ("EasyAntiCheat", Product("Easy Anti-Cheat")),
            ("EasyAntiCheat_EOS", Product("Easy Anti-Cheat")),
            ("BattlEye", Product("BattlEye")),
            ("start_protected_game.exe", Unspecified),
            ("EasyAntiCheat_EOS_Setup.exe", Product("Easy Anti-Cheat")),
            (
                "EAAntiCheat.GameServiceLauncher.exe",
                Product("EA anticheat"),
            ),
            ("EasyAntiCheat_x64.dll", Product("Easy Anti-Cheat")),
            ("EasyAntiCheat_x86.dll", Product("Easy Anti-Cheat")),
            ("BEClient.dll", Product("BattlEye")),
            ("BEClient_x64.dll", Product("BattlEye")),
            ("GameGuard", Product("GameGuard")),
            ("ACE-Base64.dll", Product("Anti-Cheat Expert")),
        ] {
            if dir.join(marker).try_exists()? {
                return Err(refused(signal, Source::Folder));
            }
        }
    }
    Ok(())
}

// Check again at the action boundary. Do not assume a previous scan is current.
// Only process names are read, never game memory. No results are persisted.
pub fn check_game(path: &Path) -> io::Result<()> {
    check_game_files(path)?;
    match process_names()?
        .iter()
        .find_map(|name| protected_name(name))
    {
        Some(signal) => Err(refused(signal, Source::System)),
        None => Ok(()),
    }
}

// This crate's own tests supply the list, so their result doesn't depend on
// what else runs on the PC. Every other build scans the real one.
#[cfg(not(test))]
use running_processes as process_names;
#[cfg(test)]
use tests::process_names;

fn running_processes() -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    // SAFETY: this snapshot owns a read-only list of process records. The
    // entry size is initialised for the W APIs and the handle is closed once.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(list, &mut entry);
        while more != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            names.push(String::from_utf16_lossy(&entry.szExeFile[..len]));
            more = Process32NextW(list, &mut entry);
        }
        let error = io::Error::last_os_error();
        CloseHandle(list);
        if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(error);
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AddonStatus, GameAddon, GameImage, LaunchMode};
    use std::{cell::RefCell, fs};

    thread_local! {
        static PROCESSES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn process_names() -> io::Result<Vec<String>> {
        Ok(PROCESSES.with_borrow(Vec::clone))
    }

    /// Pretend that only this process runs on the PC.
    fn while_running(name: &str, work: impl FnOnce()) {
        PROCESSES.set(vec![name.into()]);
        work();
        PROCESSES.take();
    }

    #[test]
    fn advisory_for_an_existing_proxy_only_reports_the_games_own_files() {
        let root = crate::test_dir("proxy-advisory");
        let game = root.join("Game.exe");
        while_running("vgc.exe", || {
            assert!(check_game(&game).is_err());
            check_game_files(&game).unwrap();
            fs::create_dir(root.join("BattlEye")).unwrap();
            let error = check_game_files(&game).unwrap_err();
            assert!(error.to_string().contains("BattlEye"));
        });
    }

    #[test]
    fn a_listed_process_blocks_every_integration_but_no_removal() {
        let root = crate::test_dir("protected-process");
        let game = root.join("Game.exe");
        fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
        fs::write(root.join("ReShade.ini"), "").unwrap();
        fs::create_dir(root.join("addons")).unwrap();
        let image = GameImage::inspect(&game).unwrap();
        let addon = || GameAddon::inspect(&game, &root.join("addons")).unwrap();
        fs::write(root.join("addons").join(addon().file_name()), b"add-on").unwrap();
        let files = || fs::read_dir(&root).unwrap().count();
        let before = files();
        for name in ["vgc.exe", "FACEITSERVICE.EXE", "cs2.exe"] {
            while_running(name, || {
                for blocked in [
                    check_game(&game),
                    image.inject_dxgi(std::process::id(), &root),
                    image.install_dxgi_proxy(&root).map(drop),
                    addon().install().map(drop),
                    image.command(&root, LaunchMode::Vulkan, 0).map(drop),
                    image.command(&root, LaunchMode::DxgiProxy, 0).map(drop),
                    image.command(&root, LaunchMode::DxgiInjection, 0).map(drop),
                ] {
                    let error = blocked.unwrap_err();
                    let reason = error.get_ref().unwrap();
                    assert!(reason.is::<ProtectionWarning>(), "{name}: {error}");
                }
            });
        }
        assert_eq!(files(), before);
        addon().install().unwrap();
        while_running("vgc.exe", || {
            addon().remove().unwrap();
        });
        assert_eq!(addon().status(), AddonStatus::Ready);
    }

    #[test]
    fn the_real_scan_sees_running_processes() {
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_str().unwrap();
        assert!(running_processes().unwrap().iter().any(|name| name == own));
    }

    #[test]
    fn shared_folder_names_hide_neither_the_game_root_nor_its_exe() {
        for (exe, marker, found) in [
            (r"Games\Game.exe", "Games", true),
            (r"Game\common\Game.exe", "Game", true),
            (r"Game\Games\bin\Game.exe", "Game", true),
            (r"steamapps\common\Game\Game.exe", "steamapps/common", false),
            (r"Games\Game\Game.exe", "Games", false),
        ] {
            let root = crate::test_dir("shared-folder");
            let path = root.join(exe);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            check_files(&path).unwrap();
            fs::create_dir(root.join(marker).join("BattlEye")).unwrap();
            assert_eq!(check_files(&path).is_err(), found, "{exe}");
        }
    }

    #[test]
    fn protected_launchers_and_adjacent_installations_are_refused() {
        for name in [
            "START_PROTECTED_GAME.EXE",
            "Game_BE.exe",
            "EasyAntiCheat_EOS.exe",
            "BEService.exe",
            "vgc.exe",
        ] {
            assert!(protected_name(name).is_some());
        }
        assert!(protected_name("Baseball.exe").is_none());
        let root = crate::test_dir("protection");
        let path = root.join(r"Game\Binaries\Win64\Game.exe");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        check_files(&path).unwrap();
        std::fs::create_dir(root.join("EasyAntiCheat")).unwrap();
        let err = check_files(&path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let warning = err
            .get_ref()
            .unwrap()
            .downcast_ref::<ProtectionWarning>()
            .unwrap();
        assert_eq!(warning.source, Source::Folder);
        assert_eq!(warning.signal, Product("Easy Anti-Cheat"));
        assert!(err.to_string().contains("game folder"));
        assert!(!err.to_string().contains("Game.exe"));
    }

    #[test]
    fn warnings_explain_a_possible_match_without_exposing_process_details() {
        let signal = protected_name("BEService.exe").unwrap();
        let err = refused(signal, Source::System);
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let message = err.to_string();
        assert!(message.contains("BattlEye"));
        assert!(message.contains("system-wide"));
        assert!(message.contains("unrelated"));
        assert!(!message.contains("BEService.exe"));

        let err = check_files(Path::new("START_PROTECTED_GAME.EXE")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("product unknown"));
        assert!(err.to_string().contains("selected executable"));
        assert_eq!(protected_name("GAME_EAC_EOS.EXE"), Some(Unspecified));
    }
}
