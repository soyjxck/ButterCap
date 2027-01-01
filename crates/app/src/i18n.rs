//! Compact dictionaries for the dashboard and native controls. Keep English
//! labels as the stable egui IDs, including across a live language change.
mod arabic;
mod east;
mod other;
mod west;
use std::{cell::Cell, collections::HashMap, sync::LazyLock};
type Locale = (&'static str, &'static str, &'static str);
const EN: &str = "Theme|Settings|Attach|Guide|Update|Start demo|Stop demo|Add game|Game setup|Play options|Frame limit|On|Off|Frame times|Idle|Live|Frozen|Waiting|Applying|Target|Ceiling|Export CSV|Frame rate|Average|99th percentile|Jitter|Longest|Running games|View|Detach|Choose EXE|Launch game|Later|Done|Language|Always on top|Minimize to tray|Start with Windows|Follow foreground games|Global hotkeys|Gamepad controls|Frame generation|Launcher|Choose launcher|Remove|Back|Toggle limit|Increase FPS|Decrease FPS|Quit ButterCap|Show ButterCap|Freeze graph|Resume graph|Clear history|Light|Dark|Check for updates|Forget profile|Profile|Game options|Check again|Disable|Enable|Detected|No frames|Starting|Launch only|Detached|Select a game|Advanced|Save|Close|Minimize|Maximize|Restore|Theme colors|Using ButterCap|Runtime hook|Game option|Limit|Settings saved per app|Add a game or start the built-in demo.|CPU intervals before presentation  ·  Last 10 seconds|Install add-on|Remove add-on|Manual fallback|Reported by SDK|base FPS|Ready to attach|Click Attach to connect|Alt+Shift+L toggles the selected limit. Alt+Shift+Up/Down adjusts it by 1 FPS. Alt+Shift+B shows or hides ButterCap.|View + Menu shows or hides ButterCap. On the dashboard use A to toggle, B to minimize, up/down for FPS and the shoulder buttons to switch games.|Match the game's output multiplier. SDK reports take priority. Graph and CSV show base frames.|Link a launcher to the game's rendering EXE. When one process matches, select Attach to connect.|The minimum base rate is 10 FPS. This combination exceeds the requested output.";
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
    fn locale_tables_are_complete_and_stable() {
        let mut seen = std::collections::HashSet::new();
        for (code, _, labels) in locales() {
            assert!(seen.insert(code));
            assert_eq!(labels.split('|').count(), EN.split('|').count(), "{code}");
            assert!(labels.split('|').all(|s| !s.trim().is_empty()));
            set(code);
            assert_eq!(native("Settings"), labels.split('|').nth(1).unwrap());
            assert!(!tr("Settings").is_empty());
            assert_eq!(tr("Caravan.exe"), "Caravan.exe");
        }
        assert_eq!(seen.len(), 31);
        set("unknown");
        assert_eq!(language(), "en");
    }
}
