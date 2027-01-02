//! A frame deadline scheduler shared by the Rust SDK, the C ABI and the
//! in-game add-on. Rates are expressed in thousandths of one frame per second.

#[cfg(all(windows, feature = "dxgi-status"))]
pub mod generation;
#[cfg(windows)]
pub mod godot;
#[cfg(windows)]
pub mod presenter;
#[cfg(any(windows, test))]
mod schedule;
#[cfg(windows)]
mod timer;

#[cfg(windows)]
use {
    buttercap_ipc::{Client, FrameSource},
    schedule::{Schedule, effective, microseconds, valid},
    std::io,
    timer::Timer,
};

/// A single render loop's pacing state. Construct and drop outside the loader
/// lock. Choose either [`Self::wait`] at presentation or [`Self::begin_frame`]
/// before input sampling, once per real frame.
#[cfg(windows)]
pub struct Limiter {
    client: Client,
    #[cfg(feature = "dxgi-status")]
    monitor: generation::Monitor,
    timer: Timer,
    schedule: Schedule,
    ceiling: u32,
    previous: Option<((u32, u32), i64)>,
}

#[cfg(windows)]
impl Limiter {
    /// A ceiling of zero leaves the app unrestricted when the controller is
    /// off. Otherwise use 10_000 through 1_000_000 (10 through 1000 FPS).
    pub fn new(local_ceiling: u32) -> io::Result<Self> {
        Self::with_source(local_ceiling, FrameSource::Sdk)
    }

    /// The add-on labels the source of frame events and has no app-owned cap.
    pub fn for_addon(source: FrameSource) -> io::Result<Self> {
        if matches!(source, FrameSource::Sdk) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing graphics API",
            ));
        }
        Self::with_source(0, source)
    }

    fn with_source(ceiling: u32, source: FrameSource) -> io::Result<Self> {
        if !valid(ceiling) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid frame ceiling",
            ));
        }
        let timer = Timer::new()?;
        Ok(Self {
            client: Client::new(ceiling, source)?,
            #[cfg(feature = "dxgi-status")]
            monitor: generation::Monitor::default(),
            schedule: Schedule::new(timer.frequency()),
            timer,
            ceiling,
            previous: None,
        })
    }

    /// Record the renderer identity even when vendor telemetry is unavailable.
    #[cfg(feature = "dxgi-status")]
    pub fn observe_swapchain(&mut self, chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain) {
        use windows::core::Interface;
        if self.client.command().is_none() {
            return;
        }
        // SAFETY: The caller lends the typed swap chain for this observation.
        let reading = unsafe { self.monitor.observe_swapchain(chain.as_raw()) };
        self.publish_driver(reading);
    }

    /// A host can identify its renderer without lending a native device.
    pub fn report_renderer(&self, api: u32) {
        self.client
            .set_driver_status(Some(buttercap_ipc::DriverStatus {
                api,
                ..Default::default()
            }));
    }

    /// Observe a renderer whose graphics API was identified by the host.
    ///
    /// # Safety
    /// Supply a borrowed ID3D11Device (11) or ID3D12Device (12), or null.
    #[cfg(feature = "dxgi-status")]
    pub unsafe fn observe_device(&mut self, api: u32, device: *mut core::ffi::c_void) {
        if self.client.command().is_none() || !matches!(api, 11 | 12) {
            return;
        }
        // SAFETY: The caller lends the device for this observation.
        let status = unsafe { self.monitor.observe(device) };
        self.publish_driver(Some((api, status)));
    }

    #[cfg(feature = "dxgi-status")]
    fn publish_driver(&self, reading: Option<(u32, Option<generation::Status>)>) {
        self.client
            .set_driver_status(reading.map(|(api, status)| buttercap_ipc::DriverStatus {
                api,
                multiplier: status.map_or(0, |s| s.multiplier),
                dynamic: status.is_some_and(|s| s.dynamic),
                low_latency: status.is_some_and(|s| s.low_latency),
                game_sleep: status.is_some_and(|s| s.game_sleep),
            }));
    }

    /// Wait until the next release and return the effective cap, or zero.
    /// The pipe worker exchanges settings and telemetry off the render thread.
    pub fn wait(&mut self) -> u32 {
        self.pace(None::<fn(u32) -> bool>)
    }

    /// Alternative to `wait` for SDK renderers. Call before input sampling.
    /// The multiplier includes the real frame (0 unknown, 1 off, 2–8 on).
    /// `sleep` receives the effective base-frame budget in milli-FPS, even
    /// when off or disconnected. Return true only if the vendor handled the
    /// cap, otherwise ButterCap waits out any time left until the deadline.
    pub fn begin_frame(&mut self, multiplier: u32, sleep: impl FnOnce(u32) -> bool) -> u32 {
        self.client.set_frame_multiplier(multiplier);
        self.pace(Some(sleep))
    }

    fn pace(&mut self, sleep: Option<impl FnOnce(u32) -> bool>) -> u32 {
        let command = self.client.command();
        if command.is_none() && self.ceiling == 0 {
            if self.previous.is_some() {
                self.reset();
            }
            if let Some(sleep) = sleep {
                sleep(0);
            }
            return 0;
        }
        let target = effective(command.map_or(0, |(rate, _)| rate), self.ceiling);
        let Some(start) = Timer::now() else {
            self.reset();
            if let Some(sleep) = sleep {
                sleep(0);
            }
            return 0;
        };
        let deadline = self.schedule.deadline(start, target);
        // Take a fresh timestamp after the vendor call. If the vendor fails
        // partway through its wait, only sleep for the remaining time.
        let (handled, now) = if let Some(sleep) = sleep {
            (sleep(target), Timer::now())
        } else {
            (false, Some(start))
        };
        let released = if handled {
            now
        } else {
            now.and_then(|now| self.timer.until(deadline, now, self.schedule.period()))
        };
        let Some(released) = released else {
            self.reset();
            return 0;
        };
        if handled {
            self.schedule.vendor_released(released);
        } else {
            self.schedule.released(released);
        }
        let previous = self.previous;
        self.previous = command.map(|request| (request, released));
        // A cap change, reset or reconnect starts a fresh interval.
        if let (Some(current), Some((old, last))) = (command, previous)
            && current == old
            && start >= last
            && released > last
            && self.client.command() == command
        {
            let hz = self.timer.frequency();
            self.client.report_generation(
                current.1,
                microseconds(released - last, hz),
                if target == 0 {
                    0
                } else {
                    microseconds(released - start, hz)
                },
            );
        }
        target
    }

    /// Discard the old deadline and interval across pauses and resizes.
    pub fn reset(&mut self) {
        #[cfg(feature = "dxgi-status")]
        if self.monitor.forget_sample() {
            self.client.set_driver_status(None);
        }
        self.schedule.reset();
        self.previous = None;
    }
}
