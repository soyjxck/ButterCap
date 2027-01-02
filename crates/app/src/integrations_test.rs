//! Drive the proxy and add-on controls against throwaway game folders.
use super::*;
use buttercap_controller::{AddonStatus, DxgiProxyState};
use std::path::PathBuf;

const MOD: &[u8] = b"a mod's dxgi.dll";

/// Just enough of a 64-bit program or DLL to be recognised. Neither is ever
/// started or loaded.
fn image(dll: bool, tail: &[&[u8]]) -> Vec<u8> {
    let mut pe = vec![0u8; 90];
    pe[..2].copy_from_slice(b"MZ");
    pe[60] = 64;
    pe[64..68].copy_from_slice(b"PE\0\0");
    pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[84] = 2;
    pe[86..88].copy_from_slice(&if dll { 0x2002u16 } else { 2 }.to_le_bytes());
    pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    pe.extend(tail.concat());
    pe
}

struct Game {
    app: PathBuf,
    folder: PathBuf,
}

impl Game {
    fn new(app: &Path) -> Self {
        let game = Self {
            app: app.to_owned(),
            folder: app.join("game"),
        };
        for folder in ["game", "graphics/x64", "addons"] {
            fs::create_dir_all(app.join(folder)).unwrap();
        }
        fs::write(game.exe(), image(false, &[])).unwrap();
        game.package("old");
        game
    }
    fn exe(&self) -> PathBuf {
        self.folder.join("Game.exe")
    }
    fn dll(&self) -> PathBuf {
        self.folder.join("dxgi.dll")
    }
    fn proxy(version: &str) -> Vec<u8> {
        image(true, &[b"ButterCapDxgiProxy.dll\0", version.as_bytes()])
    }
    fn addon(version: &str) -> Vec<u8> {
        let name = "OriginalFilename\0ButterCap.addon64\0".encode_utf16();
        let name: Vec<_> = name.flat_map(u16::to_le_bytes).collect();
        image(true, &[&name, version.as_bytes()])
    }
    /// Replace the packaged files, as an update of ButterCap does.
    fn package(&self, version: &str) {
        let proxy = self.app.join("graphics/x64/ButterCapDxgiProxy.dll");
        fs::write(proxy, Self::proxy(version)).unwrap();
        fs::write(
            self.app.join("addons/ButterCap.addon64"),
            Self::addon(version),
        )
        .unwrap();
    }
}

impl Harness {
    fn proxy_page(&mut self, game: &Game) {
        self.change(|app| {
            app.model.add_game(&game.exe());
            app.model.choose_mode(LaunchMode::DxgiProxy);
        });
    }

    fn proxy(&self) -> Option<DxgiProxyState> {
        self.read(|app| app.model.dxgi_proxy_state())
    }

    /// Return the line that starts with this text. It must be readable for a
    /// screen reader and lie inside the open panel.
    #[track_caller]
    fn line(&mut self, panel: &str, text: &str) -> String {
        let dialog = self.dialog(panel);
        let line = self
            .controls()
            .into_iter()
            // A successful update also leaves a notice on the dashboard.
            .rfind(|control| control.label.starts_with(text))
            .unwrap_or_else(|| panic!("missing {text:?}"));
        assert_eq!(line.role, Role::Label);
        assert_eq!(line.value, line.label);
        assert!(line.bounds.is_contained_within(&dialog), "{text}");
        line.label
    }

