//! A launch is explicit. Inspecting or saving a game never executes it.
//! The Vulkan loader receives configuration only through this child command.
use crate::proxy;
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub const LAYER_NAME: &str = "VK_LAYER_BUTTERCAP_frame_pacing";
pub const LAYER_DLL: &str = "ButterCapVulkan.dll";
pub const LAYER_MANIFEST: &str = "ButterCapVulkan.json";
pub const LAYER_JSON: &str = r#"{
    "file_format_version": "1.2.0",
    "layer": {
        "name": "VK_LAYER_BUTTERCAP_frame_pacing",
        "type": "GLOBAL",
        "library_path": ".\\ButterCapVulkan.dll",
        "api_version": "1.4.0",
        "implementation_version": "1",
        "description": "ButterCap frame pacing for the selected launch"
    }
}
"#;

/// A closed list of documented engine arguments. No shell, user-supplied
/// argument string, script or arbitrary console command is accepted.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaunchMode {
    #[default]
    Vulkan,
    UnityVulkan,
    UnrealVulkan,
    GodotVulkan,
    /// The host already loads its own ButterCap integration. No Vulkan
    /// layer, command line or library search path is supplied to the game.
    Integrated,
    /// A managed `dxgi.dll` installed beside the selected executable. The
    /// proxy observes DXGI Present in that process on its next launch.
    DxgiProxy,
    /// Load the ButterCap runtime graphics hook into the explicitly launched process.
    DxgiInjection,
    GodotLimit,
    UnrealLimit,
}

impl LaunchMode {
    pub fn live(self) -> bool {
        !matches!(self, Self::GodotLimit | Self::UnrealLimit)
    }
    pub fn uses_vulkan(self) -> bool {
        matches!(
            self,
            Self::Vulkan | Self::UnityVulkan | Self::UnrealVulkan | Self::GodotVulkan
        )
    }
    pub fn uses_dxgi_proxy(self) -> bool {
        matches!(self, Self::DxgiProxy)
    }
    pub fn uses_dxgi_injection(self) -> bool {
        matches!(self, Self::DxgiInjection)
    }
    pub fn arguments(self, request: u32) -> io::Result<Vec<String>> {
        if request != 0 && !(crate::MIN..=crate::MAX).contains(&request) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let rate = crate::format_rate(request);
        Ok(match self {
            Self::Vulkan | Self::Integrated | Self::DxgiProxy | Self::DxgiInjection => vec![],
            Self::UnityVulkan => vec!["-force-vulkan".into()],
            Self::UnrealVulkan => vec!["-vulkan".into()],
            Self::GodotVulkan => vec!["--rendering-driver".into(), "vulkan".into()],
            Self::GodotLimit | Self::UnrealLimit if request == 0 => vec![],
            Self::GodotLimit if !request.is_multiple_of(1000) => {
                return Err(io::Error::other(
                    "Godot’s launch option needs a whole FPS value.",
                ));
            }
            Self::GodotLimit => vec!["--max-fps".into(), rate],
            Self::UnrealLimit => vec![format!("-ExecCmds=\"t.MaxFPS {rate}\"")],
        })
    }
}

// Each directory has one manifest. No registry keys or system layer settings.
pub fn layer_dir(folder: &Path, bits: u8) -> PathBuf {
    folder
        .join("vulkan")
        .join(if bits == 64 { "x64" } else { "x86" })
}

#[derive(Clone, Debug)]
pub struct GameImage {
    pub(crate) path: PathBuf,
    pub(crate) bits: u8,
}

