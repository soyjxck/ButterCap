//! Select one timing signal per frame, including when presentation calls nest.
#[cfg(feature = "runtime-diagnostics")]
use super::diagnostic;
use super::{DXGI_SOURCE, HOOKS_READY};
use buttercap_ipc::FrameSource;
use buttercap_limiter::{Limiter, presenter::dxgi_may_wait};
use std::{
    cell::Cell,
    sync::{Mutex, OnceLock, atomic::Ordering},
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;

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

#[derive(Default)]
struct Pacing {
    clock: SourceClock,
    limiter: Option<Limiter>,
    d3d8: D3d8Clock,
}

fn wait_for(frame: Frame, source: FrameSource, chain: Option<&IDXGISwapChain>) {
    static PACING: OnceLock<Mutex<Pacing>> = OnceLock::new();
    let lock = PACING.get_or_init(Mutex::default);
    // Do not hold a second render thread behind an active wait.
    let Ok(mut pacing) = lock.try_lock() else {
        return;
    };
    let now = Instant::now();
    let previous = pacing.clock.active.map(|(api, _)| api);
    if !pacing.clock.accepts(source, now) {
        return;
    }
    if previous != Some(source) {
        // The pipe source is fixed when a limiter is constructed. Close the
        // old session first so a renderer switch also changes its telemetry.
        pacing.limiter = None;
        pacing.d3d8 = D3d8Clock::default();
        let limiter = Limiter::for_addon(source);
        #[cfg(feature = "runtime-diagnostics")]
        match &limiter {
            Ok(_) => {
                hook_trace!("Limiter initialized for {source}");
            }
            Err(error) => {
                hook_trace!("Limiter initialization failed for {source}: {error}");
            }
        }
        pacing.limiter = limiter.ok();
    }
    if pacing.d3d8.should_pace(frame, now)
        && let Some(limiter) = &mut pacing.limiter
    {
        if let Some(chain) = chain {
            limiter.observe_swapchain(chain);
        }
        limiter.wait();
    }
}

pub(super) fn on_present(frame: Frame, original: impl FnOnce() -> i32) -> i32 {
    on_present_with_chain(frame, None, original)
}

pub(super) fn on_present_with_chain(
    frame: Frame,
    chain: Option<&IDXGISwapChain>,
    original: impl FnOnce() -> i32,
) -> i32 {
    thread_local! {
        static IN_PRESENT: Cell<bool> = const { Cell::new(false) };
    }
    // Even a nonblocking call can invoke another presentation method. Pass
    // nested calls through without giving them their own pacing decision.
    IN_PRESENT.with(|active| {
        if active.replace(true) {
            return original();
        }
        if HOOKS_READY.load(Ordering::Acquire)
            && let Some(source) = frame.source()
        {
            wait_for(frame, source, chain);
        }
        let result = original();
        active.set(false);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::{Frame::*, *};

    #[test]
    fn nonblocking_flags_belong_to_their_own_api() {
        assert!(Dxgi(0x8).source().is_none());
        assert!(Dxgi(0x208).source().is_none());
        assert!(Dxgi(0x1).source().is_none());
        assert!(Dxgi(0x200).source().is_some());
        assert!(D3d9(0x1 | 0x2).source().is_none());
        assert!(D3d9(0x2).source().is_some());
        assert!(D3d9(0).source().is_some());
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
