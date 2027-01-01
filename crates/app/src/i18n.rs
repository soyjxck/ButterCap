//! Compact dictionaries for the dashboard and native controls. Keep English
//! labels as the stable egui IDs, including across a live language change.
mod arabic;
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
// epaint positions individual glyphs. Native Windows menus perform their
// own shaping and must receive the original logical text.
static ARABIC: LazyLock<HashMap<&str, String>> = LazyLock::new(|| {
    let labels = locales().find(|row| row.0 == "ar").unwrap().2;
    EN.split('|')
        .zip(labels.split('|').map(arabic::display))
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
    // The selected language's fallback font is loaded on demand.
    if code != language() {
        match code {
            "ja" => return "Japanese",
            "zh-CN" => return "Chinese (Simplified)",
            "zh-TW" => return "Chinese (Traditional)",
            "ko" => return "Korean",
            "th" => return "Thai",
            _ => {}
        }
    }
    if code == "ar" {
        static NAME: LazyLock<String> = LazyLock::new(|| arabic::display("العربية"));
        return &NAME;
    }
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|row| row.1)
        .unwrap_or("English")
}
pub fn tr(text: &str) -> &str {
    if language() == "ar"
        && let Some(word) = ARABIC.get(text)
    {
        return word;
    }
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
