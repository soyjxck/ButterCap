//! Refuse optional game integrations when there are signs of protection.
//! Absence of these indicators does not establish that a game is safe.
use std::{io, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

fn protected_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "start_protected_game.exe"
            | "easyanticheat.exe"
            | "easyanticheat_eos.exe"
            | "beservice.exe"
            | "beservice_x64.exe"
            | "battleye.exe"
            | "vgc.exe"
            | "eaanticheat.gameservice.exe"
            | "eaanticheat.gameservicelauncher.exe"
            | "faceitservice.exe"
            | "faceitclient.exe"
            | "valorant-win64-shipping.exe"
            | "cs2.exe"
            | "r5apex.exe"
            | "fortniteclient-win64-shipping.exe"
    ) || lower.ends_with("_be.exe")
        || lower.ends_with("_eac.exe")
        || lower.ends_with("_eac_eos.exe")
}

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Possible anti-cheat protection detected. ButterCap will not load a game integration.",
    )
}

fn check_files(path: &Path) -> io::Result<()> {
    if path
        .file_name()
        .is_some_and(|n| protected_name(&n.to_string_lossy()))
    {
        return Err(refused());
    }
    // Cover a game root and common nested layouts such as Game\Binaries\Win64.
    for dir in path.ancestors().skip(1).take(4) {
        let Some(name) = dir.file_name() else { break };
        if [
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
            break;
        }
        for marker in [
            "EasyAntiCheat",
            "EasyAntiCheat_EOS",
            "BattlEye",
            "start_protected_game.exe",
            "EasyAntiCheat_EOS_Setup.exe",
            "EAAntiCheat.GameServiceLauncher.exe",
            "EasyAntiCheat_x64.dll",
            "EasyAntiCheat_x86.dll",
            "BEClient.dll",
            "BEClient_x64.dll",
            "GameGuard",
            "ACE-Base64.dll",
        ] {
            if dir.join(marker).try_exists()? {
                return Err(refused());
            }
        }
    }
    Ok(())
}

// Check again at the action boundary. Do not assume a previous scan is current.
// Only process names are read, never game memory. No results are persisted.
pub fn check_game(path: &Path) -> io::Result<()> {
    check_files(path)?;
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
        let result = loop {
            if more == 0 {
                let e = io::Error::last_os_error();
                break if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    Ok(())
                } else {
                    Err(e)
                };
            }
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            if protected_name(&String::from_utf16_lossy(&entry.szExeFile[..len])) {
                break Err(refused());
            }
            more = Process32NextW(list, &mut entry);
        };
        CloseHandle(list);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_launchers_and_adjacent_installations_are_refused() {
        for name in [
            "START_PROTECTED_GAME.EXE",
            "Game_BE.exe",
            "EasyAntiCheat_EOS.exe",
            "BEService.exe",
            "vgc.exe",
        ] {
            assert!(protected_name(name));
        }
        assert!(!protected_name("Baseball.exe"));
        let root = crate::test_dir("protection");
        let path = root.join(r"Game\Binaries\Win64\Game.exe");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        check_files(&path).unwrap();
        std::fs::create_dir(root.join("EasyAntiCheat")).unwrap();
        assert_eq!(
            check_files(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
