//! Read-only telemetry from a renderer-owned Direct3D device.
//! NVAPI's public GetSleepStatus reports the latest driver multiplier. DXGI
//! present and refresh counters alone cannot distinguish generated frames.
use std::{
    ffi::c_void,
    mem::transmute,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows::{
    Win32::Graphics::{Direct3D11::ID3D11Device, Direct3D12::ID3D12Device, Dxgi::IDXGISwapChain},
    core::Interface,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        SystemInformation::GetSystemDirectoryW,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Total output count including the real frame. Zero means unavailable.
    pub multiplier: u32,
    pub dynamic: bool,
    pub low_latency: bool,
    /// The application is already calling the driver's sleep function.
    pub game_sleep: bool,
}

// NVIDIA NV_GET_SLEEP_STATUS_PARAMS_V1. NvBool is an unsigned byte.
// Keep all reserved bytes zero. Older drivers leave newer fields untouched.
// https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L16662-L16705
#[repr(C)]
struct SleepStatus {
    version: u32,
    low_latency: u8,
    fullscreen_vrr: u8,
    vsync_override: u8,
    pad: u8,
    interval_us: u32,
    game_sleep: u8,
    fullscreen_flip: u8,
    multiplier: u8,
    dynamic: u8,
    dynamic_target_us: u32,
    reserved: [u8; 114],
    tail: [u8; 2],
}

const VERSION: u32 = 0x10000 | size_of::<SleepStatus>() as u32;
const _: () = assert!(size_of::<SleepStatus>() == 136);

// Public interface IDs published in NVIDIA's nvapi_interface.h.
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type GetSleep = unsafe extern "C" fn(*mut c_void, *mut SleepStatus) -> i32;
type Export = unsafe extern "system" fn() -> isize;

struct Module(usize);
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: This is the private reference taken by LoadLibraryExW.
        unsafe { FreeLibrary(self.0 as HMODULE) };
    }
}

struct Driver {
    get_sleep: GetSleep,
    unload: Lifecycle,
    _module: Module,
}

impl Driver {
    fn load() -> Option<Self> {
        let mut path = [0u16; 512];
        // SAFETY: Buffer length is in UTF-16 code units.
        let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
        let filename = if cfg!(target_pointer_width = "64") {
            r"\nvapi64.dll"
        } else {
            r"\nvapi.dll"
        };
        if n == 0 || n + filename.len() >= path.len() {
            return None;
        }
        for (dest, unit) in path[n..].iter_mut().zip(filename.encode_utf16().chain([0])) {
            *dest = unit;
        }
        // SAFETY: Use an absolute Windows system path and restrict dependency
        // lookup to System32. Every failure releases our local reference.
        unsafe {
            let handle = LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if handle.is_null() {
                return None;
            }
            let module = Module(handle as usize);
            let query = transmute::<Export, Query>(GetProcAddress(
                handle,
                c"nvapi_QueryInterface".as_ptr().cast(),
            )?);
            let init = query(0x0150_e828);
            let unload = query(0xd22b_dd7e);
            let sleep = query(0xaef9_6ca1);
            if init.is_null()
                || unload.is_null()
                || sleep.is_null()
                || transmute::<*const c_void, Lifecycle>(init)() != 0
            {
                return None;
            }
            Some(Self {
                get_sleep: transmute::<*const c_void, GetSleep>(sleep),
                unload: transmute::<*const c_void, Lifecycle>(unload),
                _module: module,
            })
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: Balance our one successful initialization before FreeLibrary.
        unsafe { (self.unload)() };
    }
}

unsafe fn query(device: *mut c_void, read: GetSleep) -> Option<Status> {
    // SAFETY: All fields are integers or byte arrays. NVIDIA requires zeroed
    // reserved fields, including fields added in later revisions of V1.
    let mut raw: SleepStatus = unsafe { std::mem::zeroed() };
    raw.version = VERSION;
    // SAFETY: The caller lends a live device for this synchronous query.
    if unsafe { read(device, &mut raw) } != 0 || raw.version != VERSION {
        return None;
    }
    Some(Status {
        multiplier: match raw.multiplier {
            1..=8 => u32::from(raw.multiplier),
            _ => 0,
        },
        dynamic: raw.dynamic == 1,
        low_latency: raw.low_latency == 1,
        game_sleep: raw.game_sleep == 1,
    })
}

#[derive(Clone, Copy)]
struct Sample {
    key: (usize, bool),
    expires: Instant,
    version: Option<u32>,
    status: Option<Status>,
}

/// One monitor per presentation loop. No COM references are retained.
/// Construct, sample and drop outside the Windows loader lock.
#[derive(Default)]
pub struct Monitor {
    driver: OnceLock<Option<Driver>>,
    sample: Option<Sample>,
}

impl Monitor {
    pub(super) fn forget_sample(&mut self) -> bool {
        self.sample.take().is_some()
    }

