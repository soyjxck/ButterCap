//! Select one timing signal per frame, including when presentation calls nest.
#[cfg(feature = "runtime-diagnostics")]
use super::diagnostic;
use super::{
    DXGI_SOURCE, HOOKS_READY,
    primary::{Action, Primary},
    surface::{Surface, Target},
};
use buttercap_ipc::{FrameSource, RuntimeStatus};
use buttercap_limiter::{Limiter, presenter::dxgi_may_wait};
use std::{
    cell::Cell,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

// Milliseconds since Windows started. Zero means it has not happened yet.
static LAST_PACED: AtomicU64 = AtomicU64::new(0);

fn ticks() -> u64 {
    // SAFETY: GetTickCount64 takes no arguments and requires no initialization.
    unsafe { GetTickCount64() }
}

// An occasional nonblocking frame should not interrupt healthy telemetry.
fn report_nonblocking(last_paced: u64, now: u64) -> bool {
    last_paced == 0 || now.saturating_sub(last_paced) >= 1000
}

#[derive(Clone, Copy)]
pub(super) enum Frame {
    Dxgi(u32),
    D3d9(u32),
    D3d8Present,
    D3d8EndScene,
    DirectDraw,
    PassThrough,
    OpenGl,
}

impl Frame {
    fn source(self) -> Option<FrameSource> {
        const D3DPRESENT_DONOTWAIT: u32 = 0x1;
        match self {
            Self::Dxgi(flags) if dxgi_may_wait(flags) => {
                Some(*DXGI_SOURCE.get().unwrap_or(&FrameSource::DxgiInjection))
            }
            Self::D3d9(flags) if flags & D3DPRESENT_DONOTWAIT == 0 => {
                Some(FrameSource::D3d9Injection)
            }
            Self::Dxgi(_) | Self::D3d9(_) | Self::PassThrough => None,
            Self::DirectDraw => Some(FrameSource::DirectDrawInjection),
            Self::D3d8Present | Self::D3d8EndScene => Some(FrameSource::D3d8Injection),
            Self::OpenGl => Some(FrameSource::OpenGlInjection),
        }
    }

    // Keep DXGI test presents silent. Nonblocking presents are evidence of a
    // renderer, but must never sleep or count as frames.
    fn nonblocking(self) -> bool {
        match self {
            Self::Dxgi(flags) => flags & 0x9 == 0x8,
            Self::D3d9(_) => self.source().is_none(),
            _ => false,
        }
    }
}

#[derive(Default)]
struct D3d8Clock {
    last_present: Option<Instant>,
    paced_scene: bool,
}

impl D3d8Clock {
    // Prefer device Present, which can follow several scenes. EndScene is a
    // fallback for renderers that bypass device Present. On handoff the first
    // Present consumes the scene's wait, however long the limiter slept.
    fn should_pace(&mut self, frame: Frame, now: Instant) -> bool {
        match frame {
            Frame::D3d8Present => {
                self.last_present = Some(now);
                !std::mem::take(&mut self.paced_scene)
            }
            Frame::D3d8EndScene => {
                if self
                    .last_present
                    .is_some_and(|last| now.duration_since(last) < Duration::from_secs(1))
                {
                    return false;
                }
                self.paced_scene = true;
                true
            }
            _ => true,
        }
    }
}

#[derive(Default)]
struct SourceClock {
    active: Option<(FrameSource, Instant)>,
    pending_dxgi: bool,
}

impl SourceClock {
    // A driver can present through DXGI on a different thread from the
    // application's SwapBuffers/Present. The thread-local nesting guard
    // cannot see these calls. Let an explicit API take precedence and wait
    // for a second DXGI callback before opening a runtime DXGI session.
    fn accepts(&mut self, source: FrameSource, now: Instant) -> bool {
        if let Some((active, last)) = self.active {
            if source == active {
                self.active = Some((source, now));
                self.pending_dxgi = false;
                return true;
            }
            if active != FrameSource::DxgiInjection
                && now.duration_since(last) < Duration::from_secs(1)
            {
                return false;
            }
        }
        if source == FrameSource::DxgiInjection && !self.pending_dxgi {
            self.pending_dxgi = true;
            return false;
        }
        self.pending_dxgi = false;
        self.active = Some((source, now));
        true
    }
}

/// Which call spends the frame budget. This has a short lock of its own, so the
/// main window can take over while a smaller one waits for its release.
#[derive(Default)]
struct Selection {
    clock: SourceClock,
    primary: Primary,
    owner: Option<Surface>,
    // Another window took over. Its first wait starts a new deadline.
    moved: bool,
}

impl Selection {
    fn accepts(
        &mut self,
        source: FrameSource,
        surface: Option<Surface>,
        now: Instant,
        now_ms: u64,
    ) -> bool {
        let before = self.clock.active.map(|(api, _)| api);
        if !self.clock.accepts(source, now) {
            return false;
        }
        if before != Some(source) {
            self.primary = Primary::default();
            self.owner = None;
        }
        let Some(surface) = surface else {
            return true;
        };
        // A closed window must not hold the budget for its last second.
        if let Some(owner) = self.owner
            && owner.destroyed()
        {
            self.primary.release(owner.id());
        }
        if self.primary.present(surface.id(), surface.pixels, now_ms) == Action::Ignore {
            return false;
        }
        // The same window keeps its phase across a stall or a new swap chain.
        self.moved |= self.owner.is_none_or(|owner| owner.id() != surface.id());
        self.owner = Some(surface);
        true
    }
}

#[derive(Default)]
struct Pacing {
    source: Option<FrameSource>,
    limiter: Option<Limiter>,
    retry_at: Option<Instant>,
    d3d8: D3d8Clock,
}

impl Pacing {
    // Selecting the source and successfully opening its timer and IPC worker
    // are separate steps. A transient failure must not latch an empty limiter
    // for the lifetime of that renderer, or spawn a worker on every frame.
    fn may_start(&mut self, source: FrameSource, now: Instant) -> bool {
        if self.source != Some(source) {
            *self = Self {
                source: Some(source),
                ..Self::default()
            };
        }
        self.retry_at.is_none_or(|deadline| now >= deadline)
    }
}

static SELECTION: LazyLock<Mutex<Selection>> = LazyLock::new(Mutex::default);
static PACING: LazyLock<Mutex<Pacing>> = LazyLock::new(Mutex::default);

fn wait_for(frame: Frame, source: FrameSource, target: Target) {
    // SAFETY: This runs inside the presentation call that owns the arguments.
    let surface = unsafe { target.surface() };
    let (now, now_ms) = (Instant::now(), ticks());
    let mut selection = SELECTION.lock().unwrap_or_else(|e| e.into_inner());
    if !selection.accepts(source, surface, now, now_ms) {
        return;
    }
    // Do not hold a second render thread behind an active wait.
    let Ok(mut pacing) = PACING.try_lock() else {
        return;
    };
    let moved = std::mem::take(&mut selection.moved);
    drop(selection);
    if !pacing.may_start(source, now) {
        return;
    }
    if pacing.limiter.is_none() {
        match Limiter::for_addon(source) {
            Ok(limiter) => {
                pacing.limiter = Some(limiter);
                pacing.retry_at = None;
                hook_trace!("Limiter initialized for {source}");
            }
            Err(_error) => {
                pacing.retry_at = Some(now + Duration::from_secs(1));
                super::progress(RuntimeStatus::LimiterUnavailable);
                hook_trace!("Limiter initialization failed for {source}: {_error}");
                return;
            }
        }
    }
    LAST_PACED.store(now_ms, Ordering::Relaxed);
    if let Some(reporter) = super::STARTUP.get() {
        reporter.pause();
    }
    if pacing.d3d8.should_pace(frame, now)
        && let Some(limiter) = &mut pacing.limiter
    {
        if moved {
            limiter.reset();
        }
        if let Target::Dxgi(Some(chain)) = target {
            limiter.observe_swapchain(chain);
        }
        limiter.wait();
    }
}

thread_local! {
    // Even a nonblocking call can invoke another presentation method. Nested
    // calls pass through without their own pacing decision.
    static IN_PRESENT: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn on_present(frame: Frame, target: Target, original: impl FnOnce() -> i32) -> i32 {
    if IN_PRESENT.replace(true) {
        return original();
    }
    if HOOKS_READY.load(Ordering::Acquire) {
        if let Some(source) = frame.source() {
            wait_for(frame, source, target);
        } else if frame.nonblocking()
            && report_nonblocking(LAST_PACED.load(Ordering::Relaxed), ticks())
        {
            super::progress(RuntimeStatus::NonBlocking);
        }
    }
    let result = original();
    IN_PRESENT.set(false);
    result
}

#[cfg(test)]
mod tests {
    use super::{Frame::*, *};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HWND;

    #[test]
    fn failed_limiter_start_retries_on_the_same_renderer_with_backoff() {
        use FrameSource::*;
        let mut pacing = Pacing::default();
        let now = Instant::now();
        assert!(pacing.may_start(DxgiInjection, now));
        pacing.retry_at = Some(now + Duration::from_secs(1));
        assert!(!pacing.may_start(DxgiInjection, now + Duration::from_millis(999)));
        assert!(pacing.may_start(DxgiInjection, now + Duration::from_secs(1)));
        pacing.retry_at = Some(now + Duration::from_secs(2));
        assert!(pacing.may_start(OpenGlInjection, now + Duration::from_secs(1)));
        assert!(pacing.may_start(OpenGlInjection, now + Duration::from_secs(1)));
    }

    // Small numbers are never live windows, so a chain or device is the
    // identity here. The last test uses real windows.
    fn chain(id: usize, pixels: u32) -> Option<Surface> {
        Some(Surface::new(null_mut(), id as *mut _, pixels, 1))
    }

    /// One loop per millisecond presents each surface in turn. Return how
    /// often each one may wait.
    fn waits<const N: usize>(source: FrameSource, surfaces: [Option<Surface>; N]) -> [u32; N] {
        let mut selection = Selection::default();
        let start = Instant::now();
        let mut waits = [0; N];
        for ms in 0..500 {
            let now = start + Duration::from_millis(ms);
            for (count, surface) in waits.iter_mut().zip(surfaces) {
                *count += u32::from(selection.accepts(source, surface, now, 5000 + ms));
            }
        }
        waits
    }

    #[test]
    fn several_windows_spend_one_budget_through_every_api() {
        use FrameSource::*;
        for source in [DxgiProxy, D3d9Injection, OpenGlInjection] {
            // The first loop also settles which window is the largest.
            assert_eq!(waits(source, [chain(1, 900)]), [500]);
            assert_eq!(waits(source, [chain(1, 900), chain(2, 100)]), [500, 0]);
            assert_eq!(waits(source, [chain(2, 100), chain(1, 900)]), [1, 500]);
            assert_eq!(
                waits(source, [chain(1, 900), chain(2, 900), chain(3, 900)]),
                [500, 0, 0]
            );
            assert_eq!(waits(source, [chain(1, 0)]), [500], "no known size");
        }
        // The runtime waits for a second DXGI callback before it claims one.
        assert_eq!(waits(DxgiInjection, [chain(1, 900)]), [499]);
        // Direct3D 8 and DirectDraw keep every call.
        assert_eq!(waits(D3d8Injection, [None]), [500]);
    }

    #[test]
    fn only_another_window_restarts_the_deadline() {
        use FrameSource::*;
        let mut selection = Selection::default();
        let start = Instant::now();
        let mut present = |surface, ms| {
            let now = start + Duration::from_millis(ms);
            let accepted = selection.accepts(DxgiProxy, surface, now, 5000 + ms);
            (accepted, std::mem::take(&mut selection.moved))
        };
        assert_eq!(present(chain(1, 900), 0), (true, true));
        assert_eq!(present(chain(1, 900), 16), (true, false));
        // A smaller resolution and a long stall belong to the same window.
        assert_eq!(present(chain(1, 400), 32), (true, false));
        assert_eq!(present(chain(1, 400), 9000), (true, false));
        assert_eq!(present(chain(2, 900), 9001), (true, true));
        assert_eq!(present(chain(1, 400), 9002), (false, false));
        // A smaller window takes over once the main one stops presenting.
        assert_eq!(present(chain(1, 400), 10_001), (true, true));
    }

    #[test]
    fn a_closed_window_gives_up_the_budget_at_once() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_POPUP,
        };
        let window = || -> HWND {
            // SAFETY: Private hidden windows, destroyed below.
            unsafe {
                CreateWindowExW(
                    0,
                    windows_sys::core::w!("STATIC"),
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    8,
                    8,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                )
            }
        };
        let (splash, game) = (window(), window());
        let surface = |window, pixels| Some(Surface::new(window, null_mut(), pixels, 1));
        let mut selection = Selection::default();
        let now = Instant::now();
        let mut present = |surface| selection.accepts(FrameSource::DxgiProxy, surface, now, 5000);
        assert!(present(surface(splash, 900)));
        assert!(!present(surface(game, 400)));
        // SAFETY: Both windows belong to this test.
        unsafe { DestroyWindow(splash) };
        assert!(present(surface(game, 400)));
        unsafe { DestroyWindow(game) };
        assert!(present(surface(game, 400)), "still the only one presenting");
    }

    #[test]
    fn only_report_nonblocking_when_no_recent_paced_frame_exists() {
        assert!(report_nonblocking(0, 2));
        assert!(!report_nonblocking(2000, 1999));
        assert!(!report_nonblocking(2000, 2999));
        assert!(report_nonblocking(2000, 3000));
    }

    #[test]
    fn nonblocking_flags_belong_to_their_own_api() {
        assert!(Dxgi(0x8).source().is_none());
        assert!(Dxgi(0x208).source().is_none());
        assert!(Dxgi(0x1).source().is_none());
        assert!(Dxgi(0x200).source().is_some());
        assert!(D3d9(0x1 | 0x2).source().is_none());
        assert!(D3d9(0x2).source().is_some());
        assert!(D3d9(0).source().is_some());
        for frame in [Dxgi(0x8), Dxgi(0x208), D3d9(0x1)] {
            assert!(frame.nonblocking());
        }
        for frame in [
            Dxgi(0),
            Dxgi(0x1),
            Dxgi(0x9),
            D3d9(0x2),
            OpenGl,
            PassThrough,
        ] {
            assert!(!frame.nonblocking());
        }
    }

    #[test]
    fn driver_dxgi_calls_do_not_claim_or_double_count_native_frames() {
        use FrameSource::*;
        for api in [
            OpenGlInjection,
            D3d9Injection,
            D3d8Injection,
            DirectDrawInjection,
        ] {
            let mut clock = SourceClock::default();
            let mut now = Instant::now();
            for _ in 0..120 {
                assert!(!clock.accepts(DxgiInjection, now));
                assert!(clock.accepts(api, now));
                assert!(!clock.accepts(DxgiInjection, now));
                now += Duration::from_millis(33);
            }
            assert_eq!(clock.active.map(|(api, _)| api), Some(api));
        }
    }

    #[test]
    fn runtime_dxgi_yields_to_the_application_and_recovers_after_a_switch() {
        use FrameSource::*;
        let mut clock = SourceClock::default();
        let now = Instant::now();
        assert!(!clock.accepts(DxgiInjection, now));
        assert!(clock.accepts(DxgiInjection, now));
        assert!(clock.accepts(OpenGlInjection, now));
        assert!(!clock.accepts(D3d9Injection, now));
        assert!(!clock.accepts(DxgiInjection, now));
        let later = now + Duration::from_secs(1);
        assert!(!clock.accepts(DxgiInjection, later));
        assert!(clock.accepts(DxgiInjection, later));
        assert!(SourceClock::default().accepts(DxgiProxy, now));
    }

    #[test]
    fn d3d8_counts_one_frame_across_an_end_scene_wait_and_present() {
        let mut clock = D3d8Clock::default();
        let mut now = Instant::now();
        for _ in 0..100 {
            now += Duration::from_millis(5);
            let scene = clock.should_pace(D3d8EndScene, now);
            if scene {
                now += Duration::from_millis(28);
            }
            now += Duration::from_micros(100);
            let present = clock.should_pace(D3d8Present, now);
            assert_ne!(scene, present);
            if present {
                now += Duration::from_millis(28);
            }
        }
    }

    #[test]
    fn d3d8_supports_single_callbacks_and_switches_back_after_a_stall() {
        let mut clock = D3d8Clock::default();
        let start = Instant::now();
        assert!(clock.should_pace(D3d8Present, start));
        assert!(clock.should_pace(D3d8Present, start + Duration::from_micros(500)));
        let later = start + Duration::from_millis(10);
        assert!(!clock.should_pace(D3d8EndScene, later));
        assert!(!clock.should_pace(D3d8EndScene, later));
        assert!(clock.should_pace(D3d8Present, later));
        let resumed = later + Duration::from_secs(2);
        assert!(clock.should_pace(D3d8EndScene, resumed));
        assert!(clock.should_pace(D3d8EndScene, resumed + Duration::from_millis(16)));
        assert!(!clock.should_pace(D3d8Present, resumed + Duration::from_millis(20)));
    }
}
