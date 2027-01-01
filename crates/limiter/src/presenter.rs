//! Private state behind the v1 presentation DLLs. No graphics handles are
//! retained. The caller owns one opaque context and makes one call per frame.
use super::{FrameSource, Limiter};
use buttercap_present::{Frames, Handle};
use std::ptr;

/// Both the cooperative DLL and the proxy must pass DXGI probes and
/// nonblocking retries through without advancing the limiter.
pub const fn dxgi_may_wait(flags: u32) -> bool {
    const DXGI_PRESENT_TEST: u32 = 0x1;
    const DXGI_PRESENT_DO_NOT_WAIT: u32 = 0x8;
    flags & (DXGI_PRESENT_TEST | DXGI_PRESENT_DO_NOT_WAIT) == 0
}

struct Context {
    limiter: Limiter,
    last: u32,
    api: u32,
}

extern "C" fn create<const GL: bool>(api: u32, ceiling: u32) -> Handle {
    let Some(source) = FrameSource::graphics_dll(api) else {
        return ptr::null_mut();
    };
    if (api == 13) != GL {
        return ptr::null_mut();
    }
    let Ok(limiter) = Limiter::with_source(ceiling, source) else {
        return ptr::null_mut();
    };
    Box::into_raw(Box::new(Context {
        limiter,
        last: 0,
        api,
    }))
    .cast()
}

unsafe extern "C" fn destroy(handle: Handle) {
    if !handle.is_null() {
        // SAFETY: The host gives this DLL sole ownership of its original context.
        drop(unsafe { Box::from_raw(handle.cast::<Context>()) });
    }
}

unsafe extern "C" fn reset(handle: Handle) {
    // SAFETY: The host owns this context exclusively or supplied null.
    if let Some(state) = unsafe { handle.cast::<Context>().as_mut() } {
        state.limiter.reset();
        state.last = 0;
    }
}

unsafe extern "C" fn last_limit(handle: Handle) -> u32 {
    // SAFETY: Null or a live context from this DLL, without concurrent mutation.
    unsafe { handle.cast::<Context>().as_ref() }.map_or(0, |s| s.last)
}

unsafe extern "C" fn wait(handle: Handle) -> u32 {
    // SAFETY: This is the frame-only entry point for engine callbacks.
    unsafe { pace(handle, 9..=13) }
}

/// Pace a compatible context. A null context deliberately leaves presentation
/// available if the DLL could not start its timer or worker.
///
/// # Safety
/// A non-null handle must belong to this DLL, be live, and be exclusively held.
pub unsafe fn pace(handle: Handle, expected: std::ops::RangeInclusive<u32>) -> u32 {
    // SAFETY: The caller holds the context exclusively during this wait.
    let Some(state) = (unsafe { handle.cast::<Context>().as_mut() }) else {
        return 0;
    };
    if !expected.contains(&state.api) {
        return 0;
    }
    state.last = state.limiter.wait();
    state.last
}

/// # Safety
/// The context must be null or exclusively borrowed from this DLL.
#[cfg(feature = "dxgi-status")]
pub unsafe fn pace_dxgi(handle: Handle, chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain) {
    // SAFETY: The caller guarantees exclusive access before presentation.
    if let Some(state) = unsafe { handle.cast::<Context>().as_mut() }
        && matches!(state.api, 11 | 12)
    {
        state.limiter.observe_swapchain(chain);
    }
    // SAFETY: Same exclusive context, after releasing the borrow above.
    unsafe { pace(handle, 10..=12) };
}

pub const fn entries<const GL: bool>(bytes: usize) -> Frames {
    Frames {
        table_bytes: bytes as u32,
        create: create::<GL>,
        reset,
        destroy,
        last_limit,
        wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_apis_bad_rates_and_null_are_safe() {
        let dx = entries::<false>(0);
        let gl = entries::<true>(0);
        for api in [0, 8, 13, 14, u32::MAX] {
            assert!((dx.create)(api, 0).is_null());
        }
        assert!((gl.create)(11, 0).is_null());
        assert!((gl.create)(13, 1_000_001).is_null());
        assert!((dx.create)(9, 9_999).is_null());
        // SAFETY: A null context is supported for every operation.
        unsafe {
            assert_eq!((dx.wait)(ptr::null_mut()), 0);
            assert_eq!((gl.last_limit)(ptr::null_mut()), 0);
            (dx.reset)(ptr::null_mut());
            (gl.destroy)(ptr::null_mut());
        }
    }
}
