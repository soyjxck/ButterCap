//! Primary-surface presentation in the system DirectDraw runtime.
//! Probe a private offscreen surface. Never claim a display, switch modes,
//! change the game's cooperative level, or draw into its window.

use super::{
    install_address, method,
    pacing::{Frame, on_present},
    surface::Target,
    system_library,
};
use std::{
    ffi::c_void,
    mem::{offset_of, transmute},
    ptr::null_mut,
    sync::atomic::{AtomicPtr, Ordering},
};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::DirectDraw::*,
    },
    core::{GUID, HRESULT, Interface},
};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

type Create =
    unsafe extern "system" fn(*mut GUID, *mut *mut c_void, *const GUID, *mut c_void) -> HRESULT;
type Flip = unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HRESULT;
type Blt = unsafe extern "system" fn(
    *mut c_void,
    *mut RECT,
    *mut c_void,
    *mut RECT,
    u32,
    *mut DDBLTFX,
) -> HRESULT;
type BltFast =
    unsafe extern "system" fn(*mut c_void, u32, u32, *mut c_void, *mut RECT, u32) -> HRESULT;
type GetCaps = unsafe extern "system" fn(*mut c_void, *mut DDSCAPS2) -> HRESULT;

struct Methods {
    flip: Flip,
    blt: Blt,
    fast: BltFast,
}

struct Originals {
    flip: AtomicPtr<c_void>,
    blt: AtomicPtr<c_void>,
    fast: AtomicPtr<c_void>,
}

// Different surface revisions can expose different entry points. Each hook
// has a dedicated trampoline, even when the driver shares some of the code.
static ORIGINALS: [Originals; 5] = [const {
    Originals {
        flip: AtomicPtr::new(null_mut()),
        blt: AtomicPtr::new(null_mut()),
        fast: AtomicPtr::new(null_mut()),
    }
}; 5];

// The surface whose last paced call found the display busy. The game repeats
// that call until it succeeds, and every attempt belongs to the same frame.
static BUSY: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
const DDERR_WASSTILLDRAWING: HRESULT = HRESULT(0x8876_021c_u32 as i32);

#[derive(Clone, Copy)]
enum Operation {
    Flip,
    Blt,
    BltFast,
}

impl Operation {
    fn may_wait(self, flags: u32) -> bool {
        // Do not pace explicit nonblocking calls, fills or compositing passes.
        // Windows runs all surface interfaces through the same functions, and
        // older ones poll without a flag. Flip and Blt therefore need no WAIT.
        match self {
            Self::Flip => flags & DDFLIP_DONOTWAIT as u32 == 0,
            Self::Blt => {
                flags
                    & (DDBLT_DONOTWAIT
                        | DDBLT_ASYNC
                        | DDBLT_COLORFILL
                        | DDBLT_DEPTHFILL
                        | DDBLT_ALPHADEST
                        | DDBLT_ALPHADESTCONSTOVERRIDE
                        | DDBLT_ALPHADESTNEG
                        | DDBLT_ALPHADESTSURFACEOVERRIDE
                        | DDBLT_ALPHAEDGEBLEND
                        | DDBLT_ALPHASRC
                        | DDBLT_ALPHASRCCONSTOVERRIDE
                        | DDBLT_ALPHASRCNEG
                        | DDBLT_ALPHASRCSURFACEOVERRIDE
                        | DDBLT_ZBUFFER
                        | DDBLT_ZBUFFERDESTCONSTOVERRIDE
                        | DDBLT_ZBUFFERDESTOVERRIDE
                        | DDBLT_ZBUFFERSRCCONSTOVERRIDE
                        | DDBLT_ZBUFFERSRCOVERRIDE
                        | DDBLT_KEYDEST
                        | DDBLT_KEYDESTOVERRIDE
                        | DDBLT_KEYSRC
                        | DDBLT_KEYSRCOVERRIDE) as u32
                    == 0
            }
            Self::BltFast => {
                flags & (DDBLTFAST_DONOTWAIT | DDBLTFAST_SRCCOLORKEY | DDBLTFAST_DESTCOLORKEY) == 0
                    && flags & DDBLTFAST_WAIT != 0
            }
        }
    }

