//! Read the NVIDIA driver preference for an explicitly selected executable.
//! This is a configuration hint, never a measurement of generated frames.
//! NVAPI DRS definitions and interface IDs:
//! https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L22404-L22592
//! https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h
//! Community-maintained DWORD IDs and API flags (not a public driver contract):
//! https://github.com/Orbmu2k/nvidiaProfileInspector/blob/master/nvidiaProfileInspector/CustomSettingNames.xml#L1108-L1164

use buttercap_ipc::FrameSource;
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, Prefix},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::w,
};

const ENABLE: u32 = 0xb0d3_84c0;
const ALLOWED_APIS: u32 = 0xb0cc_0875;
const DX12: u32 = 1;
const DX11: u32 = 2;
const VULKAN: u32 = 4;
const ALL: u32 = DX12 | DX11 | VULKAN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    Off,
    On(u32),
}

impl Preference {
    pub fn allows(self, source: FrameSource) -> bool {
        use FrameSource::*;
        match source {
            Direct3D11 | Direct3D11Dll => self.allows_api(11),
            Direct3D12 | Direct3D12Dll | GodotD3D12 => self.allows_api(12),
            Vulkan | VulkanLayer => self.allows_api(14),
            // Generic DXGI includes D3D10. Never infer D3D11/12 from DXGI alone.
            _ => false,
        }
    }

    pub fn allows_api(self, api: u32) -> bool {
        let Self::On(mask) = self else { return false };
        let flag = match api {
            11 => DX11,
            12 => DX12,
            14 => VULKAN,
            _ => return false,
        };
        mask & !ALL == 0 && mask & flag != 0
    }
}

const TEXT_SIZE: usize = 2048;
const EXECUTABLE_NOT_FOUND: i32 = -166;
const SETTING_NOT_FOUND: i32 = -160;

type Text = [u16; TEXT_SIZE];
type Handle = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type Status = unsafe extern "C" fn() -> i32;
type Create = unsafe extern "C" fn(*mut Handle) -> i32;
type SessionCall = unsafe extern "C" fn(Handle) -> i32;
type Find = unsafe extern "C" fn(Handle, *const u16, *mut Handle, *mut Application) -> i32;
type Global = unsafe extern "C" fn(Handle, *mut Handle) -> i32;
type Get = unsafe extern "C" fn(Handle, Handle, u32, *mut Setting) -> i32;

// NVDRS_APPLICATION_V4. Only the returned profile handle is needed.
#[repr(C)]
struct Application {
    version: u32,
    predefined: u32,
    names: [Text; 4],
    flags: u32,
    command_line: Text,
}

// NVDRS_SETTING_V1 is packed to four-byte alignment. Its two value unions
// are sized for NVDRS_BINARY_SETTING (length followed by 4096 bytes).
#[repr(C)]
struct Setting {
    version: u32,
    name: Text,
    id: u32,
    kind: u32,
    location: u32,
    predefined: u32,
    predefined_valid: u32,
    default_value: [u32; 1025],
    current_value: [u32; 1025],
}

const _: () = {
    assert!(size_of::<Application>() == 20492);
    assert!(size_of::<Setting>() == 12320);
    assert!(std::mem::offset_of!(Setting, current_value) == 8220);
};

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: The matching LoadLibraryExW succeeded and the session is closed.
        unsafe { FreeLibrary(self.0) };
    }
}

struct Api {
    initialize: Status,
    unload: Status,
    create: Create,
    destroy: SessionCall,
    load: SessionCall,
    find: Find,
    global: Global,
    get: Get,
    _library: Library,
}

impl Api {
    fn open() -> Option<Self> {
        // SAFETY: Restrict the DLL and dependency search to Windows System32.
        // Each interface ID is paired with its NVAPI prototype. No function
        // pointer outlives the library held by this object.
        unsafe {
            let module =
                LoadLibraryExW(w!("nvapi64.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return None;
            }
            let library = Library(module);
            let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(
                GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast())?,
            );
            macro_rules! entry {
                ($id:literal, $ty:ty) => {{
                    let address = query($id);
                    if address.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*const c_void, $ty>(address)
                }};
            }
            Some(Self {
                initialize: entry!(0x0150_e828, Status),
                unload: entry!(0xd22b_dd7e, Status),
                create: entry!(0x0694_d52e, Create),
                destroy: entry!(0xdad9_cff8, SessionCall),
                load: entry!(0x375d_bd6b, SessionCall),
                find: entry!(0xeee5_66b2, Find),
                global: entry!(0x617b_ff9f, Global),
                get: entry!(0x73bf_8338, Get),
                _library: library,
            })
        }
    }

    fn read(&self, path: &Text) -> Option<Preference> {
        // SAFETY: All calls are synchronous on one thread. Balance each
        // successful initialization and release the session even on errors.
        unsafe {
            if (self.initialize)() != 0 {
                return None;
            }
            let mut session = null_mut();
            let result = if (self.create)(&mut session) == 0 && !session.is_null() {
                let value = self.lookup(session, path);
                (self.destroy)(session);
                value
            } else {
                None
            };
            (self.unload)();
            result
        }
    }

