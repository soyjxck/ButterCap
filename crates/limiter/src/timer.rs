use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SYNCHRONIZATION_SYNCHRONIZE,
    SetWaitableTimer, Sleep, TIMER_MODIFY_STATE, WaitForSingleObject,
};

const UNITS_PER_SECOND: i64 = 10_000_000; // Win32 relative time is in 100 ns units.

pub(super) struct Timer {
    hz: i64,
    handle: Option<OwnedHandle>,
}

impl Timer {
    pub(super) fn new() -> io::Result<Self> {
        let mut hz = 0;
        // SAFETY: The output points to a writable LARGE_INTEGER.
        if unsafe { QueryPerformanceFrequency(&mut hz) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if !(1000..=i64::MAX / UNITS_PER_SECOND).contains(&hz) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid timer frequency",
            ));
        }
        // SAFETY: No security descriptor or shared name. The returned timer
        // belongs to this loop and OwnedHandle releases it on drop.
        let raw = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        let handle = if raw.is_null() {
            None
        } else {
            // SAFETY: The non-null handle was just acquired and is not shared.
            Some(unsafe { OwnedHandle::from_raw_handle(raw) })
        };
        Ok(Self { hz, handle })
    }

    pub(super) fn frequency(&self) -> i64 {
        self.hz
    }

    pub(super) fn now() -> Option<i64> {
        let mut ticks = 0;
        // SAFETY: QueryPerformanceCounter writes a single i64.
        (unsafe { QueryPerformanceCounter(&mut ticks) } != 0 && ticks >= 0).then_some(ticks)
    }

    pub(super) fn until(&self, due: i64, mut now: i64) -> Option<i64> {
        let initial = due - now;
        if initial <= 0 {
            return Some(now);
        }
        // The slowest valid cap is 10 FPS. A larger gap indicates an invalid
        // clock transition. Fail open instead of holding a game's render loop.
        if initial > self.hz / 10 + 1 {
            return None;
        }
        let tail = (self.hz / 4000).min(initial / 16);
        // A stalled clock must not leave a renderer spinning or sleeping in
        // a loop. The normal final 250 us takes far fewer than 65k polls.
        let mut polls = 0u16;
        while now < due {
            let remaining = due - now;
            if remaining <= tail {
                polls = polls.checked_add(1)?;
                std::hint::spin_loop();
            } else {
                let relative = -((remaining - tail) * UNITS_PER_SECOND / self.hz).max(1);
                if !self.sleep_once(relative)? {
                    // A restricted host can refuse high-resolution timers.
                    // Keep the fallback CPU cost bounded even at low rates.
                    let millis = (remaining * 1000 / self.hz).max(1) as u32;
                    // SAFETY: Sleep only yields the current thread.
                    unsafe { Sleep(millis) };
                }
            }
            let next = Self::now()?;
            if next < now || (next == now && remaining > tail) {
                return None;
            }
            now = next;
        }
        Some(now)
    }

    fn sleep_once(&self, relative: i64) -> Option<bool> {
        let Some(timer) = &self.handle else {
            return Some(false);
        };
        let raw = timer.as_raw_handle();
        // SAFETY: A live, privately owned one-shot timer. No APC, context or
        // periodic wake is registered. A timed-out wait invalidates the phase.
        unsafe {
            if SetWaitableTimer(raw, &relative, 0, None, ptr::null(), 0) == 0 {
                return Some(false);
            }
            (WaitForSingleObject(raw, 200) == WAIT_OBJECT_0).then_some(true)
        }
    }
}