    fn presents(self, caps: u32) -> bool {
        // Flip chains have their own frame boundary. A copy to such a
        // surface must not consume a second interval before Flip.
        caps & DDSCAPS_PRIMARYSURFACE as u32 != 0
            && (caps & DDSCAPS_FLIP as u32 != 0) == matches!(self, Self::Flip)
    }
}

unsafe fn caps(surface: *mut c_void) -> Option<u32> {
    if surface.is_null() {
        return None;
    }
    const OFFSET: usize = offset_of!(IDirectDrawSurface7_Vtbl, GetCaps);
    const _: () = assert!(
        OFFSET == offset_of!(IDirectDrawSurface_Vtbl, GetCaps)
            && OFFSET == offset_of!(IDirectDrawSurface2_Vtbl, GetCaps)
            && OFFSET == offset_of!(IDirectDrawSurface3_Vtbl, GetCaps)
            && OFFSET == offset_of!(IDirectDrawSurface4_Vtbl, GetCaps)
    );
    // SAFETY: The caller borrowed a live IDirectDrawSurface{,2,3,4,7}.
    // Revisions 1–3 write just DDSCAPS (the first DWORD). 4 and 7 write
    // DDSCAPS2. The larger output buffer accommodates either ABI.
    let mut caps = DDSCAPS2::default();
    let get_caps: GetCaps = unsafe { transmute(method(surface, OFFSET / size_of::<usize>())) };
    unsafe { get_caps(surface, &mut caps) }
        .is_ok()
        .then_some(caps.dwCaps)
}

#[derive(Debug, PartialEq, Eq)]
enum Attempt {
    /// A new frame for the display.
    First,
    /// The same frame again, after the display was busy.
    Retry,
    NotAFrame,
}

unsafe fn attempt(op: Operation, this: *mut c_void, src: *mut c_void, flags: u32) -> Attempt {
    if op.may_wait(flags)
        && (matches!(op, Operation::Flip) || (!src.is_null() && src != this))
        && unsafe { caps(this) }.is_some_and(|caps| op.presents(caps))
    {
        if BUSY.load(Ordering::Relaxed) == this {
            Attempt::Retry
        } else {
            Attempt::First
        }
    } else {
        Attempt::NotAFrame
    }
}

/// Pace the first attempt at a frame. A retry neither waits nor counts again.
unsafe fn present(
    op: Operation,
    this: *mut c_void,
    src: *mut c_void,
    flags: u32,
    original: impl FnOnce() -> HRESULT,
) -> HRESULT {
    // SAFETY: The detour received these live surfaces from the game.
    let attempt = unsafe { attempt(op, this, src, flags) };
    let frame = if attempt == Attempt::First {
        Frame::DirectDraw
    } else {
        // Enter the same nesting guard even for no-wait calls. A runtime can
        // implement one method in terms of another or translate it to DXGI.
        Frame::PassThrough
    };
    let result = HRESULT(on_present(frame, Target::Only, || original().0));
    // An explicit nonblocking call can find the display busy too. It was never
    // paced, so the waiting call that follows it still has to be.
    if attempt != Attempt::NotAFrame {
        let busy = result == DDERR_WASSTILLDRAWING;
        BUSY.store(if busy { this } else { null_mut() }, Ordering::Relaxed);
    }
    result
}

unsafe extern "system" fn flip<const I: usize>(
    this: *mut c_void,
    target: *mut c_void,
    flags: u32,
) -> HRESULT {
    // SAFETY: install_address publishes this slot before enabling its hook.
    let original: Flip = unsafe { transmute(ORIGINALS[I].flip.load(Ordering::Acquire)) };
    unsafe {
        present(Operation::Flip, this, target, flags, || {
            original(this, target, flags)
        })
    }
}

