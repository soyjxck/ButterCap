# ButterCap design

The Windows controller sends a rate and receives frame intervals from a participating renderer, the Godot extension, the standalone Vulkan layer or the SDK. Engine startup options are a separate launch-only feature. They produce no ButterCap samples.

## Source map

| Rust package | Responsibility |
| --- | --- |
| `crates/app` | Windows desktop and dialogs using the [GPUI fork](https://github.com/soyjxck/gpui/releases/tag/v0.3.0-hibiki.1) with the Direct3D 11 backend, DirectWrite text and an elapsed-time graph |
| `crates/appearance` | Shared Butter Yellow, Dark and Light palettes, portable preference storage, Orbit notifications and startup error dialogs |
| `crates/controller` | Exact rate parsing, portable profiles, game image inspection, launch requests and selected-process runtime hook loading |
| `crates/limiter` | Deadline arithmetic, Windows waits, Rust SDK, presentation contexts and Godot callbacks |
| `crates/ipc` | Client and host workers, Windows identity checks, binary protocol, samples and CSV |
| `crates/present` | Versioned C ABI tables and Rust loader for participating applications |
| `crates/directx` | Direct3D 9 and DXGI presentation DLL, including the Direct3D 12 Godot entry point |
| `crates/opengl` | Windows OpenGL presentation DLL and OpenGL Godot entry point |
| `crates/dxgi-proxy` | Launch-time `dxgi.dll` proxy, system-export forwarding and runtime Direct3D 8/9, DXGI and OpenGL presentation detours |
| `crates/vulkan` | Standalone, launch-scoped Vulkan layer built for x86 and x64 |
| `crates/addon` | Optional legacy ReShade adapter for existing installations |
| `crates/native` | Rust DLL exposing four functions for languages with a C ABI |
| `crates/orbit` | Direct3D 11 and OpenGL demo using the same DLLs as external hosts |
| `crates/graphics-test` | Vulkan renderer and opt-in Direct3D and OpenGL renderers with independent clocks |
| `xtask` | Windows builds, SDK and graphics checks, desktop verification, notices and ZIPs |

## Desktop structure

The GPUI view in `crates/app/src/ui.rs` owns focus, shortcuts and window updates. Its child modules draw the dashboard and edit the limit. Individual panels live in `dialogs/`, and `picker/` handles navigation, file operations and keyboard input. The controller owns the active profile, capture history and Orbit process. Only the optional Windows file dialog needs a native owner handle.

## Rate and timing

All rates are unsigned integer milli-FPS. Zero disables one source of limiting. The effective rate is the smaller nonzero value of the app ceiling and controller request. With neither enabled the renderer can continue immediately. Disconnected, uncapped clients skip frame timing entirely.

One schedule owns an absolute deadline in performance-counter ticks. At a counter frequency of `H` and a rate of `R` milli-FPS, a period is `H × 1000 / R` ticks. The integer quotient advances the clock and a carried remainder supplies fractional ticks. This prevents systematic drift from rounding, including at 59.94 FPS. A new target or reset releases the first frame immediately.

The scheduler preserves phase through wake-up errors up to one eighth of a period at 240 FPS and below, or half a period above 240 FPS. Both thresholds are capped at 1 ms. After a larger miss it rebases on the actual release. A private high-resolution Windows timer handles most of the wait. Below a 2 ms period the final spin can grow from 250 to about 556 microseconds. A restricted host can fall back to sleeping. ButterCap leaves process priority, global timer resolution and driver profiles unchanged.

## Game integration

### DirectX and OpenGL

**DX / OpenGL** starts the selected EXE without extra arguments or graphics environment settings. It can also receive data from an already integrated application started independently. That integration mode does not attach a DLL. The separate **Runtime hook** mode can load a ButterCap hook into the exact process the user selects in Running games. The viewer button opens the packaged integration DLL directory for the selected process architecture.

The renderer chooses its main surface and loads the matching x86 or x64 library. The [native ABI](Integration.md) exposes a versioned table with a byte count and per-loop contexts. Orbit uses the same loader and DLLs. The application creates the context outside DLL initialization, passes borrowed graphics objects on the rendering thread, resets after interruptions and destroys the context before unloading. Separate contexts have independent deadlines and worker lifetimes.

For Direct3D 9 the DLL waits before the device's `Present`. Direct3D 10–12 use DXGI `Present` or `Present1`. DXGI tests and nonblocking requests skip the wait. For desktop OpenGL the DLL checks the current WGL device context before waiting and calling `SwapBuffers`. Each adapter forwards the original presentation result. Applications with a frame callback that already owns presentation can use the separate wait function once per frame.

The same DLLs expose [Godot 4.5 extension entry points](Godot.md). Both descriptors can coexist. Only the matching rendering driver can start a client, and editor and headless instances skip pacing. The Godot callback runs after main-loop processing. Its interval can differ from presentation time, so the controller labels it separately. None of these measurements represent display scanout.

### Managed DXGI proxy

The optional proxy is installed only for the selected executable and only while
that executable is not running. The controller keeps an original `dxgi.dll`
under a clearly named backup and writes a small ownership manifest beside it.
The manifest records the installed file digest and the digest of any original backup. A later build can verify the installation without an identical package. Removal preserves third-party replacements and modified backups. Recognized legacy files without digests are retained under separate names when they differ from the package.

At process startup the proxy loads the system DXGI module by full system path
and forwards the current export surface. A worker created after `DllMain`
creates a throwaway D3D11 swap chain (WARP first) to find the system
`IDXGISwapChain::Present` and `Present1` addresses, then MinHook detours those
addresses in the same process. The detour skips `DXGI_PRESENT_TEST` and
`DO_NOT_WAIT`, avoids double pacing when DXGI nests the two methods, and calls
the existing `Limiter` before the original method. The proxy is pinned for the
life of the game because removing a live detour is unsafe. It reports as the
separate `DxgiProxy` source over the existing local pipe.

This path supports x86 and x64 DXGI applications on this build, but only
Direct3D 10–12 code paths that actually use DXGI swap-chain Present. It cannot
cover Direct3D 9, OpenGL, Vulkan, absolute loads, custom presentation paths or
anti-cheat-compatible guarantees. The timing graph remains CPU-side and ends
at the intercepted Present call.

### Runtime graphics hook

The runtime mode either starts the selected image or attaches to a user-selected
visible process. Before loading the hook, the controller checks the PID's full
image path, architecture and the matching hook file. It follows the GlassCap
technique of calling LoadLibraryW with CreateRemoteThread. The controller
allocates one UTF-16 hook path with VirtualAllocEx, copies it with
WriteProcessMemory, waits for the remote load thread, and frees the path only
after the thread exits. For a 32-bit target, the x64 controller passes the
selected image path and PID to the bundled x86 helper. That helper checks the
PID's image path and architecture before loading the hook.

The injected DLL reports its presentation source on the existing local pipe.
Its worker loads system DXGI by full path, probes the same Present methods as
the proxy, installs MinHook detours and uses the existing deadline limiter. The
DLL is pinned for the lifetime of the game. For an x86 target, the x64
controller delegates the same operation to the bundled x86 helper. Both
processes validate the selected PID and matching hook architecture. The path
requires a trusted process that accepts remote threads and has no anti-cheat
compatibility guarantee.

The same injected DLL also probes Direct3D 8. It creates a small throwaway
`IDirect3DDevice8`, reads the device's `Present` and `EndScene` entries and
hooks those returned code addresses directly. This is intentional: legacy D3D8
implementations may dispatch through a runtime or driver module rather than
the system `d3d8.dll` image. The limiter prefers the outer device `Present`.
It falls back to `EndScene` before the first presentation or after a second
without one. The first `Present` following a paced scene reuses that wait,
even if the wait lasted several milliseconds. Both callbacks report as
`D3d8Injection`.

The same runtime-only branch probes a temporary Direct3D 9 device and its
default swap chain, then detours the returned `Present` methods. A separate
Direct3D 9Ex probe locates `PresentEx`. OpenGL uses the system GDI
`SwapBuffers` and OpenGL `wglSwapLayerBuffers` functions. The detours check
the current WGL DC and pace only swaps for that context. D3D9 and OpenGL use
distinct `D3d9Injection` and `OpenGlInjection` telemetry sources. These hooks
cover standard Windows D3D9 and desktop WGL presentation paths. A separate
[DirectDraw path](DirectDraw.md) checks for synchronous flips or qualifying
blits to a primary surface. Older Direct3D, EGL, custom implementations and
translation layers can bypass the timing callbacks.

### Standalone Vulkan layer

The controller reads the selected EXE’s DOS and PE headers to distinguish x86 and x64. For a Vulkan launch, **Launch game** rechecks the image, matches the packaged DLL architecture and verifies the fixed manifest text before starting the selected program. It uses a Windows command object with the game directory as its working directory. Opening settings cannot start the stored EXE. This Vulkan path does not inject a library or edit driver profiles. The separate runtime hook mode can load its DLL into an explicitly selected running PID.

For **Live Vulkan**, the controller prepends the private manifest directory to the child’s `VK_ADD_LAYER_PATH`, or to its existing `VK_LAYER_PATH` when that takes precedence. The loader receives the layer name through `VK_LOADER_LAYERS_ENABLE`. A separate value identifies the selected image. These process-specific settings leave the system and the parent environment unchanged. A child of the game can inherit the settings, so the layer checks its actual image path before starting the limiter. A helper with a different path forwards calls without opening an IPC session.

The DLL negotiates [Vulkan loader layer interface version 2](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderLayerInterface.md) using the public [loader definitions](https://github.com/KhronosGroup/Vulkan-Headers/blob/main/include/vulkan/vk_layer.h). It follows the instance and device creation chains, keeps downstream entry points by dispatch key and forwards unknown commands. Unsupported swapchain functions remain unavailable. The layer never substitutes queue, present or synchronization objects.

The limiter waits once immediately before `vkQueuePresentKHR`. The original present arguments and downstream return status pass through unchanged. The largest swapchain in the batch is preferred and a tie keeps the active one. A smaller surface can take over after a one-second pause. Surface selection has its own short lock, so a larger window can take over during a preview’s wait. A concurrent presentation skips a busy timer and leaves the deadline reset pending for the new surface. The final participating device destroys its client and joins the IPC worker before the layer unloads.

The Vulkan loader performs discovery for normal, non-elevated launches. A launcher that changes process, a renderer other than Vulkan, incompatible layer configuration or a title that forbids layers can prevent the connection. A **Live** status requires received samples.

### Game options

The controller builds arguments from a fixed list of supported engine switches and a validated numeric rate. There is no shell or arbitrary console input. Godot’s startup cap needs a whole number. The Unreal option uses a quoted numeric `t.MaxFPS` command. These modes send no layer settings. They have no way to confirm that the game honored the request and never display synthetic measurements. A change applies at the next launch, even if the controller closes and reopens.

### Previous integrations

The runtime and optional ReShade adapters share API 21 registration and primary-window selection. When a game-local ReShade proxy is already loaded, the runtime uses one presentation event and skips independent device probes, including when the host refuses registration. Vulkan uses its own layer. Without ReShade, the runtime waits for a second DXGI callback before choosing DXGI and gives a directly observed presentation API priority over driver-generated DXGI callbacks. This avoids charging the same frame twice across threads.

The portable package includes both optional adapters under `addons`. They report over the same pipe. The controller detects a ButterCap add-on beside the game and avoids starting a second limiter. Custom locations cannot be detected reliably.

## Local communication

A local named pipe is scoped to the Windows session and supports up to 63 concurrent connections. Remote clients are rejected. Both sides check the peer’s session, account SID and elevation. The controller obtains the executable’s image path from Windows using the peer process ID. It never accepts a path or executable command over the pipe. These checks do not establish trust between arbitrary programs running as the same user.

A bounded queue carries up to 512 samples from the rendering thread to a worker. A full queue counts dropped samples instead of blocking presentation. A connected worker sends a batch roughly every 100 ms, waits for the reply and publishes the rate and a local connection counter in one atomic write. The limiter starts a fresh interval when the counter changes, even if the rate stays the same. On a failed exchange or a one-second I/O timeout the worker clears the remote request and retries. Shutdown signals the workers and drains pending I/O before handles or code are released.

**Clear history** discards a report that may already be in transit, the batch queued behind it and the next interval that could span the reset. The graph can stay empty for a few tenths of a second while new intervals arrive.

Startup progress travels on a separate one-way connection with the same peer checks. Each `FPR2` message contains five little-endian 32-bit words. The first two are the tag and a known runtime status code. The three reserved words must be zero. These messages never create a frame session or acknowledge a rate. The renderer releases the status connection when pacing begins and can reopen it if presentations become nonblocking.

All wire fields are little-endian 32-bit integers. Reports begin with five fields and have at most 512 pairs of interval and wait microseconds.

| Word | Meaning |
| --- | --- |
| 0 | ASCII `FPP2` or `FPF2` for SDK, `FPG2` for presentation DLLs, `FPA2` for layer and plug-in clients, or `FP11` and `FP12` for DXGI observations |
| 1 | Local ceiling for `FPP2`, multiplier and ceiling for `FPF2`, packed API and ceiling for `FPG2`, source ID for `FPA2`, or packed source, observation and ceiling for `FP11` and `FP12` |
| 2 | Acknowledged controller request in milli-FPS |
| 3 | Sample count |
| 4 | Dropped sample count since the previous packet |

`FPG2` carries the graphics API in the upper eight bits and the local ceiling in the lower 24 bits. API values 9–12 denote the Direct3D versions and 13 denotes OpenGL. `FPA2` uses 9–14 for legacy add-ons including Vulkan, 15 for the standalone Vulkan layer, 24 for the Godot Direct3D 12 callback, 25 for the Godot OpenGL callback, 26 for the managed DXGI proxy, 27 for runtime DXGI injection, 28 for runtime Direct3D 8, 29 for runtime Direct3D 9, 30 for runtime OpenGL and 31 for DirectDraw. The controller rejects unknown source identifiers and invalid ceilings.

`FPF2` is an optional [SDK report](Latency.md) with the known output multiplier (1–8) in the high byte and a base FPS ceiling in the remaining 24 bits. Unknown factors keep the original `FPP2` format. The host applies the reported multiplier or the profile fallback once, before sending the base limit. Every fresh multiplier starts a separate timing window.

`FP11` and `FP12` identify a confirmed Direct3D 11 or 12 device. Bits 27–31 carry the source ID, bits 23–26 the reported multiplier (0–8), and bits 22, 21 and 20 indicate dynamic generation, low latency and game sleep respectively. The low 20 bits hold the local ceiling, which must be zero except for a matching presentation DLL. The host rejects mismatched renderer and source combinations. A zero multiplier means unavailable. Clients without a known device retain the original packet format. Use the controller from the same build for the new reports.

Auto is scoped to a game profile. DXGI runtime, DXGI proxy and Vulkan layer sessions use a multiplier of one in Auto to avoid counting generated frames twice. For base-frame integrations a live report takes precedence over a renderer-specific Smooth Motion hint. Manual mode uses the saved multiplier. An explicit SDK multiplier takes precedence in both modes. A transient decrease must persist for three reports before the base cap increases.

The reply is `FPP2` followed by the requested rate. Each connection or rate change gets a new local generation. The worker omits samples and overflow counts from earlier generations. The controller starts a fresh history when the acknowledged request changes. Existing `FPP2` clients and saved profiles remain supported. Profiles can now include a launcher path and a default output multiplier.

## Dashboard and storage

The Running games panel combines authenticated local client sessions, launches owned by the controller and Steam's per-user app status. A worker polls Steam independently of rendering and caches manifest data. A folder match can label a row or suggest a single saved profile. A matching folder never authorizes a cap. The IPC host still identifies the client and matches its full image path.

The worker refreshes suggestions when the foreground window changes. Known engine window classes and installation markers help identify games. A focused window may appear before its rendering session connects. Manual selection takes priority until foreground changes. Ambiguous launcher mappings keep the individual process rows.

An explicitly created Windows shortcut passes a profile identifier to the same portable controller. ButterCap derives it from the saved executable path and launch mode, then looks up the current rate and multiplier. The identifier is a lookup key only. The normal image and launch checks still apply. The shortcut accepts no game path or arbitrary command arguments.

Attach and Detach operate on the session ID, which uniquely identifies a connection for the lifetime of the host. A detached session returns a zero request on its next exchange and discards incoming samples. Its profile remains available to other sessions. Reattaching clears the graph and resumes the current profile. New connections start attached. This uses the existing wire format and profile schema.

The controller maintains a chronological window spanning ten seconds and retains the complete interval covering its left edge. Storage is bounded at 12,000 samples. The graph positions samples by elapsed time, and the y-axis includes the effective frame budget and the largest interval. Statistics and CSV use the same immutable snapshot. The 99th percentile uses nearest rank, and jitter is the population standard deviation. A gap in reporting of at least 1.2 seconds marks data as stale. On new data the stale history is cleared and the first interval spanning the gap is discarded.

Profiles use the full executable path with Windows ordinal case-insensitive comparison, slash normalization and support for the extended drive prefix. The app saves through a temporary file and a same-directory replacement. An unsupported or unreadable document is preserved. Existing profiles without a launch mode use Live Vulkan. The optional `OrbitOpenGL` flag defaults to false for Direct3D 11. Both demo renderers share the same executable profile. Forgetting a profile releases a connected limit and never removes files from a game folder.
