//! Optional ReShade add-on. ReShade supplies every callback and object.

#[cfg(any(windows, test))]
mod primary;

#[cfg(windows)]
mod reshade;

#[cfg(windows)]
mod entry {
    use super::reshade;
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::HMODULE;

    static ADDON: Mutex<Option<reshade::Registration>> = Mutex::new(None);

    /// # Safety
    /// Called by ReShade after module load with its own module and this add-on.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn AddonInit(addon: HMODULE, module: HMODULE) -> bool {
        let mut guard = ADDON.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: ReShade keeps both modules live through AddonUninit.
        let Some(registration) = (unsafe { reshade::register(addon, module, Some) }) else {
            return false;
        };
        *guard = Some(registration);
        true
    }

    /// # Safety
    /// ReShade must call this before unloading either module, outside DllMain.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn AddonUninit(_addon: HMODULE, _module: HMODULE) {
        let registration = ADDON.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(registration);
    }
}
