# Integrating ButterCap

For pre-input pacing with Reflex, XeLL or Anti-Lag 2, or to report a frame generation ratio, see [Input timing and generated frames](Latency.md). Use one pacing point per real frame.

Use this guide for an application whose render loop you control. For existing compatible games see **Add a game** in the user guide. Use one limiter per render loop. Enabling both the SDK and the Vulkan layer can cause double pacing.

## Native presentation DLLs for x86 and x64

The Windows ZIP contains `graphics/x64` and `graphics/x86`. Match the **process architecture**. Use the `ButterCapDirectX.dll` or `ButterCapOpenGL.dll` supplied with the same version of `sdk/buttercap_graphics.h`. Import libraries are in `sdk/x64` and `sdk/x86`. The DLLs use the C calling convention, including on 32-bit Windows.

The renderer loads the DLL itself from its own trusted distribution. It keeps the DLL loaded until all contexts are destroyed. An integration can use the matching import library, or it can resolve the one versioned table export from the absolute location it owns. Merely loading a DLL does not enable a cap.

| Render loop | Table export | API value | Presentation operation |
| --- | --- | ---: | --- |
| Direct3D 9 | `bc_directx_v1` | 9 | `present9` with the host's IDirect3DDevice9 |
| Direct3D 10, 11, 12 | `bc_directx_v1` | 10, 11 or 12 | `present` with IDXGISwapChain or `present1` with IDXGISwapChain1 and valid parameters |
| Windows OpenGL | `bc_opengl_v1` | 13 | `swap_buffers` with the HDC of the current WGL context |

Choose the main window explicitly. Create one context with `frames.create(api, local_ceiling)`. Check the returned table size, and handle initialization failure. A zero local ceiling permits an uncapped renderer when disconnected. The renderer can continue its ordinary presentation path with a null context. Each presentation function takes a borrowed graphics object and returns the original HRESULT or BOOL. DXGI test and nonblocking requests skip pacing. The OpenGL function skips the wait for a DC that is not current. These functions are for Win32 graphics and do not represent EGL or a translation layer.

For example, in a C or C++ host that owns an IDXGISwapChain, link the DirectX import library and include the supplied header. The following is a call-site example for a Direct3D 11 application.

```c
const bc_directx_api_v1 *dx = bc_directx_v1();
if (!dx || dx->frames.table_bytes != sizeof(*dx)) return;
bc_context *clock = dx->frames.create(BC_D3D11, 0);
while (render_next_frame()) {
    int32_t result = dx->present(clock, swap_chain, sync_interval, present_flags);
    if (result < 0) break;
}
dx->frames.destroy(clock);
```

A Windows OpenGL application can use `bc_opengl_v1()`, `frames.create(BC_OPENGL, 0)` and `swap_buffers(clock, dc)`. Keep the WGL context current. Check the BOOL result and capture the Windows error immediately on failure.

When the host calls the presentation function it must **not present the same frame a second time**. If an engine already owns that operation and offers an explicit callback instead, use just `frames.wait` there. This returns the current effective milli-FPS. The `frames.last_limit` query reads the last effective value without waiting. Use `frames.reset` after a pause, resize, device recreation or handoff. The reset clears the last value until the next wait. Use `frames.destroy` outside library initialization, with no other calls in flight.

For a complete Rust host see `crates/present/src/host.rs` and `crates/orbit`. Enable the `load` feature on `buttercap-present`. The loader looks only for the matching, named DLL under the host's trusted absolute package root. The renderer probes in `crates/graphics-test/src/graphics.rs` exercise all five APIs.

## Godot extension

Project owners can use the Godot ZIP directly with a Windows Godot 4.5 project. Both DLLs implement the official GDExtension entry point in addition to their presentation table. Only the DLL matching the current rendering driver activates. The callback paces the engine main loop. The plug-in does not call the presentation adapter a second time. See [Godot setup](Godot.md).

## Rust

Add `buttercap-limiter` as a path dependency on `crates/limiter` from the source tree. Keep the sibling `crates/ipc` and `crates/present` crates in place. Build for Windows with the MSVC toolchain.

```toml
[dependencies]
buttercap-limiter = { path = "../ButterCap/crates/limiter" }
```

Create a limiter once, outside the rendering loop. Call `wait` once immediately before every real presentation, after preparing or submitting the frame.

```rust
use buttercap_limiter::Limiter;
use std::io;

fn run(mut render: impl FnMut() -> bool, mut present: impl FnMut()) -> io::Result<()> {
    let mut limiter = Limiter::new(0)?;
    while render() {
        let _effective_milli_fps = limiter.wait();
        present();
    }
    Ok(())
}
```

A ceiling of zero means the application has no private ceiling. A value of `144_000` keeps a 144 FPS maximum even if the controller is closed. Rates are unsigned thousandths of one frame per second. Valid nonzero values are `10_000` through `1_000_000`. For 59.94 FPS use `59_940`. When both limits are enabled, the smaller rate wins. The return value is the effective **requested ceiling**, independent of achieved throughput.

Use one limiter per independently paced loop. Do not call it for test presents, auxiliary views, hidden windows or abandoned frames. Call `limiter.reset()` immediately after a deliberate pause, device reset or resize and before the next wait. The following frame starts a new schedule without waiting. Drop the limiter on a normal application thread after presentation has stopped. Its worker exits and releases its handles.

This route embeds the limiter directly. Orbit demonstrates the dynamically loaded graphics DLLs instead.

## Native ABI for other languages

The Windows portable ZIP includes the Rust-built x64 `ButterCapNative.dll` in the app folder and `sdk/buttercap.h` and `sdk/ButterCapNative.lib` in the SDK folder. The header contains declarations for callers. Link against the import library and ship the DLL alongside your x64 executable, or load the known local library through a language’s FFI. All functions use the Windows C calling convention. Treat the context as an opaque pointer.

| Export | Behavior |
| --- | --- |
| `fp_create(uint32_t local_ceiling)` | Returns an owned opaque context, or null if initialization fails or the rate is invalid. |
| `fp_wait(context)` | Waits before presentation and returns the effective milli-FPS as a 32-bit unsigned integer. Returns zero for a null pointer. |
| `fp_reset(context)` | Discards the pending deadline and old sample baseline. A null pointer is allowed. |
| `fp_destroy(context)` | Stops the worker and frees the context. A null pointer is allowed. |

Create and destroy outside DLL initialization and shutdown callbacks. Keep the DLL loaded until all its contexts have been destroyed. Do not share a context between concurrent callers, free it twice or reuse its pointer after destruction. The same DLL must own creation and destruction. A controller connection is optional.

## Connection and measurement

Start ButterCap under the same user, Windows session and elevation. A connected render loop appears in the application selector. The UI associates the executable path with a saved profile. Each context has a separate sample history. The first complete interval after a new request establishes a measurement for the new budget. If the controller exits, its request is released and the app’s own ceiling remains.

The integration reports elapsed CPU time between releases and time spent in each wait. It does not provide GPU completion or display timing. A slow render, VSync, another limiter, presentation blocking and operating-system scheduling can all lower the achieved rate.

The project is MIT licensed. Retain the appropriate license and third-party notices if redistributing its components.