    unsafe fn lookup(&self, session: Handle, path: &Text) -> Option<Preference> {
        // SAFETY: The caller owns a live session throughout. All output types
        // contain only integers, and each version embeds its exact byte size.
        unsafe {
            if (self.load)(session) != 0 {
                return None;
            }
            let mut profile = null_mut();
            let mut app: Application = std::mem::zeroed();
            app.version = (4 << 16) | size_of::<Application>() as u32;
            match (self.find)(session, path.as_ptr(), &mut profile, &mut app) {
                0 => {}
                // Use the active global profile only when the full path has
                // no association. Ambiguous names and other errors stay unknown.
                EXECUTABLE_NOT_FOUND if (self.global)(session, &mut profile) == 0 => {}
                _ => return None,
            }
            if profile.is_null() {
                return None;
            }
            decode(|id| {
                let mut value: Setting = std::mem::zeroed();
                value.version = (1 << 16) | size_of::<Setting>() as u32;
                let status = (self.get)(session, profile, id, &mut value);
                value.read(id, status)
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Dword(u32),
    Absent,
    Unreadable,
}

impl Setting {
    fn read(&self, requested: u32, status: i32) -> Value {
        match status {
            0 if self.id == requested && self.kind == 0 => Value::Dword(self.current_value[0]),
            SETTING_NOT_FOUND => Value::Absent,
            _ => Value::Unreadable,
        }
    }
}

// Differentiate a genuinely absent API mask (all allowed) from a failed
// read. Neither a missing enable flag nor an unfamiliar value implies 2x.
fn decode(mut get: impl FnMut(u32) -> Value) -> Option<Preference> {
    use Value::*;
    match get(ENABLE) {
        Dword(0) => Some(Preference::Off),
        Dword(1) => match get(ALLOWED_APIS) {
            Absent => Some(Preference::On(ALL)),
            Dword(0) => Some(Preference::Off),
            Dword(mask) if mask & !ALL == 0 => Some(Preference::On(mask)),
            _ => None,
        },
        _ => None,
    }
}

fn image_name(image: &Path) -> Option<Text> {
    if !image.is_absolute()
        || !matches!(image.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || image
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || !image.extension()?.eq_ignore_ascii_case("exe")
    {
        return None;
    }
    let mut units = [0; TEXT_SIZE];
    for (i, unit) in image.as_os_str().encode_wide().enumerate() {
        if unit == 0 || i >= TEXT_SIZE - 1 {
            return None;
        }
        units[i] = unit;
    }
    Some(units)
}

/// Read on a worker thread. DRS loads the driver's settings database.
/// Never call on a frame path or use a missing result as an active override.
pub fn preference(image: &Path) -> Option<Preference> {
    let path = image_name(image)?;
    Api::open()?.read(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_motion_driver_mask_requires_a_known_api() {
        use FrameSource::*;
        let all = Preference::On(ALL);
        for source in [
            Direct3D11,
            Direct3D11Dll,
            Direct3D12,
            Direct3D12Dll,
            GodotD3D12,
            Vulkan,
            VulkanLayer,
        ] {
            assert!(all.allows(source));
            assert!(!Preference::Off.allows(source));
        }
        for source in [
            Sdk,
            Direct3D9,
            Direct3D10Dll,
            OpenGL,
            DxgiProxy,
            DxgiInjection,
            DirectDrawInjection,
        ] {
            assert!(!all.allows(source));
        }
        assert!(Preference::On(1).allows_api(12));
        assert!(!Preference::On(1).allows_api(11));
        assert!(Preference::On(2).allows_api(11));
        assert!(!Preference::On(2).allows_api(12));
        assert!(Preference::On(4).allows_api(14));
        assert!(!all.allows_api(10));
    }

    #[test]
    fn driver_response_must_be_the_requested_current_dword() {
        // SAFETY: The FFI record consists entirely of integer fields.
        let mut setting: Setting = unsafe { std::mem::zeroed() };
        setting.id = ENABLE;
        setting.current_value[0] = 1;
        assert_eq!(setting.read(ENABLE, 0), Value::Dword(1));
        assert_eq!(setting.read(ALLOWED_APIS, 0), Value::Unreadable);
        assert_eq!(setting.read(ENABLE, SETTING_NOT_FOUND), Value::Absent);
        assert_eq!(setting.read(ENABLE, -1), Value::Unreadable);
        setting.kind = 1;
        assert_eq!(setting.read(ENABLE, 0), Value::Unreadable);
    }

    #[test]
    fn malformed_or_failed_queries_never_enable_generation() {
        use Value::*;
        let configured = |enabled, apis| decode(|id| if id == ENABLE { enabled } else { apis });
        assert_eq!(configured(Dword(1), Absent), Some(Preference::On(7)));
        assert_eq!(configured(Dword(1), Dword(5)), Some(Preference::On(5)));
        assert_eq!(configured(Dword(1), Dword(0)), Some(Preference::Off));
        assert_eq!(configured(Dword(0), Unreadable), Some(Preference::Off));
        assert_eq!(configured(Absent, Dword(7)), None);
        assert_eq!(configured(Dword(2), Absent), None);
        assert_eq!(configured(Dword(1), Unreadable), None);
        assert_eq!(configured(Dword(1), Dword(8)), None);
    }

    #[test]
    fn full_path_only_without_truncation_or_embedded_nul() {
        assert!(image_name(Path::new(r"F:\Games\我\Race.EXE")).is_some());
        for path in [
            r"Race.exe",
            r"F:\Game\..\Race.exe",
            r"F:\Race.dll",
            "F:\\foo\0bar.exe",
        ] {
            assert!(image_name(Path::new(path)).is_none());
        }
        let long = format!("F:\\{}.exe", "X".repeat(TEXT_SIZE));
        assert!(image_name(Path::new(&long)).is_none());
    }
}