    fn has(&mut self, text: &str) -> bool {
        self.controls()
            .iter()
            .any(|control| control.label.starts_with(text))
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn an_unknown_addon_version_stays_visible_and_untouched() {
    let dir = folder();
    let game = Game::new(dir.path());
    let record = game.folder.join("ButterCap.addon64.json");
    let newer = br#"{"Version":99,"AddonSha256":"later"}"#;
    fs::write(&record, newer).unwrap();
    let mut test = Harness::new(dir.path());
    test.change(|app| {
        app.model.add_game(&game.exe());
        app.model.open_options();
        app.model.choose_generation(false, 2);
    });
    test.line("Game options", "ReShade · ");
    assert!(!test.has("Install add-on") && !test.has("Remove add-on"));
    assert_eq!(fs::read(&record).unwrap(), newer);
    fs::remove_file(&record).unwrap();
    test.change(|app| app.model.open_options());
    assert!(!test.has("ReShade · "));
    assert!(test.has("Install add-on"));
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn the_proxy_page_follows_what_is_beside_the_game() {
    let dir = folder();
    let game = Game::new(dir.path());
    let mut test = Harness::new(dir.path());
    test.proxy_page(&game);
    // A mod appeared after the panel was drawn. The first click must only
    // refresh the warning and leave that file untouched.
    assert!(!test.has("Another dxgi.dll is in this folder"));
    fs::write(game.dll(), MOD).unwrap();
    test.click("Install proxy");
    assert_eq!(fs::read(game.dll()).unwrap(), MOD);
    assert!(test.has("The game files changed."));
    assert_eq!(
        test.proxy(),
        Some(DxgiProxyState::NotInstalled { replaces: true })
    );
    test.line("Game setup", "Another dxgi.dll is in this folder");
    // Nothing is installed, so Remove has no effect.
    test.click("Remove proxy");
    assert_eq!(fs::read(game.dll()).unwrap(), MOD);

    // The click runs the real anti-cheat check of this PC.
    let allowed = buttercap_controller::check_game(&game.exe()).is_ok();
    test.click("Install proxy");
    if !allowed {
        assert!(test.read(|app| app.model.setup_error.as_ref().unwrap().contains("blocked")));
        assert_eq!(fs::read(game.dll()).unwrap(), MOD);
        return;
    }
    assert_eq!(test.proxy(), Some(DxgiProxyState::Installed));
    assert!(test.read(|app| app.model.setup_error.is_none()));
    test.line(
        "Game setup",
        "DXGI proxy installed. The other dxgi.dll stays off",
    );
    assert!(!test.has("Another dxgi.dll is in this folder"));
    // The second half of a double click lands on the same spot.
    test.click("Install proxy");
    assert_eq!(fs::read(game.dll()).unwrap(), Game::proxy("old"));

    game.package("new");
    test.change(|app| app.model.setup_game());
    assert_eq!(test.proxy(), Some(DxgiProxyState::Outdated));
    assert!(test.read(|app| app.model.setup_error.is_none()));
    test.line("Game setup", "Installed by another ButterCap version.");
    test.click("Update");
    assert_eq!(test.proxy(), Some(DxgiProxyState::Installed));
    test.line("Game setup", "DXGI proxy updated.");
    assert_eq!(fs::read(game.dll()).unwrap(), Game::proxy("new"));

    // Drawing uses the stored state. Opening the page again looks at the disk.
    fs::remove_file(game.dll()).unwrap();
    test.change(|_| {});
    assert_eq!(test.proxy(), Some(DxgiProxyState::Installed));
    test.change(|app| app.model.setup_game());
    assert_eq!(
        test.proxy(),
        Some(DxgiProxyState::Stale { replaces: false })
    );
    test.line(
        "Game setup",
        "ButterCap’s dxgi.dll is missing or was replaced.",
    );
    assert!(test.read(|app| app.model.setup_error.is_some()));
    test.click("Remove proxy");
    let text = test.line("Game setup", "DXGI proxy removed");
    assert_eq!(
        text,
        "DXGI proxy removed and the original dxgi.dll restored."
    );
    assert_eq!(fs::read(game.dll()).unwrap(), MOD);
    assert_eq!(fs::read_dir(&game.folder).unwrap().count(), 2);
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn a_proxy_from_an_older_version_is_renamed_and_the_panel_says_so() {
    let dir = folder();
    let game = Game::new(dir.path());
    fs::write(game.dll(), Game::proxy("0.6.1")).unwrap();
    let record = format!(
        r#"{{"Version":1,"Executable":{:?},"HadOriginal":false}}"#,
        game.exe()
    );
    fs::write(game.folder.join("ButterCap.dxgi.proxy.json"), record).unwrap();
    let mut test = Harness::new(dir.path());
    test.proxy_page(&game);
    assert_eq!(test.proxy(), Some(DxgiProxyState::Outdated));
    test.click("Remove proxy");
    let text = test.line("Game setup", "DXGI proxy removed");
    assert_eq!(
        text,
        "DXGI proxy removed. The old file was kept as dxgi.dll.kept-1."
    );
    assert_eq!(
        test.proxy(),
        Some(DxgiProxyState::NotInstalled { replaces: false })
    );
    assert!(!game.dll().exists());
    assert_eq!(
        fs::read(game.folder.join("dxgi.dll.kept-1")).unwrap(),
        Game::proxy("0.6.1")
    );

    // ReShade keeps its DLL. The page says why and offers no installation.
    fs::write(game.dll(), b"ReShadeRegisterAddon\0").unwrap();
    test.change(|app| app.model.setup_game());
    assert_eq!(test.proxy(), None);
    assert!(test.read(|app| app.model.setup_error.as_ref().unwrap().contains("ReShade")));
    test.click("Install proxy");
    assert!(!game.folder.join("ButterCap.dxgi.proxy.json").exists());
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn an_add_on_from_another_version_offers_update_and_removal() {
    let dir = folder();
    let game = Game::new(dir.path());
    let installed = game.folder.join("ButterCap.addon64");
    fs::write(game.folder.join("ReShade.ini"), "").unwrap();
    fs::write(&installed, Game::addon("0.6.1")).unwrap();
    let mut test = Harness::new(dir.path());
    let status = |test: &Harness| test.read(|app| app.model.addon.as_ref().unwrap().status());
    test.change(|app| {
        app.model.add_game(&game.exe());
        app.model.open_options();
    });
    assert_eq!(status(&test), AddonStatus::Outdated);
    test.line("Game options", "Installed by another ButterCap version.");
    if buttercap_controller::check_game(&game.exe()).is_ok() {
        test.click("Update");
        assert_eq!(status(&test), AddonStatus::Installed);
        let text = test.line("Game options", "ReShade add-on updated.");
        assert!(
            text.ends_with("kept as ButterCap.addon64.kept-1."),
            "{text}"
        );
        assert_eq!(fs::read(&installed).unwrap(), Game::addon("old"));
        // The second half of a double click lands on the same spot.
        test.click("Install add-on");
        assert_eq!(status(&test), AddonStatus::Installed);
    }
    test.click("Remove add-on");
    assert_eq!(status(&test), AddonStatus::Ready);
    test.line("Game options", "ReShade add-on removed.");
    assert!(!installed.exists());
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn frame_generation_advice_depends_on_who_counts_the_frames() {
    let dir = folder();
    let game = Game::new(dir.path());
    let mut test = Harness::new(dir.path());
    test.change(|app| app.model.add_game(&game.exe()));
    for (mode, counted) in [
        (LaunchMode::DxgiInjection, true),
        (LaunchMode::DxgiProxy, true),
        (LaunchMode::UnityVulkan, true),
        (LaunchMode::Integrated, false),
        (LaunchMode::GodotLimit, false),
    ] {
        test.change(|app| {
            app.model.setup_game();
            app.model.choose_mode(mode);
            app.model.open_options();
        });
        let advice = if counted {
            "ButterCap already counts generated frames in this mode"
        } else {
            "Match the game's output multiplier."
        };
        test.line("Game options", advice);
    }
}

#[test]
#[ignore = "Uses the local ButterCap endpoint"]
fn proxy_and_add_on_buttons_fit_in_every_language() {
    let dir = folder();
    let game = Game::new(dir.path());
    let mut test = Harness::new(dir.path());
    test.resize(crate::MIN_SIZE);
    test.proxy_page(&game);
    for &(code, _) in i18n::LANGUAGES.iter() {
        test.change(|app| {
            app.model.settings.language = code.into();
            i18n::set(code);
            app.model.setup_game();
        });
        let dialog = test.dialog("Game setup");
        test.row(dialog, &["Remove proxy", "Install proxy"]);
        test.change(|app| app.model.open_options());
        let dialog = test.dialog("Game options");
        test.row(dialog, &["Remove add-on", "Install add-on"]);
    }
}
