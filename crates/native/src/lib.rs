//! C ABI for applications that own their render loop. Contexts are opaque to
//! the caller and must be allocated and freed by this same library.
#![cfg(windows)]
#![allow(non_snake_case)] // Keep the original Windows import library name.

use buttercap_limiter::Limiter;
use std::ptr;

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
