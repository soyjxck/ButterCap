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

/// How long to spin before the deadline instead of sleeping up to it.
fn tail(hz: i64, period: i64, initial: i64) -> i64 {
    // The timer wakes in steps of half a millisecond. The schedule absorbs
    // that down to a period of 2 ms. Shorter ones leave it less room, so spin
    // through more of the step: nothing extra at 500 FPS, all of it from 700.
    let step = (hz / 500 - period).min(hz / 1800);
    step.max((hz / 4000).min(initial / 16))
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

    /// The period is the frame budget behind this deadline.
    pub(super) fn until(&self, due: i64, mut now: i64, period: i64) -> Option<i64> {
        let initial = due - now;
        if initial <= 0 {
            return Some(now);
        }
        // The slowest valid cap is 10 FPS. A larger gap indicates an invalid
        // clock transition. Fail open instead of holding a game's render loop.
        if initial > self.hz / 10 + 1 {
            return None;
        }
        let tail = tail(self.hz, period, initial);
        // A stalled clock must not leave a renderer spinning or sleeping in
        // a loop. The longest spin, 556 us, takes far fewer than 65k polls.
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

#[cfg(test)]
mod tests {
    use super::{super::schedule::Schedule, *};

    const HZ: i64 = 10_000_000;

    #[test]
    fn extra_spinning_is_kept_to_periods_below_two_milliseconds() {
        let spin = |fps: i64, initial_us: i64| tail(HZ, HZ / fps, initial_us * 10) / 10;
        for fps in [10, 60, 144, 240, 360, 500] {
            assert_eq!(
                [800, 1600, 4000, 100_000].map(|us| spin(fps, us)),
                [50, 100, 250, 250]
            );
        }
        assert_eq!(
            [540, 600, 700, 1000].map(|fps| spin(fps, 800)),
            [148, 333, 555, 555]
        );
    }

    /// Replay a render loop against the wake-ups measured on Windows 11. They
    /// spread over the timer's half-millisecond step, and a few miss one step.
    fn achieved(rate: u32, work_percent: i64) -> f64 {
        let mut schedule = Schedule::new(HZ);
        let (mut now, mut random) = (0, 1u32);
        for _ in 0..20_000 {
            let start = now + HZ * 10 * work_percent / i64::from(rate);
            let due = schedule.deadline(start, rate);
            let tail = tail(HZ, schedule.period(), due - start);
            now = if due - start > tail {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let missed = if random >> 16 & 63 == 0 { 5000 } else { 0 };
                let late = 400 + i64::from(random >> 8) % 5000 + missed;
                (due - tail + late).max(due)
            } else {
                due.max(start)
            };
            schedule.released(now);
        }
        20_000. * HZ as f64 / now as f64
    }

    #[test]
    fn late_wake_ups_do_not_lower_high_caps() {
        for fps in [60, 144, 240, 300, 360, 480, 500, 540, 600, 720, 800, 1000] {
            for work in [5, 30, 60] {
                let measured = achieved(fps * 1000, work);
                let error = measured / f64::from(fps) - 1.;
                assert!(
                    error.abs() < 0.01,
                    "{measured:.1} FPS at a {fps} FPS cap, {work}% work"
                );
            }
        }
    }
}
