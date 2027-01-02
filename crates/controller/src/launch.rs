//! A launch is explicit. Inspecting or saving a game never executes it.
//! The Vulkan loader receives configuration only through this child command.
use crate::{elevation::Elevation, loader, proxy};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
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
        if !image.symlink_metadata()?.is_file() {
            return Err(io::Error::other("Choose the game EXE itself."));
        }
        let path = crate::resolve_local_path(image);
        let bits = pe_bits(&path, false)?;
        Ok(Self { path, bits })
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

    /// Install or update the proxy. Return the new path of an older proxy
    /// that could only be recognised by name.
    pub fn install_dxgi_proxy(&self, folder: &Path) -> io::Result<Option<PathBuf>> {
        self.check_selection()?;
        crate::check_game(self.image())?;
        proxy::install(self, folder)
    }

    pub fn remove_dxgi_proxy(&self, folder: &Path) -> io::Result<proxy::ProxyRemoval> {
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
        loader::check(self)?;
        Ok(dir)
    }

    fn check_selection(&self) -> io::Result<()> {
        let current = Self::inspect(&self.path)?;
        if current.bits != self.bits || !crate::same_path(current.image(), self.image()) {
            return Err(io::Error::other("The game changed. Select its EXE again."));
        }
        Ok(())
    }

    /// Prepare a launch requested with Launch game or a saved game shortcut.
    pub fn command(&self, folder: &Path, mode: LaunchMode, request: u32) -> io::Result<Command> {
        self.check_selection()?;
        let game = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if mode.uses_vulkan()
            || mode.uses_dxgi_proxy()
            || mode.uses_dxgi_injection()
            || proxy::managed(self)?
        {
            crate::check_game(self.image())?;
        }
        check_standard_user()?;
        if game
            .join(format!("ButterCap.addon{}", self.bits))
            .try_exists()?
        {
            if mode != LaunchMode::Integrated
                || !crate::GameAddon::inspect(self.image(), &folder.join("addons"))?
                    .status()
                    .installed()
            {
                return Err(io::Error::other(
                    "A ButterCap add-on is present. Use DX / OpenGL with the matching add-on, or remove it first.",
                ));
            }
            crate::check_game(self.image())?;
        }
        // A proxy from another version still works and can be updated later.
        if mode.uses_dxgi_proxy() && !proxy::state(self, folder)?.installed() {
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

/// Launch and Attach must both run from a standard-user controller.
pub fn check_standard_user() -> io::Result<()> {
    check_rights(Elevation::current()?)
}

// The Vulkan loader ignores custom discovery paths for elevated launches.
// Never elevate a child or attempt to work around the loader restriction.
fn check_rights(own: Elevation) -> io::Result<()> {
    if own.chosen || own.elevated {
        return Err(io::Error::other("Run ButterCap as a standard user."));
    }
    Ok(())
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
        (0x014c, 0x10b) => {
            let flags = clr_flags(&mut file, offset.into(), field(6), field(20));
            Ok(if !dll && flags.is_some_and(any_cpu) {
                64
            } else {
                32
            })
        }
        (0x8664, 0x20b) => Ok(64),
        _ => Err(io::Error::other("Only x86 and x64 games are supported.")),
    }
}

// A .NET EXE built for any processor has a 32-bit header but runs as a 64-bit
// process, unless it requires or prefers 32-bit.
fn any_cpu(flags: u32) -> bool {
    const IL_ONLY: u32 = 0x1;
    const REQUIRED_32: u32 = 0x2;
    const PREFERRED_32: u32 = 0x2_0000;
    flags & (IL_ONLY | REQUIRED_32 | PREFERRED_32) == IL_ONLY
}

/// Return the .NET flags of a 32-bit image, or `None` for a native or
/// unreadable one. `pe` is the file offset of its PE signature.
fn clr_flags(file: &mut File, pe: u64, sections: u16, optional: u16) -> Option<u32> {
    // Entry 14 of the data directories, which start at byte 96.
    const CLR_ENTRY: usize = 96 + 14 * 8;
    const SECTION: usize = 40;
    let optional = usize::from(optional);
    let mut headers = vec![0; optional + usize::from(sections) * SECTION];
    file.seek(SeekFrom::Start(pe + 24)).ok()?;
    file.read_exact(&mut headers).ok()?;
    let (optional, sections) = headers.split_at(optional);
    let field = |bytes: &[u8], at: usize| {
        let value = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(value.try_into().unwrap()))
    };
    let entries = field(optional, 92)?;
    let address = field(optional, CLR_ENTRY).filter(|&address| entries > 14 && address != 0)?;
    let start = sections
        .as_chunks::<SECTION>()
        .0
        .iter()
        .find_map(|section| {
            let offset = address.checked_sub(field(section, 12)?)?;
            (offset < field(section, 16)?)
                .then_some(u64::from(field(section, 20)?) + u64::from(offset))
        })?;
    let mut flags = [0; 4];
    file.seek(SeekFrom::Start(start + 16)).ok()?;
    file.read_exact(&mut flags).ok()?;
    Some(u32::from_le_bytes(flags))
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
        if Elevation::current().unwrap().elevated {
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
    fn an_existing_proxy_keeps_the_protection_check_in_all_launch_modes() {
        let root = crate::test_dir("existing-proxy-protection");
        let game = root.join("Game.exe");
        fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
        fs::write(root.join("ButterCap.dxgi.proxy.json"), "{}").unwrap();
        fs::write(root.join("dxgi.dll"), b"fixture").unwrap();
        let image = GameImage::inspect(&game).unwrap();
        fs::create_dir(root.join("EasyAntiCheat")).unwrap();
        for mode in [
            LaunchMode::Integrated,
            LaunchMode::GodotLimit,
            LaunchMode::DxgiProxy,
        ] {
            let error = image.command(&root, mode, 60_000).unwrap_err();
            assert!(error.get_ref().unwrap().is::<crate::ProtectionWarning>());
        }
    }

    #[test]
    fn integrations_from_another_version_can_still_be_launched() {
        if Elevation::current().unwrap().elevated {
            return; // Every launch is refused, whatever is installed.
        }
        let root = crate::test_dir("outdated-launch");
        let (game, addons) = (root.join("game"), root.join("addons"));
        fs::create_dir(&game).unwrap();
        fs::create_dir(&addons).unwrap();
        let path = game.join("Game.exe");
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        fs::write(game.join("ReShade.ini"), "").unwrap();
        let image = GameImage::inspect(&path).unwrap();
        let arch = if image.bits() == 64 { "x64" } else { "x86" };
        let proxy = root.join("graphics").join(arch);
        fs::create_dir_all(&proxy).unwrap();
        let windows = PathBuf::from(env::var_os("SystemRoot").unwrap());
        let library = fs::read(windows.join(r"System32\version.dll")).unwrap();
        let addon = || crate::GameAddon::inspect(&path, &addons).unwrap();
        let package = |version: &str| {
            let proxy = proxy.join("ButterCapDxgiProxy.dll");
            fs::write(proxy, [&library, version.as_bytes()].concat()).unwrap();
            fs::write(addons.join(addon().file_name()), version).unwrap();
        };
        let launches = |mode| image.command(&root, mode, 60_000).is_ok();

        package("old");
        assert!(!launches(LaunchMode::DxgiProxy) && launches(LaunchMode::Integrated));
        image.install_dxgi_proxy(&root).unwrap();
        assert!(launches(LaunchMode::DxgiProxy));
        package("new");
        assert!(launches(LaunchMode::DxgiProxy));
        fs::remove_file(game.join("dxgi.dll")).unwrap();
        assert!(!launches(LaunchMode::DxgiProxy));

        addon().install().unwrap();
        package("newer");
        assert!(launches(LaunchMode::Integrated));
        for mode in [LaunchMode::DxgiInjection, LaunchMode::GodotLimit] {
            assert!(!launches(mode), "one limiter per game");
        }
        fs::write(addon().destination(), "another mod").unwrap();
        assert!(!launches(LaunchMode::Integrated));
    }

    #[test]
    fn elevation_blocks_launch_even_without_an_explicit_prompt() {
        let own = |elevated, chosen| Elevation { elevated, chosen };
        check_rights(own(false, false)).unwrap();
        for chosen in [true, false] {
            let error = check_rights(own(true, chosen)).unwrap_err();
            assert!(error.to_string().contains("standard user"));
        }
    }

    #[test]
    fn a_dotnet_exe_for_any_processor_counts_as_64_bit() {
        // DOS header, PE signature, file header, a full optional header with
        // its CLR entry, one section and the CLR header inside it.
        let image = |address: u32, flags: u32| {
            let mut pe = vec![0u8; 0x400];
            let mut put = |at: usize, value: &[u8]| pe[at..at + value.len()].copy_from_slice(value);
            put(0, b"MZ");
            put(60, &64u32.to_le_bytes());
            put(64, b"PE\0\0");
            put(68, &0x014cu16.to_le_bytes());
            put(70, &1u16.to_le_bytes());
            put(84, &224u16.to_le_bytes());
            put(86, &0x0102u16.to_le_bytes());
            let optional = 88;
            put(optional, &0x010bu16.to_le_bytes());
            put(optional + 92, &16u32.to_le_bytes());
            put(optional + 208, &address.to_le_bytes());
            let section = optional + 224;
            put(section + 12, &0x2000u32.to_le_bytes());
            put(section + 16, &0x200u32.to_le_bytes());
            put(section + 20, &0x200u32.to_le_bytes());
            put(0x200 + 8 + 16, &flags.to_le_bytes());
            pe
        };
        let folder = crate::test_dir("dotnet");
        let path = folder.join("game.exe");
        for (address, flags, bits) in [
            (0x2008, 0x1, 64),      // Any CPU
            (0x2008, 0x9, 64),      // Any CPU, signed
            (0x2008, 0x3, 32),      // x86
            (0x2008, 0x2_0003, 32), // Any CPU, 32-bit preferred
            (0x2008, 0x0, 32),      // C++/CLI with native code
            (0, 0x1, 32),           // Not a .NET file
            (0x9000, 0x1, 32),      // Outside every section
            (0x21f8, 0x1, 32),      // Cut off at the end of the file
        ] {
            let mut pe = image(address, flags);
            pe.truncate(0x400);
            fs::write(&path, pe).unwrap();
            let found = GameImage::inspect(&path).unwrap().bits();
            assert_eq!(found, bits, "{address:#x} {flags:#x}");
        }
        // The rule is about processes. A DLL keeps its own architecture.
        let mut dll = image(0x2008, 1);
        dll[86..88].copy_from_slice(&0x2102u16.to_le_bytes());
        fs::write(&path, dll).unwrap();
        assert_eq!(pe_bits(&path, true).unwrap(), 32);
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