    fn cached(&self, key: (usize, bool), now: Instant) -> Option<Sample> {
        self.sample.filter(|s| s.key == key && now < s.expires)
    }

    fn record(&mut self, key: (usize, bool), version: Option<u32>, status: Option<Status>) {
        let ttl = if status.is_some() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(2)
        };
        self.sample = Some(Sample {
            key,
            version,
            status,
            expires: Instant::now() + ttl,
        });
    }

    unsafe fn read(&self, device: *mut c_void) -> Option<Status> {
        let driver = self.driver.get_or_init(Driver::load).as_ref()?;
        // SAFETY: The caller holds the device and the monitor owns the DLL.
        unsafe { query(device, driver.get_sleep) }
    }

    /// # Safety
    /// Supply a borrowed live ID3D11Device or ID3D12Device, or null.
    pub unsafe fn observe(&mut self, device: *mut c_void) -> Option<Status> {
        if device.is_null() {
            self.sample = None;
            return None;
        }
        let key = (device as usize, false);
        if let Some(sample) = self.cached(key, Instant::now()) {
            return sample.status;
        }
        // SAFETY: Device lifetime is part of this method's contract.
        let status = unsafe { self.read(device) };
        self.record(key, None, status);
        status
    }

    /// Returns the Direct3D version independently of NVIDIA support.
    ///
    /// # Safety
    /// Supply a live borrowed IDXGISwapChain (including later versions) or null.
    pub unsafe fn observe_swapchain(
        &mut self,
        chain: *mut c_void,
    ) -> Option<(u32, Option<Status>)> {
        if chain.is_null() {
            self.sample = None;
            return None;
        }
        let key = (chain as usize, true);
        if let Some(sample) = self.cached(key, Instant::now()) {
            return Some((sample.version?, sample.status));
        }
        // SAFETY: Borrow the supplied chain for this call only. GetDevice
        // returns an owned COM reference which is released before returning.
        let result = unsafe {
            let chain = IDXGISwapChain::from_raw_borrowed(&chain)?;
            if let Ok(device) = chain.GetDevice::<ID3D11Device>() {
                Some((11, self.read(device.as_raw())))
            } else if let Ok(device) = chain.GetDevice::<ID3D12Device>() {
                Some((12, self.read(device.as_raw())))
            } else {
                None
            }
        };
        self.record(key, result.map(|r| r.0), result.and_then(|r| r.1));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn fake(device: *mut c_void, raw: *mut SleepStatus) -> i32 {
        // SAFETY: The test supplies a single-byte multiplier and a writable buffer.
        let (multiplier, raw) = unsafe { (*device.cast::<u8>(), &mut *raw) };
        if raw.version != 0x10088 || raw.reserved != [0; 114] {
            return -1;
        }
        raw.multiplier = multiplier;
        raw.dynamic = 1;
        raw.game_sleep = 1;
        if multiplier == 255 { -1 } else { 0 }
    }

    #[test]
    fn driver_v1_layout_and_status_handling() {
        assert_eq!(std::mem::offset_of!(SleepStatus, multiplier), 14);
        assert_eq!(std::mem::offset_of!(SleepStatus, dynamic_target_us), 16);
        for mut n in [0u8, 1, 2, 3, 8, 9, 255] {
            // SAFETY: Only fake receives this pointer, with no actual device calls.
            let status = unsafe { query((&raw mut n).cast(), fake) };
            if n == 255 {
                assert!(status.is_none());
            } else {
                let s = status.unwrap();
                assert_eq!(s.multiplier, if n > 8 { 0 } else { n as u32 });
                assert!(s.dynamic && s.game_sleep && !s.low_latency);
            }
        }
    }

    #[test]
    fn cached_results_are_scoped_to_one_object_and_expire() {
        fn require_send_sync<T: Send + Sync>() {}
        require_send_sync::<Monitor>();
        let mut sensor = Monitor::default();
        let key = (7, true);
        sensor.record(key, Some(12), None);
        let now = Instant::now();
        assert_eq!(sensor.cached(key, now).unwrap().version, Some(12));
        assert!(sensor.cached((7, false), now).is_none());
        assert!(sensor.cached((8, true), now).is_none());
        assert!(sensor.cached(key, now + Duration::from_secs(3)).is_none());
        // SAFETY: Null represents a disconnected renderer.
        assert!(unsafe { sensor.observe_swapchain(std::ptr::null_mut()) }.is_none());
        assert!(sensor.cached(key, now).is_none());
    }
}