impl GameImage {
    pub fn inspect(image: &Path) -> io::Result<Self> {
        let local = matches!(image.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_)));
        if !image.is_absolute()
            || !local
            || !image
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            || image
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a local Windows game EXE.",
            ));
        }
        let bits = pe_bits(image, false)?;
        Ok(Self {
            path: image.to_owned(),
            bits,
        })
    }
    pub fn image(&self) -> &Path {
        &self.path
    }
    pub fn bits(&self) -> u8 {
        self.bits
    }
    pub fn is_running(&self) -> io::Result<bool> {
        proxy::process_running(self)
    }

    pub fn dxgi_proxy_state(&self, folder: &Path) -> io::Result<proxy::DxgiProxyState> {
        proxy::state(self, folder)
    }

    pub fn install_dxgi_proxy(&self, folder: &Path) -> io::Result<()> {
        crate::check_game(self.image())?;
        proxy::install(self, folder)
    }

    pub fn remove_dxgi_proxy(&self, folder: &Path) -> io::Result<()> {
        proxy::remove(self, folder)
    }

    pub fn inject_dxgi(&self, pid: u32, folder: &Path) -> io::Result<()> {
        crate::inject::inject(self, pid, folder)
    }

    pub fn check_layer(&self, folder: &Path) -> io::Result<PathBuf> {
        let dir = layer_dir(folder, self.bits);
        let manifest = dir.join(LAYER_MANIFEST);
        let dll = dir.join(LAYER_DLL);
        if !dir.is_absolute() || dir.as_os_str().as_encoded_bytes().contains(&b';') {
            return Err(io::Error::other(
                "Put ButterCap in a folder without semicolons.",
            ));
        }
        // Only use the supplied manifest and library of the right architecture.
        // Manifest contents are fixed and never read from a game or profile.
        if !manifest
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == LAYER_JSON.len() as u64)
            || !fs::read(&manifest).is_ok_and(|bytes| bytes == LAYER_JSON.as_bytes())
            || !dll.symlink_metadata().is_ok_and(|m| m.is_file())
            || pe_bits(&dll, true).ok() != Some(self.bits)
        {
            return Err(io::Error::other(
                "Extract the complete ZIP. The matching Vulkan layer is missing or invalid.",
            ));
        }
        Ok(dir)
    }

    /// Prepare a launch requested with Launch game or a saved game shortcut.
    pub fn command(&self, folder: &Path, mode: LaunchMode, request: u32) -> io::Result<Command> {
        if Self::inspect(&self.path)?.bits != self.bits {
            return Err(io::Error::other("The game changed. Select its EXE again."));
        }
        if elevated()? {
            return Err(io::Error::other(
                "Run ButterCap as a standard user to launch a game.",
            ));
        }
        let game = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if mode.uses_vulkan() || mode.uses_dxgi_proxy() || mode.uses_dxgi_injection() {
            crate::check_game(self.image())?;
        }
        if game
            .join(format!("ButterCap.addon{}", self.bits))
            .try_exists()?
        {
            if mode != LaunchMode::Integrated
                || crate::GameAddon::inspect(self.image(), &folder.join("addons"))?.status()
                    != crate::AddonStatus::Installed
            {
                return Err(io::Error::other(
                    "A ButterCap add-on is present. Use DX / OpenGL with the matching add-on, or remove it first.",
                ));
            }
            crate::check_game(self.image())?;
        }
        if mode.uses_dxgi_proxy() && !proxy::is_installed(self, folder)? {
            return Err(io::Error::other(
                "Install the managed DXGI proxy before launching this mode.",
            ));
        }
        let mut command = Command::new(&self.path);
        command.current_dir(game);
        let arguments = mode.arguments(request)?;
        if mode == LaunchMode::UnrealLimit && request != 0 {
            use std::os::windows::process::CommandExt;
            // Unreal reads the Windows command line directly. Quote the
            // value only. The sole variable is a validated decimal number.
            command.raw_arg(&arguments[0]);
        } else {
            command.args(arguments);
        }
        if !mode.uses_vulkan() {
            return Ok(command);
        }
        let layer = self.check_layer(folder)?;
        command.env("BUTTERCAP_VK_IMAGE", &self.path);
        // An existing VK_LAYER_PATH takes precedence over VK_ADD_LAYER_PATH.
        // Preserve developer settings and any other requested layers.
        let key = if env::var_os("VK_LAYER_PATH").is_some() {
            "VK_LAYER_PATH"
        } else {
            "VK_ADD_LAYER_PATH"
        };
        command.env(key, prepend(layer.into_os_string(), ";", env::var_os(key)));
        command.env(
            "VK_LOADER_LAYERS_ENABLE",
            prepend(
                LAYER_NAME.into(),
                ",",
                env::var_os("VK_LOADER_LAYERS_ENABLE"),
            ),
        );
        Ok(command)
    }
}

fn prepend(mut first: OsString, separator: &str, previous: Option<OsString>) -> OsString {
    if let Some(value) = previous.filter(|s| !s.is_empty()) {
        first.push(separator);
        first.push(value);
    }
    first
}

// The Vulkan loader ignores custom discovery paths for elevated launches.
// Never elevate a child or attempt to work around the loader restriction.
fn elevated() -> io::Result<bool> {
    let mut token = std::ptr::null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut written = 0;
    // SAFETY: A query-only token for this process, with a bounded output.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            std::ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut written,
        );
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(elevation.TokenIsElevated != 0)
        };
        CloseHandle(token);
        result
    }
}

