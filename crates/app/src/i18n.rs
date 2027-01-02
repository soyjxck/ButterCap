//! Shared translation tables. GPUI and the native shell both shape logical Unicode text.
mod east;
mod other;
mod west;
use std::{cell::Cell, collections::HashMap, sync::LazyLock};
type Locale = (&'static str, &'static str, &'static str);
const EN: &str = concat!(
    "Theme|Settings|Attach|Guide|Update|Start demo|Stop demo|Add game|Game setup|Play options|",
    "Frame limit|On|Off|Frame times|Idle|Live|Frozen|Waiting|Applying|Target|",
    "Ceiling|Export CSV|Frame rate|Average|99th percentile|Jitter|Longest|Running games|View|Detach|",
    "Choose EXE|Launch game|Later|Done|Language|Always on top|Minimize to tray|Start with Windows|Follow foreground games|Global hotkeys|",
    "Gamepad controls|Frame generation|Launcher|Choose launcher|Remove|Back|Toggle limit|Increase FPS|Decrease FPS|Quit ButterCap|",
    "Show ButterCap|Freeze graph|Resume graph|Clear history|Light|Dark|Check for updates|Forget profile|Profile|Game options|",
    "Check again|Disable|Enable|Detected|No frames|Starting|Launch only|Detached|Select a game|Advanced|",
    "Save|Close|Minimize|Maximize|Restore|Theme colors|Using ButterCap|Runtime hook|Game option|Limit|",
    "Settings saved per app|Add a game or start the built-in demo.|CPU intervals before presentation  ·  Last 10 seconds",
    "|Install add-on|Remove add-on|Manual fallback|Reported by SDK|base FPS|Ready to attach|Click Attach to connect",
    "|Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap.",
    "|View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games.",
    "|Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames.",
    "|Link a launcher to the game's rendering EXE. When one process matches, select Attach to connect.",
    "|The minimum base rate is 10 FPS. This combination exceeds the requested output.",
    "|Now|wait|intervals|average wait|ms per frame|No ButterCap limit|Applies at launch|Saving profile…|Default|No connection",
    "|Saved limit|Edit limit|Windows package|Launcher match|Rendering executable|Attaching…|No running games found|Checking for games…|Steam detected|Close panel",
    "|Start the demo to see live frame times.",
    "|Waiting for the next frame…",
    "|Launch from Play options to see live frame times.",
    "|Choose Attach to resume live control.",
    "|Game launch options don’t report frame times.",
    "|Choose a visible game to load ButterCap and apply its saved cap.",
    "|Steam titles and connected games will appear here.",
    "|Use only trusted offline games that allow in-process hooks and have no anti-cheat.",
    "|For a custom rate, edit the number on the dashboard.",
    "|Unrecognized settings saved on disk. Changes last for this session.",
    "|Create game shortcut",
    "|Start this saved profile from a shortcut with its selected launch mode.",
    "|Close the game first. Installs the ButterCap add-on beside this EXE. Requires ReShade with full add-on support.",
    "|Installed. Use the game's normal shortcut or DX / OpenGL mode. Close the game before removal.",
    "|Optional. Requires ReShade with full add-on support and a local ReShade.ini.",
    "|Custom add-on directory detected. Automatic installation is unavailable.",
    "|A different add-on is already present. No files will be overwritten.",
    "|Extract the complete ButterCap package for ReShade integration.",
    "|Game shortcut created.",
    "|Save the game profile before creating a shortcut.",
    "|Could not create a shortcut.",
    "|Choose a readable local launcher EXE.",
    "|Select a different launcher EXE and a valid multiplier.",
    "|Choose Play options to start your game with ButterCap.",
    "|Use only in permitted offline games without anti-cheat.",
    "|Butter Yellow",
    "|Auto|Driver preference|NVIDIA Smooth Motion",
    "|Automatically use 2× when the NVIDIA profile enables Smooth Motion for this renderer.",
    "|Manual override|Waiting for renderer",
    "|Choose Attach, then an offline game. ButterCap applies its saved limit. Detach affects only this session.",
    "|When Live, pick a preset or enter 10–1000 FPS with up to 3 decimals. Turn the limit off or close ButterCap to remove it.",
    "|Use the demo arrow to pick Direct3D 11 or OpenGL. Space pauses Orbit. Esc exits. Freeze the graph and hover to see CPU and wait times.",
    "|All connected instances of this EXE share the saved limit.",
    "|Live Vulkan|DXGI proxy|Install proxy|Remove proxy|View x64 DLLs|View x86 DLLs",
    "|Close the game first. Install dxgi.dll beside the EXE.",
    "|Restore the original dxgi.dll and remove the proxy settings.",
    "|Could not open the graphics folder. Extract the complete ButterCap ZIP.",
    "|The game or its plug-in must load the ButterCap DLL.",
    "|ButterCap loads a graphics hook into the game at launch.",
    "|The game loads the local dxgi.dll. It forwards calls to Windows and paces DXGI frames.",
    "|The game keeps its current renderer. Select Vulkan in the game for live control.",
    "|The game must support Vulkan and allow this launch option.",
    "|Godot requires a whole FPS value.",
    "|The game may ignore t.MaxFPS.",
    "|Changes apply at launch only. No live control or frame data.",
    "|Steam says the game is running. Choose Later to save without starting another copy.",
    "|Choose a limit for the next launch.",
    "|Remove the limit and profile without closing the game.",
    "|Couldn’t read the game EXE. Check the path and permissions.",
    "|Install the managed DXGI proxy for this EXE before launching.",
    "|Extract the complete ZIP. The matching Vulkan layer is missing or invalid.",
    "|Put ButterCap in a folder without semicolons.",
    "|Game profiles",
    "|Connection blocked|Retry|Stopping…|Demo renderer|Release notes|Checking…|Download update|Downloading…|Install & restart|Check on startup",
    "|Session only|Launched by ButterCap|Loading…|Choose another folder|No matching files|File name or path|This PC|Desktop|Parent folder|Open",
    "|Use the Windows file dialog|Replace the existing CSV?|Replace|Select the game's executable|Export frame times|Saving…|Other apps|Attach to this app?|Get full ZIP|Several copies",
    "|Possible match for {name}|Possible anti-cheat match, product unknown|The selected executable matched a protection rule.",
    "|The game folder contains a protection indicator. This does not confirm that protection is active.|The system-wide check found a match. It may be unrelated to the selected game.|Possible anti-cheat detected. Close the game and remove the DXGI proxy.",
    "|Couldn’t attach|Choose one in Running games|Waiting for frames and confirmation of the selected limit.",
    "|The game requested nonblocking frames. Pacing is paused.|These don’t look like games. ButterCap asks before attaching to one.|This doesn’t look like a game. Attaching loads ButterCap into the app and can make it unstable.",
    "|Windows games (*.exe)|CSV files (*.csv)|Windows shortcut (*.lnk)",
    "|Update interrupted.|Checking GitHub Releases…|ButterCap is up to date",
    "|An update is available, but this folder is missing|Extract the full ZIP to update.|ButterCap {version} is available",
    "|Downloading and checking SHA-256…|Close connected games and Orbit first|Version {version} is ready. A backup will be kept.",
    "|Waiting for the game to connect…|Loading ButterCap into this process…|Installed. The game loads it at every start.",
    "|Couldn’t launch.|Run ButterCap as a standard user.|The game files changed. Review the proxy settings and try again.",
    "|ButterCap couldn’t check the game folder for anti-cheat. Check the folder permissions and restart the game.",
);
fn locales() -> impl Iterator<Item = Locale> {
    std::iter::once(("en", "English", EN)).chain(
        west::LANGS
            .iter()
            .chain(east::LANGS)
            .chain(other::LANGS)
            .copied(),
    )
}
pub static LANGUAGES: LazyLock<Vec<(&str, &str)>> =
    LazyLock::new(|| locales().map(|(code, name, _)| (code, name)).collect());
static CATALOG: LazyLock<Vec<HashMap<&str, &str>>> = LazyLock::new(|| {
    locales()
        .map(|(_, _, labels)| EN.split('|').zip(labels.split('|')).collect())
        .collect()
});
thread_local! { static ACTIVE:Cell<usize>=const {Cell::new(0)}; }

pub fn set(code: &str) {
    ACTIVE.set(LANGUAGES.iter().position(|(c, _)| *c == code).unwrap_or(0));
}
pub fn language() -> &'static str {
    LANGUAGES[ACTIVE.get()].0
}
pub fn name(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|row| row.1)
        .unwrap_or("English")
}
pub fn tr(text: &str) -> &str {
    native(text)
}
pub fn native(text: &str) -> &str {
    let i = ACTIVE.get();
    if i == 0 {
        return text;
    }
    CATALOG[i].get(text).copied().unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_and_instructions_use_the_selected_language() {
        for (code, _, _) in locales() {
            set(code);
            let catalog = &CATALOG[ACTIVE.get()];
            // A missing key normally falls back to the English argument. The
            // UI tests use tr() to find buttons, so a lookup alone can't catch it.
            for key in [
                "Connection blocked",
                "Retry",
                "Stopping…",
                "Demo renderer",
                "Release notes",
                "Checking…",
                "Download update",
                "Downloading…",
                "Install & restart",
                "Check on startup",
                "Session only",
                "Launched by ButterCap",
                "Loading…",
                "Choose another folder",
                "No matching files",
                "File name or path",
                "This PC",
                "Desktop",
                "Parent folder",
                "Open",
                "Use the Windows file dialog",
                "Replace the existing CSV?",
                "Replace",
                "Select the game's executable",
                "Export frame times",
                "Saving…",
                "Other apps",
                "Attach to this app?",
                "Get full ZIP",
                "Several copies",
                "Couldn’t launch.",
                "Run ButterCap as a standard user.",
                "The game files changed. Review the proxy settings and try again.",
                "ButterCap couldn’t check the game folder for anti-cheat. Check the folder permissions and restart the game.",
            ] {
                assert!(catalog.contains_key(key), "missing key {key}");
                if code != "en" && key != "Desktop" {
                    assert_ne!(tr(key), key, "{code} is missing {key}");
                }
            }
            assert!(
                tr("Choose Play options to start your game with ButterCap.")
                    .contains(tr("Play options")),
                "{code}"
            );
            assert!(
                tr("Choose one in Running games").contains(tr("Running games")),
                "{code}"
            );
            assert!(
                tr("Choose a visible game to load ButterCap and apply its saved cap.")
                    .contains("ButterCap"),
                "{code}"
            );
            assert_eq!(
                tr("Possible match for {name}").matches("{name}").count(),
                1,
                "{code}"
            );
            assert!(
                tr("Possible anti-cheat detected. Close the game and remove the DXGI proxy.")
                    .contains("DXGI"),
                "{code}"
            );
            for key in [
                "ButterCap {version} is available",
                "Version {version} is ready. A backup will be kept.",
            ] {
                assert_eq!(tr(key).matches("{version}").count(), 1, "{code}");
            }
            for (key, pattern) in [
                ("Windows games (*.exe)", "*.exe"),
                ("CSV files (*.csv)", "*.csv"),
                ("Windows shortcut (*.lnk)", "*.lnk"),
            ] {
                assert!(catalog[key].contains(pattern), "{code} missing {pattern}");
            }
        }
        set("en");
    }

    #[test]
    fn arabic_settings_use_short_paragraphs_in_reading_order() {
        set("ar");
        let hotkeys = tr(
            "Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap.",
        );
        let gamepad = tr(
            "View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games.",
        );
        for (text, keys) in [
            (hotkeys, ["Alt+Shift+L", "Alt+Shift+Up/Down", "Alt+Shift+B"]),
            (gamepad, ["View + Menu", "A", "الكتف"]),
        ] {
            assert_eq!(text.lines().count(), keys.len());
            for (line, key) in text.lines().zip(keys) {
                assert!(line.contains(key), "{key} missing from {line}");
            }
        }
        set("en");
    }

    #[test]
    fn setup_and_guide_keep_technical_names_in_every_language() {
        for (code, _, _) in locales() {
            set(code);
            for (key, tokens) in [
                (
                    "Automatically use 2× when the NVIDIA profile enables Smooth Motion for this renderer.",
                    &["2×", "NVIDIA", "Smooth Motion"][..],
                ),
                (
                    "Use the demo arrow to pick Direct3D 11 or OpenGL. Space pauses Orbit. Esc exits. Freeze the graph and hover to see CPU and wait times.",
                    &["Direct3D 11", "OpenGL", "Orbit"],
                ),
                ("View x64 DLLs", &["x64"]),
                ("View x86 DLLs", &["x86"]),
                ("The game may ignore t.MaxFPS.", &["t.MaxFPS"]),
                (
                    "Close the game first. Install dxgi.dll beside the EXE.",
                    &["dxgi.dll"],
                ),
            ] {
                if code != "en" {
                    assert_ne!(native(key), key, "{code} is missing {key}");
                }
                for token in tokens {
                    assert!(tr(key).contains(*token), "{code} lost {token} in {key}");
                }
            }
            assert_eq!(tr("NVIDIA Smooth Motion"), "NVIDIA Smooth Motion");
            assert!(CATALOG[ACTIVE.get()].contains_key("Auto"));
            assert!(CATALOG[ACTIVE.get()].contains_key("NVIDIA Smooth Motion"));
        }
        set("en");
    }

    #[test]
    fn locale_tables_are_complete_and_stable() {
        let mut seen = std::collections::HashSet::new();
        let keys: std::collections::HashSet<_> = EN.split('|').collect();
        assert_eq!(
            keys.len(),
            EN.split('|').count(),
            "duplicate translation key"
        );
        for (code, _, labels) in locales() {
            assert!(seen.insert(code));
            assert_eq!(labels.split('|').count(), EN.split('|').count(), "{code}");
            assert!(labels.split('|').all(|s| !s.trim().is_empty()));
            set(code);
            assert_eq!(native("Settings"), labels.split('|').nth(1).unwrap());
            assert!(!tr("Settings").is_empty());
            assert_eq!(tr("Caravan.exe"), "Caravan.exe");
            if code != "en" {
                for key in [
                    "Game profiles",
                    "Create game shortcut",
                    "Game shortcut created.",
                    "Start this saved profile from a shortcut with its selected launch mode.",
                    "Extract the complete ButterCap package for ReShade integration.",
                    "Start the demo to see live frame times.",
                    "Driver preference",
                    "Manual override",
                    "Waiting for renderer",
                    "Install proxy",
                    "Remove proxy",
                    "Choose Attach, then an offline game. ButterCap applies its saved limit. Detach affects only this session.",
                    "When Live, pick a preset or enter 10–1000 FPS with up to 3 decimals. Turn the limit off or close ButterCap to remove it.",
                    "Choose a limit for the next launch.",
                    "Extract the complete ZIP. The matching Vulkan layer is missing or invalid.",
                ] {
                    assert_ne!(native(key), key, "{code} is missing {key}");
                }
            }
        }
        // Keep each supported variant selectable, even if two names change
        // or a new translation happens to replace an existing one.
        for code in [
            "en", "fr", "it", "de", "es", "bg", "cs", "da", "nl", "fi", "el", "hu", "id", "ja",
            "ko", "ms", "no", "pl", "pt-BR", "pt", "ro", "ru", "zh-CN", "es-419", "sv", "th",
            "zh-TW", "tr", "uk", "vi", "ar", "hr",
        ] {
            assert!(seen.contains(code), "Missing locale {code}");
        }
        set("ms");
        assert_eq!(name("ms"), "Bahasa Melayu");
        assert_eq!(tr("Settings"), "Tetapan");
        assert_eq!(tr("Choose launcher"), "Pilih pelancar");
        assert_eq!(tr("Game shortcut created."), "Pintasan permainan dicipta.");
        assert_eq!(tr("Butter Yellow"), "Kuning mentega");
        set("unknown");
        assert_eq!(language(), "en");
    }
}
