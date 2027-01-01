//! Appearance shared by the controller, the standalone demo and their native windows.
//! Color values are 0xRRGGBB, independent of the rendering API.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

mod alert;
pub use alert::alert;

pub const ORBIT_THEME_MESSAGE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 0x156;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(usize)]
pub enum Theme {
    #[default]
    ButterYellow = 1,
    Light = 2,
    Dark = 3,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::ButterYellow, Self::Light, Self::Dark];
    const FILE: &str = "ButterCap.theme";

    pub fn name(self) -> &'static str {
        match self {
            Self::ButterYellow => "Butter Yellow",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    // A single, app-wide value beside the EXE. Loading or changing appearance
    // never rewrites the profile book, including books from older releases.
    pub fn load(folder: &Path) -> Self {
        let mut name = String::new();
        if let Ok(file) = File::open(folder.join(Self::FILE))
            && file.take(64).read_to_string(&mut name).is_ok()
            && name.len() < 64
            && let Some(theme) = Self::ALL.into_iter().find(|t| t.name() == name.trim())
        {
            return theme;
        }
        Self::default()
    }

    pub fn save(self, folder: &Path) -> io::Result<()> {
        let tmp = folder.join(format!("{}.{}.tmp", Self::FILE, std::process::id()));
        let mut file = File::create_new(&tmp)?;
        let result = writeln!(file, "{}", self.name());
        drop(file);
        let result = result.and_then(|()| fs::rename(&tmp, folder.join(Self::FILE)));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn from_code(code: usize) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| *theme as usize == code)
    }

    pub const fn colors(self) -> Colors {
        match self {
            Self::ButterYellow => BUTTER,
            Self::Light => LIGHT,
            Self::Dark => DARK,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub canvas: u32,
    pub bar: u32,
    pub surface: u32,
    pub input: u32,
    pub well: u32,
    pub hover: u32,
    pub edge: u32,
    pub outline: u32,
    pub text: u32,
    pub secondary: u32,
    pub disabled: u32,
    pub sun: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub selected: u32,
    pub on_selected: u32,
    pub strong: u32,
    pub on_strong: u32,
    pub trace: u32,
    pub target: u32,
    pub positive: u32,
    pub warning: u32,
}

const BUTTER: Colors = Colors {
    canvas: 0xfdefb1,
    bar: 0xfdefb1,
    surface: 0xfff8dc,
    input: 0xfffdf3,
    well: 0xf6ebbb,
    hover: 0xf2db80,
    edge: 0xc6b775,
    outline: 0x38341f,
    text: 0x171610,
    secondary: 0x514b32,
    disabled: 0x6c6344,
    sun: 0xffc523,
    accent: 0x171610,
    on_accent: 0xffcf37,
    selected: 0x171610,
    on_selected: 0xffcf37,
    strong: 0x171610,
    on_strong: 0xfff8dc,
    trace: 0x755000,
    target: 0xffcf37,
    positive: 0x171610,
    warning: 0x9a301d,
};

const LIGHT: Colors = Colors {
    canvas: 0xffffff,
    bar: 0xf1f3f5,
    surface: 0xffffff,
    input: 0xfafbfc,
    well: 0xf1f3f5,
    hover: 0xe3e6e9,
    edge: 0xc3c7cc,
    outline: 0x656b73,
    text: 0x151618,
    secondary: 0x484e54,
    disabled: 0x686e74,
    sun: 0xffcd32,
    accent: 0xffcd32,
    on_accent: 0x151618,
    selected: 0xffcd32,
    on_selected: 0x151618,
    strong: 0x151618,
    on_strong: 0xffffff,
    trace: 0x835800,
    target: 0xa16a00,
    positive: 0x945d00,
    warning: 0xa23420,
};

const DARK: Colors = Colors {
    canvas: 0x191a1d,
    bar: 0x0d0e10,
    surface: 0x222326,
    input: 0x141518,
    well: 0x2d2e32,
    hover: 0x393a3e,
    edge: 0x53555a,
    outline: 0xd1d2d4,
    text: 0xf5f5f2,
    secondary: 0xc4c5c9,
    disabled: 0x949599,
    sun: 0xffcd32,
    accent: 0xffcd32,
    on_accent: 0x151618,
    selected: 0xffcd32,
    on_selected: 0x151618,
    strong: 0xf5f5f2,
    on_strong: 0x191a1d,
    trace: 0xffd64f,
    target: 0xffcd32,
    positive: 0xffcd32,
    warning: 0xffab94,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_names_and_window_messages_agree() {
        for theme in Theme::ALL {
            assert_eq!(Theme::from_code(theme as usize), Some(theme));
            assert_ne!(theme.colors().canvas, theme.colors().text);
        }
        assert_eq!(Theme::from_code(0), None);
        assert_eq!(Theme::from_code(usize::MAX), None);
    }
}
