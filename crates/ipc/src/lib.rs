//! Local frame reports and rate requests for ButterCap.
//!
//! The renderer only interacts with the bounded queue and the latest command.
//! Each process does its pipe I/O on dedicated, cancellable worker threads.

mod history;
pub use history::{FrameSnapshot, GenerationMode, Interval, Reading, Session};

#[cfg(any(windows, test))]
mod protocol;
#[cfg(any(windows, test))]
mod queue;

#[cfg(windows)]
mod client;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use client::{Client, RuntimeReporter};
#[cfg(windows)]
pub use host::{Host, RuntimeConnection};

/// Progress before a renderer starts reporting frames. These values are part
/// of the wire format and carry no information about the requested rate.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeStatus {
    Starting = 1,
    WaitingForFrames = 2,
    NoRenderer = 3,
    AddonDeclined = 4,
    NonBlocking = 5,
    LimiterUnavailable = 6,
    DxgiUnavailable = 7,
    DxgiSurfaceUnavailable = 8,
    DxgiIncompatible = 9,
}

/// Renderer identity and the latest read-only driver observation. A known
/// renderer can still have no multiplier (zero) or an explicit 1x report.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DriverStatus {
    pub api: u32,
    pub multiplier: u32,
    pub dynamic: bool,
    pub low_latency: bool,
    pub game_sleep: bool,
}

/// Convert an output target to the base render-loop budget. Round to the
/// nearest milli-FPS and keep nonzero requests within the timer's range.
/// Zero or an unsupported multiplier means that no scaling is known.
pub fn base_rate(request: u32, multiplier: u32) -> u32 {
    if request == 0 || !(2..=8).contains(&multiplier) {
        request
    } else {
        ((request.saturating_add(multiplier / 2)) / multiplier).max(10_000)
    }
}

/// The original add-on IDs remain distinct from the native presentation DLLs.
#[repr(u32)]
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum FrameSource {
    #[default]
    Sdk = 0,
    Direct3D9 = 9,
    Direct3D10 = 10,
    Direct3D11 = 11,
    Direct3D12 = 12,
    OpenGL = 13,
    Vulkan = 14,
    VulkanLayer = 15,
    Direct3D9Dll = 19,
    Direct3D10Dll = 20,
    Direct3D11Dll = 21,
    Direct3D12Dll = 22,
    OpenGlDll = 23,
    GodotD3D12 = 24,
    GodotOpenGl = 25,
    /// A managed launch-time `dxgi.dll` proxy.
    DxgiProxy = 26,
    /// A ButterCap hook DLL loaded into an explicitly selected process.
    DxgiInjection = 27,
    /// A ButterCap hook DLL pacing an explicitly selected Direct3D 8 process.
    D3d8Injection = 28,
    /// A ButterCap hook DLL pacing an explicitly selected Direct3D 9 process.
    D3d9Injection = 29,
    /// A ButterCap hook DLL pacing an explicitly selected desktop OpenGL process.
    OpenGlInjection = 30,
    DirectDrawInjection = 31,
}

impl FrameSource {
    pub fn graphics_api(self) -> Option<u32> {
        match self {
            Self::Direct3D9Dll => Some(9),
            Self::Direct3D10Dll => Some(10),
            Self::Direct3D11Dll => Some(11),
            Self::Direct3D12Dll => Some(12),
            Self::OpenGlDll => Some(13),
            _ => None,
        }
    }

    pub fn graphics_dll(api: u32) -> Option<Self> {
        match api {
            9 => Some(Self::Direct3D9Dll),
            10 => Some(Self::Direct3D10Dll),
            11 => Some(Self::Direct3D11Dll),
            12 => Some(Self::Direct3D12Dll),
            13 => Some(Self::OpenGlDll),
            _ => None,
        }
    }

    /// These hooks sit below DLSS, FSR 3, XeSS and Smooth Motion, so each
    /// generated frame passes through them and takes its own wait. Only AMD
    /// Fluid Motion Frames and external tools add frames after them. The SDK,
    /// Godot and the cooperative DLLs are called once per real frame instead.
    pub fn counts_generated_frames(self) -> bool {
        matches!(
            self,
            Self::DxgiProxy | Self::DxgiInjection | Self::VulkanLayer
        )
    }
}

impl std::fmt::Display for FrameSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sdk => f.write_str("SDK"),
            Self::OpenGL | Self::OpenGlDll | Self::GodotOpenGl => f.write_str("OpenGL"),
            Self::GodotD3D12 => f.write_str("Direct3D 12"),
            Self::DxgiProxy => f.write_str("DXGI proxy"),
            Self::DxgiInjection => f.write_str("DXGI injection"),
            Self::D3d8Injection => f.write_str("Direct3D 8 injection"),
            Self::D3d9Injection => f.write_str("Direct3D 9 injection"),
            Self::OpenGlInjection => f.write_str("OpenGL injection"),
            Self::DirectDrawInjection => f.write_str("DirectDraw"),
            Self::Vulkan | Self::VulkanLayer => f.write_str("Vulkan"),
            api => write!(f, "Direct3D {}", api.graphics_api().unwrap_or(*api as u32)),
        }
    }
}

/// Compare the same executable names the host uses for per-application limits,
/// including mixed separators and Windows extended drive paths.
#[cfg(windows)]
pub fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let (left, right) = (
        a.as_os_str().as_encoded_bytes(),
        b.as_os_str().as_encoded_bytes(),
    );
    if left.eq_ignore_ascii_case(right) {
        return true;
    }
    if left.is_ascii()
        && right.is_ascii()
        && !left.contains(&b'/')
        && !right.contains(&b'/')
        && !left.starts_with(br"\\?\")
        && !right.starts_with(br"\\?\")
    {
        return false;
    }
    windows::PathKey::new(a) == windows::PathKey::new(b)
}