unsafe extern "system" fn blt<const I: usize>(
    this: *mut c_void,
    dst: *mut RECT,
    src: *mut c_void,
    rect: *mut RECT,
    flags: u32,
    fx: *mut DDBLTFX,
) -> HRESULT {
    let original: Blt = unsafe { transmute(ORIGINALS[I].blt.load(Ordering::Acquire)) };
    unsafe {
        present(Operation::Blt, this, src, flags, || {
            original(this, dst, src, rect, flags, fx)
        })
    }
}

unsafe extern "system" fn fast<const I: usize>(
    this: *mut c_void,
    x: u32,
    y: u32,
    src: *mut c_void,
    rect: *mut RECT,
    flags: u32,
) -> HRESULT {
    let original: BltFast = unsafe { transmute(ORIGINALS[I].fast.load(Ordering::Acquire)) };
    unsafe {
        present(Operation::BltFast, this, src, flags, || {
            original(this, x, y, src, rect, flags)
        })
    }
}

unsafe fn offscreen(window: HWND) -> Option<(IDirectDraw7, IDirectDrawSurface7)> {
    let module = unsafe { system_library("ddraw.dll") }?;
    let export = unsafe { GetProcAddress(module, c"DirectDrawCreateEx".as_ptr().cast()) }?;
    // SAFETY: Load this export explicitly as required by the DirectDraw SDK.
    let create: Create = unsafe { transmute(export) };
    let mut raw = null_mut();
    if unsafe { create(null_mut(), &mut raw, &IDirectDraw7::IID, null_mut()) }.is_err()
        || raw.is_null()
    {
        return None;
    }
    // SAFETY: A successful DirectDrawCreateEx transferred a COM reference.
    // Normal cooperation allows a null window and leaves the display alone.
    let draw = unsafe { IDirectDraw7::from_raw(raw) };
    unsafe { draw.SetCooperativeLevel(window, DDSCL_NORMAL as u32) }.ok()?;
    let surface = offscreen_surface(&draw)?;
    Some((draw, surface))
}