// Read only DOS and PE metadata. Never load a selected executable as a DLL.
pub(crate) fn pe_bits(path: &Path, dll: bool) -> io::Result<u8> {
    let mut file = File::open(path)?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if &dos[..2] != b"MZ" || offset < 64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut header = [0u8; 26];
    file.read_exact(&mut header)?;
    let field = |i| u16::from_le_bytes([header[i], header[i + 1]]);
    let expected = if dll { 0x2002 } else { 0x2 };
    if &header[..4] != b"PE\0\0" || field(22) & 0x2002 != expected || field(20) < 2 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match (field(4), field(24)) {
        (0x014c, 0x10b) => Ok(32),
        (0x8664, 0x20b) => Ok(64),
        _ => Err(io::Error::other("Only x86 and x64 games are supported.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn child_environment_preserves_existing_settings() {
        assert_eq!(
            prepend("new".into(), ";", Some("old;tail".into())),
            "new;old;tail"
        );
        assert_eq!(
            prepend(LAYER_NAME.into(), ",", Some("VK_LAYER_other".into())),
            "VK_LAYER_BUTTERCAP_frame_pacing,VK_LAYER_other"
        );
        assert_eq!(prepend("new".into(), ";", Some("".into())), "new");
        let parsed: serde_json::Value = serde_json::from_str(LAYER_JSON).unwrap();
        assert_eq!(parsed["layer"]["name"], LAYER_NAME);
        assert_eq!(parsed["layer"]["library_path"], format!(".\\{LAYER_DLL}"));
    }
    #[test]
    fn inspection_and_invalid_package_have_no_launch_or_game_side_effects() {
        let root = crate::test_dir("no-launch");
        let game = root.join("game");
        fs::create_dir(&game).unwrap();
        let path = game.join("My Game.exe");
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let image = GameImage::inspect(&path).unwrap();
        let dir = layer_dir(&root, image.bits());
        assert!(image.check_layer(&root).is_err());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LAYER_MANIFEST), LAYER_JSON).unwrap();
        fs::copy(&path, dir.join(LAYER_DLL)).unwrap();
        assert!(image.check_layer(&root).is_err());
        fs::write(dir.join(LAYER_MANIFEST), b"{}").unwrap();
        assert!(image.command(&root, LaunchMode::Vulkan, 0).is_err());
        let command = image.command(&root, LaunchMode::Integrated, 60_000);
        // Hosted Windows runners can be elevated. The controller must still
        // refuse game launches in that environment.
        if elevated().unwrap() {
            assert!(command.unwrap_err().to_string().contains("standard user"));
        } else {
            let command = command.unwrap();
            assert_eq!(command.get_program(), path);
            assert_eq!(command.get_args().count(), 0);
            assert_eq!(command.get_envs().count(), 0);
        }
        assert_eq!(fs::read_dir(game).unwrap().count(), 1);
    }

    #[test]
    fn startup_requests_are_numeric_and_never_confused_with_live_modes() {
        use LaunchMode::*;
        assert_eq!(UnityVulkan.arguments(0).unwrap(), ["-force-vulkan"]);
        assert_eq!(UnrealVulkan.arguments(117000).unwrap(), ["-vulkan"]);
        assert_eq!(
            GodotVulkan.arguments(0).unwrap(),
            ["--rendering-driver", "vulkan"]
        );
        assert!(Vulkan.arguments(120000).unwrap().is_empty());
        assert!(Vulkan.live() && !UnrealLimit.live() && !GodotLimit.live());
        assert!(Integrated.live() && !Integrated.uses_vulkan());
        assert!(DxgiProxy.live() && DxgiProxy.uses_dxgi_proxy());
        assert!(DxgiInjection.live() && DxgiInjection.uses_dxgi_injection());
        assert!(Integrated.arguments(59940).unwrap().is_empty());
        assert!(DxgiProxy.arguments(59940).unwrap().is_empty());
        assert!(DxgiInjection.arguments(59940).unwrap().is_empty());
        assert!(Integrated.arguments(u32::MAX).is_err());
        assert_eq!(GodotLimit.arguments(117000).unwrap(), ["--max-fps", "117"]);
        assert!(GodotLimit.arguments(59940).is_err());
        assert_eq!(
            UnrealLimit.arguments(59940).unwrap(),
            ["-ExecCmds=\"t.MaxFPS 59.94\""]
        );
        for mode in [UnrealLimit, GodotLimit] {
            assert!(mode.arguments(0).unwrap().is_empty());
            assert!(mode.arguments(u32::MAX).is_err());
        }
    }
}
