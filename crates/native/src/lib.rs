//! C ABI for applications that own their render loop. Contexts are opaque to
//! the caller and must be allocated and freed by this same library.
#![cfg(windows)]
#![allow(non_snake_case)] // Keep the original Windows import library name.

use buttercap_limiter::Limiter;
use std::{ffi::c_void, ptr};

/// Create a limiter outside the loader lock. Return null on invalid rates or
/// initialization failure. A zero rate leaves the application ceiling off.
#[unsafe(no_mangle)]
pub extern "C" fn fp_create(local_ceiling: u32) -> *mut Limiter {
    match Limiter::new(local_ceiling) {
        Ok(limiter) => Box::into_raw(Box::new(limiter)),
        Err(_) => ptr::null_mut(),
    }
}

/// Wait once before presenting a frame. Return the applied rate in milli-FPS.
///
/// # Safety
/// The context must be null or a live pointer from `fp_create`. No other
/// caller may use or destroy this context during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fp_wait(context: *mut Limiter) -> u32 {
    // SAFETY: The caller provides exclusive access or null.
    unsafe { context.as_mut() }.map_or(0, Limiter::wait)
}

/// Pace a real frame before input. The callback returns nonzero if the
/// vendor limiter enforced the requested base rate. A null callback uses
/// ButterCap's local timer. Never combine with fp_wait on the same frame.
///
/// # Safety
/// The context must be null or exclusively owned by the caller. The optional
/// callback has to accept `user` and must not unwind or re-enter this context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fp_begin_frame(
    context: *mut Limiter,
    multiplier: u32,
    sleep: Option<unsafe extern "C" fn(*mut c_void, u32) -> i32>,
    user: *mut c_void,
) -> u32 {
    let invoke = |rate| {
        // SAFETY: The callback and its user pointer are supplied together
        // by the host, and are borrowed only for this synchronous call.
        sleep.is_some_and(|callback| unsafe { callback(user, rate) != 0 })
    };
    // SAFETY: The caller provides exclusive access or null.
    if let Some(limiter) = unsafe { context.as_mut() } {
        limiter.begin_frame(multiplier, invoke)
    } else {
        // Preserve the game's regular vendor sleep on initialization failure.
        invoke(0);
        0
    }
}

/// Discard the previous timestamp and deadline across a pause.
///
/// # Safety
/// The context must be null or an exclusively held pointer from `fp_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fp_reset(context: *mut Limiter) {
    // SAFETY: The caller provides exclusive access or null.
    if let Some(limiter) = unsafe { context.as_mut() } {
        limiter.reset();
    }
}

/// Stop the worker and release the context outside the loader lock.
///
/// # Safety
/// A non-null pointer must be returned by `fp_create`, owned by the caller,
/// and never used again, including in concurrent calls.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fp_destroy(context: *mut Limiter) {
    if !context.is_null() {
        // SAFETY: Reclaim the allocation produced by Box::into_raw above.
        drop(unsafe { Box::from_raw(context) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn capture(user: *mut c_void, rate: u32) -> i32 {
        // SAFETY: The test passes an exclusive borrowed u32.
        unsafe { *user.cast::<u32>() = rate };
        1
    }

    #[test]
    fn pre_input_callback_gets_the_local_budget_or_release() {
        let mut reported = u32::MAX;
        let user = ptr::from_mut(&mut reported).cast();
        // SAFETY: No concurrent uses, callback borrows the live local.
        unsafe {
            assert_eq!(fp_begin_frame(ptr::null_mut(), 0, Some(capture), user), 0);
            assert_eq!(reported, 0);
            let context = fp_create(59_940);
            assert!(!context.is_null());
            assert_eq!(fp_begin_frame(context, 4, Some(capture), user), 59_940);
            assert_eq!(reported, 59_940);
            assert_eq!(fp_begin_frame(context, 1, None, ptr::null_mut()), 59_940);
            fp_destroy(context);
        }
    }

    #[test]
    fn rejects_invalid_rates_and_accepts_null() {
        assert!(fp_create(9_999).is_null());
        assert!(fp_create(1_000_001).is_null());
        // SAFETY: Null is allowed for all three operations.
        unsafe {
            assert_eq!(fp_wait(ptr::null_mut()), 0);
            fp_reset(ptr::null_mut());
            fp_destroy(ptr::null_mut());
        }
    }
}