fn offscreen_surface(draw: &IDirectDraw7) -> Option<IDirectDrawSurface7> {
    let mut desc = DDSURFACEDESC2 {
        dwSize: size_of::<DDSURFACEDESC2>() as u32,
        dwFlags: (DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT) as u32,
        dwWidth: 8,
        dwHeight: 8,
        ddsCaps: DDSCAPS2 {
            dwCaps: (DDSCAPS_OFFSCREENPLAIN | DDSCAPS_SYSTEMMEMORY) as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut surface = None;
    unsafe { draw.CreateSurface(&mut desc, &mut surface, None) }.ok()?;
    surface
}

unsafe fn install_version<const I: usize>(methods: Methods) -> bool {
    let slots = &ORIGINALS[I];
    // MinHook rejects duplicate addresses without replacing their slots.
    // A shared method keeps the first trampoline and the common COM ABI.
    unsafe {
        install_address(
            methods.flip as *mut c_void,
            flip::<I> as *mut c_void,
            &slots.flip,
        ) | install_address(
            methods.blt as *mut c_void,
            blt::<I> as *mut c_void,
            &slots.blt,
        ) | install_address(
            methods.fast as *mut c_void,
            fast::<I> as *mut c_void,
            &slots.fast,
        )
    }
}

pub(super) unsafe fn install() -> bool {
    let Some((_draw, surface)) = (unsafe { offscreen(HWND::default()) }) else {
        return false;
    };
    macro_rules! surface_version {
        ($index:literal, $interface:ty) => {
            if let Ok(surface) = surface.cast::<$interface>() {
                let vtable = surface.vtable();
                // The SDK type-checks all three signatures for each revision.
                unsafe {
                    install_version::<$index>(Methods {
                        flip: vtable.Flip,
                        blt: vtable.Blt,
                        fast: vtable.BltFast,
                    })
                }
            } else {
                false
            }
        };
    }
    surface_version!(0, IDirectDrawSurface7)
        | surface_version!(1, IDirectDrawSurface)
        | surface_version!(2, IDirectDrawSurface2)
        | surface_version!(3, IDirectDrawSurface3)
        | surface_version!(4, IDirectDrawSurface4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    // Both forwarding tests exercise the callbacks directly. Serialize their
    // use of the original-method slots and clear them even on panic.
    struct TestMethods {
        slots: &'static Originals,
        _guard: MutexGuard<'static, ()>,
    }

    impl TestMethods {
        fn new(index: usize, methods: &Methods) -> Self {
            static LOCK: Mutex<()> = Mutex::new(());
            let guard = LOCK.lock().unwrap();
            let slots = &ORIGINALS[index];
            slots
                .flip
                .store(methods.flip as *mut c_void, Ordering::Release);
            slots
                .blt
                .store(methods.blt as *mut c_void, Ordering::Release);
            slots
                .fast
                .store(methods.fast as *mut c_void, Ordering::Release);
            Self {
                slots,
                _guard: guard,
            }
        }
    }

    impl Drop for TestMethods {
        fn drop(&mut self) {
            self.slots.flip.store(null_mut(), Ordering::Release);
            self.slots.blt.store(null_mut(), Ordering::Release);
            self.slots.fast.store(null_mut(), Ordering::Release);
        }
    }

    #[test]
    fn only_primary_flips_and_primary_copies_count_as_frames() {
        let primary = DDSCAPS_PRIMARYSURFACE as u32;
        let chain = primary | DDSCAPS_FLIP as u32;
        for op in [Operation::Blt, Operation::BltFast] {
            assert!(op.presents(primary));
            assert!(!op.presents(chain));
            assert!(!op.presents(DDSCAPS_OFFSCREENPLAIN as u32));
        }
        assert!(Operation::Flip.presents(chain));
        assert!(!Operation::Flip.presents(primary));
        assert!(!Operation::Flip.presents(DDSCAPS_FLIP as u32));
    }

    #[test]
    fn nonblocking_calls_and_compositing_bypass_the_limiter() {
        assert!(Operation::Flip.may_wait(0));
        assert!(Operation::Flip.may_wait(DDFLIP_WAIT as u32));
        assert!(!Operation::Flip.may_wait(DDFLIP_DONOTWAIT as u32));
        assert!(Operation::Blt.may_wait(0));
        assert!(Operation::Blt.may_wait(DDBLT_WAIT as u32));
        for flag in [
            DDBLT_DONOTWAIT,
            DDBLT_ASYNC,
            DDBLT_COLORFILL,
            DDBLT_DEPTHFILL,
            DDBLT_KEYSRC,
            DDBLT_KEYDESTOVERRIDE,
            DDBLT_ALPHASRC,
            DDBLT_ALPHADESTCONSTOVERRIDE,
            DDBLT_ALPHAEDGEBLEND,
            DDBLT_ZBUFFER,
            DDBLT_ZBUFFERSRCOVERRIDE,
        ] {
            assert!(!Operation::Blt.may_wait((DDBLT_WAIT | flag) as u32));
        }
        assert!(!Operation::BltFast.may_wait(0));
        assert!(Operation::BltFast.may_wait(DDBLTFAST_WAIT));
        assert!(!Operation::BltFast.may_wait(DDBLTFAST_DONOTWAIT | DDBLTFAST_WAIT));
    }

    /// Just enough of a surface for the callbacks: its vtable and GetCaps.
    #[repr(C)]
    pub(crate) struct FakeSurface {
        vtable: *const [*const c_void; SLOTS],
        caps: u32,
    }

    const SLOTS: usize = size_of::<IDirectDrawSurface7_Vtbl>() / size_of::<usize>();

    impl FakeSurface {
        pub(crate) fn new(caps: i32) -> Box<Self> {
            unsafe extern "system" fn get_caps(this: *mut c_void, caps: *mut DDSCAPS2) -> HRESULT {
                unsafe { (*caps).dwCaps = (*this.cast::<FakeSurface>()).caps };
                HRESULT(0)
            }
            let mut vtable = [std::ptr::null(); SLOTS];
            let slot = offset_of!(IDirectDrawSurface7_Vtbl, GetCaps) / size_of::<usize>();
            vtable[slot] = get_caps as *const c_void;
            Box::new(Self {
                vtable: Box::leak(Box::new(vtable)),
                caps: caps as u32,
            })
        }

        pub(crate) fn as_raw(&self) -> *mut c_void {
            std::ptr::from_ref(self).cast_mut().cast()
        }
    }

    #[test]
    fn a_retry_after_a_busy_display_belongs_to_the_same_frame() {
        const DDERR_SURFACELOST: HRESULT = HRESULT(0x8876_01c2_u32 as i32);
        let chain = FakeSurface::new(DDSCAPS_PRIMARYSURFACE | DDSCAPS_FLIP);
        let plain = FakeSurface::new(DDSCAPS_PRIMARYSURFACE);
        let image = FakeSurface::new(DDSCAPS_OFFSCREENPLAIN);
        let polling = DDFLIP_DONOTWAIT as u32;
        // SAFETY: The callbacks only read the capabilities of these surfaces.
        let next = |surface: &FakeSurface, flags| unsafe {
            attempt(Operation::Flip, surface.as_raw(), null_mut(), flags)
        };
        let flip = |surface: &FakeSurface, flags, result: HRESULT| unsafe {
            let op = Operation::Flip;
            assert_eq!(
                present(op, surface.as_raw(), null_mut(), flags, || result),
                result
            );
        };
        // The DirectX SDK sample calls Flip(NULL, 0) until it succeeds.
        for _ in 0..3 {
            assert_eq!(next(&chain, 0), Attempt::First);
            for _ in 0..5 {
                flip(&chain, 0, DDERR_WASSTILLDRAWING);
                assert_eq!(next(&chain, 0), Attempt::Retry);
            }
            flip(&chain, 0, HRESULT(0));
        }
        // Any other result ends the frame as well.
        flip(&chain, 0, DDERR_WASSTILLDRAWING);
        flip(&chain, 0, DDERR_SURFACELOST);
        assert_eq!(next(&chain, 0), Attempt::First);
        // A game can poll without waiting and then flip for real. Only the
        // waiting call is paced, so it must not pass for a retry.
        flip(&chain, polling, DDERR_WASSTILLDRAWING);
        assert_eq!(next(&chain, polling), Attempt::NotAFrame);
        assert_eq!(next(&chain, 0), Attempt::First);

        // Copies follow the same rule, each surface on its own.
        let copy = |target: &FakeSurface| unsafe {
            attempt(Operation::Blt, target.as_raw(), image.as_raw(), 0)
        };
        let result = unsafe {
            present(Operation::Blt, plain.as_raw(), image.as_raw(), 0, || {
                DDERR_WASSTILLDRAWING
            })
        };
        assert_eq!(result, DDERR_WASSTILLDRAWING);
        assert_eq!(copy(&plain), Attempt::Retry);
        assert_eq!(next(&chain, 0), Attempt::First);
        assert_eq!(copy(&image), Attempt::NotAFrame);
        BUSY.store(null_mut(), Ordering::Relaxed);
    }

    #[test]
    fn directdraw_callbacks_forward_arguments_and_results() {
        unsafe extern "system" fn flip_result(
            _: *mut c_void,
            _: *mut c_void,
            flags: u32,
        ) -> HRESULT {
            HRESULT(flags as i32)
        }
        unsafe extern "system" fn blt_result(
            _: *mut c_void,
            _: *mut RECT,
            _: *mut c_void,
            _: *mut RECT,
            flags: u32,
            fx: *mut DDBLTFX,
        ) -> HRESULT {
            HRESULT((flags ^ fx as u32) as i32)
        }
        unsafe extern "system" fn fast_result(
            _: *mut c_void,
            x: u32,
            y: u32,
            _: *mut c_void,
            _: *mut RECT,
            flags: u32,
        ) -> HRESULT {
            HRESULT((flags ^ x ^ y) as i32)
        }
        let methods = Methods {
            flip: flip_result,
            blt: blt_result,
            fast: fast_result,
        };
        let _methods = TestMethods::new(0, &methods);
        let mut fx = DDBLTFX::default();
        let flags = 0x8800_0020;
        // All three flags include DONOTWAIT, so the callbacks neither
        // inspect a surface nor start a limiter, and the stubs ignore it.
        unsafe {
            assert_eq!(flip::<0>(null_mut(), null_mut(), flags).0 as u32, flags);
            assert_eq!(
                blt::<0>(
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    flags,
                    &mut fx
                )
                .0 as u32,
                flags ^ std::ptr::from_mut(&mut fx) as u32
            );
            assert_eq!(
                fast::<0>(null_mut(), 32, 11, null_mut(), null_mut(), flags).0 as u32,
                flags ^ 32 ^ 11
            );
        }
    }

    #[cfg(feature = "runtime-diagnostics")]
    mod real {
        use super::*;
        use std::ptr::null;
        use windows::Win32::Foundation::HANDLE;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_POPUP,
        };

        struct Window(HWND);

        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0.0) };
            }
        }

        fn fill(surface: &IDirectDrawSurface7, rect: Option<&mut RECT>, color: u32) {
            let mut fx = DDBLTFX {
                dwSize: size_of::<DDBLTFX>() as u32,
                Anonymous5: DDBLTFX_4 { dwFillColor: color },
                ..Default::default()
            };
            unsafe {
                surface.Blt(
                    rect.map_or(null_mut(), std::ptr::from_mut),
                    None,
                    null_mut(),
                    (DDBLT_COLORFILL | DDBLT_WAIT) as u32,
                    &mut fx,
                )
            }
            .unwrap();
        }

        // Read a single byte of a black or white test pixel without assuming
        // a particular desktop pixel size or pitch.
        fn sample(surface: &IDirectDrawSurface7, x: i32, y: i32) -> u8 {
            let mut rect = RECT {
                left: x,
                top: y,
                right: x + 1,
                bottom: y + 1,
            };
            let mut desc = DDSURFACEDESC2 {
                dwSize: size_of::<DDSURFACEDESC2>() as u32,
                ..Default::default()
            };
            unsafe {
                surface
                    .Lock(
                        &mut rect,
                        &mut desc,
                        (DDLOCK_READONLY | DDLOCK_WAIT) as u32,
                        HANDLE::default(),
                    )
                    .unwrap();
                let value = *desc.lpSurface.cast::<u8>();
                surface.Unlock(&mut rect).unwrap();
                value
            }
        }

        // The two raw pointers borrow the matching interface revision of the
        // private source and destination. Only the destination is written.
        unsafe fn copies<const I: usize>(
            surface: &IDirectDrawSurface7,
            dst: *mut c_void,
            src: *mut c_void,
            methods: Methods,
        ) {
            let _methods = TestMethods::new(I, &methods);
            let mut source = RECT {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
            };
            let mut target = RECT {
                left: 3,
                top: 4,
                right: 5,
                bottom: 6,
            };
            let wait = DDBLT_WAIT as u32;
            unsafe {
                assert_eq!(caps(dst), caps(surface.as_raw()));
                assert_eq!(attempt(Operation::Blt, dst, src, wait), Attempt::NotAFrame);
                assert_eq!(
                    attempt(Operation::BltFast, dst, src, DDBLTFAST_WAIT),
                    Attempt::NotAFrame
                );
                let expected = (methods.blt)(dst, &mut target, src, &mut source, wait, null_mut());
                expected.ok().unwrap();
                fill(surface, None, 0);
                assert_eq!(
                    blt::<I>(dst, &mut target, src, &mut source, wait, null_mut()),
                    expected
                );
                assert_eq!(sample(surface, 3, 4), 0xff);
                assert_eq!(sample(surface, 4, 4), 0);

                let expected = (methods.fast)(dst, 5, 1, src, &mut source, DDBLTFAST_WAIT);
                expected.ok().unwrap();
                fill(surface, None, 0);
                assert_eq!(
                    fast::<I>(dst, 5, 1, src, &mut source, DDBLTFAST_WAIT),
                    expected
                );
                assert_eq!(sample(surface, 5, 1), 0xff);
                assert_eq!(sample(surface, 5, 2), 0);

                // Offscreen plain surfaces have no flip chain. Check the
                // native failure without assuming a driver-specific HRESULT.
                let flags = DDFLIP_WAIT as u32;
                let expected = (methods.flip)(dst, null_mut(), flags);
                assert!(expected.is_err());
                assert_eq!(flip::<I>(dst, null_mut(), flags), expected);
            }
        }

        #[test]
        #[ignore = "Requires an interactive Windows DirectDraw runtime"]
        fn offscreen_copies_and_read_only_primary_checks() {
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    windows::core::w!("STATIC").as_ptr(),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    8,
                    8,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            let window = Window(HWND(hwnd));
            let (draw, surface) = unsafe { offscreen(window.0) }.unwrap();
            let source = offscreen_surface(&draw).unwrap();
            let current = unsafe { caps(surface.as_raw()) }.unwrap();
            assert_ne!(current & DDSCAPS_OFFSCREENPLAIN as u32, 0);
            assert!(!Operation::Blt.presents(current));

            fill(&source, None, 0);
            fill(
                &source,
                Some(&mut RECT {
                    left: 1,
                    top: 2,
                    right: 2,
                    bottom: 3,
                }),
                u32::MAX,
            );

            // Borrow a primary for capability checks only. Do not draw to it.
            let mut desc = DDSURFACEDESC2 {
                dwSize: size_of::<DDSURFACEDESC2>() as u32,
                dwFlags: DDSD_CAPS as u32,
                ddsCaps: DDSCAPS2 {
                    dwCaps: DDSCAPS_PRIMARYSURFACE as u32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut primary = None;
            unsafe { draw.CreateSurface(&mut desc, &mut primary, None) }.unwrap();
            let primary = primary.unwrap();

            macro_rules! check_version {
                ($index:literal, $interface:ty) => {{
                    let dst = surface.cast::<$interface>().unwrap();
                    let src = source.cast::<$interface>().unwrap();
                    let primary = primary.cast::<$interface>().unwrap();
                    let vtable = dst.vtable();
                    let classify = |op, from: &$interface, flags| unsafe {
                        attempt(op, primary.as_raw(), from.as_raw(), flags)
                    };
                    for (op, flags) in [
                        (Operation::Blt, 0),
                        (Operation::Blt, DDBLT_WAIT as u32),
                        (Operation::BltFast, DDBLTFAST_WAIT),
                    ] {
                        assert_eq!(classify(op, &src, flags), Attempt::First);
                        assert_eq!(classify(op, &primary, flags), Attempt::NotAFrame);
                    }
                    assert_eq!(
                        classify(Operation::Blt, &src, (DDBLT_WAIT | DDBLT_ALPHASRC) as u32),
                        Attempt::NotAFrame
                    );
                    unsafe {
                        copies::<$index>(
                            &surface,
                            dst.as_raw(),
                            src.as_raw(),
                            Methods {
                                flip: vtable.Flip,
                                blt: vtable.Blt,
                                fast: vtable.BltFast,
                            },
                        );
                    }
                }};
            }
            check_version!(0, IDirectDrawSurface7);
            check_version!(1, IDirectDrawSurface);
            check_version!(2, IDirectDrawSurface2);
            check_version!(3, IDirectDrawSurface3);
            check_version!(4, IDirectDrawSurface4);
        }
    }
}
