//! Reference loader for a cooperating application. The caller chooses its
//! trusted distribution root, never a process, DLL name or registry setting.
use super::*;
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{io, path::Path, ptr::NonNull};

struct Instance<T> {
    table: NonNull<T>,
    context: NonNull<c_void>,
    // The DLL must outlive the table, context, and the worker's join.
    _library: Library,
}
impl<T> Instance<T> {
    /// SAFETY: Only the two v1 table types with a Frames prefix are used.
    /// The path must belong to the host's own trusted distribution.
    unsafe fn open(
        root: &Path,
        file: &str,
        entry: &[u8],
        api: u32,
        ceiling: u32,
    ) -> io::Result<Self> {
        let path = root.join("graphics").join(ARCH).join(file);
        if !path.is_absolute() || !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other(
                "Expected a trusted absolute graphics DLL path",
            ));
        }
        // SAFETY: Callers select a fixed name in their own package. All
        // static dependencies of these native DLLs are Windows components.
        let library = unsafe { Library::load_with_flags(&path, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(io::Error::other)?;
        let raw = unsafe {
            let get = library
                .get::<unsafe extern "C" fn() -> *const T>(entry)
                .map_err(io::Error::other)?;
            get()
        };
        let table =
            NonNull::new(raw.cast_mut()).ok_or_else(|| io::Error::other("Missing API table"))?;
        // SAFETY: Check the table size before accessing its functions.
        if unsafe { *raw.cast::<u32>() } as usize != size_of::<T>() {
            return Err(io::Error::other("Incompatible ButterCap graphics DLL"));
        }
        let frames = unsafe { &*raw.cast::<Frames>() };
        let context = NonNull::new((frames.create)(api, ceiling))
            .ok_or_else(|| io::Error::other("Could not start ButterCap for this API and rate"))?;
        Ok(Self {
            table,
            context,
            _library: library,
        })
    }

    fn frames(&self) -> &Frames {
        // SAFETY: The checked ABI starts with Frames and the DLL is still live.
        unsafe { self.table.cast::<Frames>().as_ref() }
    }

    fn reset(&mut self) {
        // SAFETY: Exclusive access, and the context comes from this table.
        unsafe { (self.frames().reset)(self.context.as_ptr()) }
    }

    fn last_limit(&self) -> u32 {
        // SAFETY: The context is live, with no concurrent presentation.
        unsafe { (self.frames().last_limit)(self.context.as_ptr()) }
    }
}

impl<T> Drop for Instance<T> {
    fn drop(&mut self) {
        // SAFETY: This is the unique owner. Stop all work before unloading.
        unsafe { (self.frames().destroy)(self.context.as_ptr()) }
    }
}

pub struct DirectX(Instance<DirectXApi>);
pub struct OpenGl(Instance<OpenGlApi>);

impl DirectX {
    /// # Safety
    /// The absolute root must be the trusted application package containing
    /// the matching ButterCap DLL. Open and drop outside the loader lock.
    pub unsafe fn open(root: &Path, api: u32, ceiling: u32) -> io::Result<Self> {
        unsafe { Instance::open(root, DX_FILE, b"bc_directx_v1\0", api, ceiling).map(Self) }
    }

    pub fn reset(&mut self) {
        self.0.reset();
    }
    pub fn last_limit(&self) -> u32 {
        self.0.last_limit()
    }

    /// # Safety
    /// Lend a live IDirect3DDevice9 and valid native Present arguments.
    pub unsafe fn present9(
        &mut self,
        device: Handle,
        source: Data,
        destination: Data,
        window: Handle,
        dirty: Data,
    ) -> i32 {
        unsafe {
            (self.0.table.as_ref().present9)(
                self.0.context.as_ptr(),
                device,
                source,
                destination,
                window,
                dirty,
            )
        }
    }

    /// # Safety
    /// Lend a live IDXGISwapChain for the duration of the operation.
    pub unsafe fn present(&mut self, chain: Handle, sync: u32, flags: u32) -> i32 {
        unsafe { (self.0.table.as_ref().present)(self.0.context.as_ptr(), chain, sync, flags) }
    }

    /// # Safety
    /// Lend an IDXGISwapChain1 and a valid DXGI_PRESENT_PARAMETERS including
    /// the storage to which its rectangle and scroll members refer.
    pub unsafe fn present1(&mut self, chain: Handle, sync: u32, flags: u32, params: Data) -> i32 {
        unsafe {
            (self.0.table.as_ref().present1)(self.0.context.as_ptr(), chain, sync, flags, params)
        }
    }
}

impl OpenGl {
    /// # Safety
    /// The absolute root must be the trusted application package containing
    /// the matching ButterCap DLL. Open and drop outside the loader lock.
    pub unsafe fn open(root: &Path, ceiling: u32) -> io::Result<Self> {
        unsafe { Instance::open(root, GL_FILE, b"bc_opengl_v1\0", 13, ceiling).map(Self) }
    }

    pub fn reset(&mut self) {
        self.0.reset();
    }
    pub fn last_limit(&self) -> u32 {
        self.0.last_limit()
    }

    /// # Safety
    /// Supply a live HDC with the intended WGL context current on this thread.
    pub unsafe fn swap_buffers(&mut self, dc: Handle) -> io::Result<()> {
        // Capture the Win32 error immediately after the call.
        if unsafe { (self.0.table.as_ref().swap_buffers)(self.0.context.as_ptr(), dc) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
