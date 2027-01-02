# Testing ButterCap

The project separates deterministic tests from short Windows integration checks. Run them from the repository root in a normal, interactive Windows desktop session. Close any existing ButterCap controller first. Use a quiet machine for timing checks. These short functional checks use bounded workloads. They do not measure maximum GPU throughput.

## Local checks

### Update UI check

On 30 December 2026, the update flow was exercised through the real Guide controls in a disposable Windows x64 package. A verification-only build used an isolated local pipe and a local HTTP release fixture. The UI checked for a newer release, downloaded and verified its ZIP, installed it through the helper, and restarted. All 30 installed package files matched the fixture, the saved profile remained intact, and the backup executable matched the original build. The restarted window responded to input. This covers the local fixture, not a live GitHub release or every interruption point.

A subsequent run used a ZIP signed with the ButterCap release key and served the detached signature from the same local fixture. The app downloaded and verified both files through the Guide, installed all 30 files, preserved the profile and original executable backup, and restarted successfully. The restarted app responded to input. A separate verifier test accepted a valid signature and rejected a changed payload, an altered signature and a truncated signature. GitHub delivery and a published signed release were not exercised.

```powershell
cargo fmt --all -- --check
cargo xtask test
cargo xtask proxy-smoke
```

The Windows workflow also runs `cargo xtask proxy-smoke`. It installs the managed DXGI proxy beside a disposable copy of the project's Direct3D 11 renderer in `artifacts/verification`. The renderer uses Windows software rendering (WARP). The check compares live FPS with the renderer's own clock at 30 FPS, 20.5 FPS and with the limit off, then checks removal. Close any running ButterCap controller before running it locally.

`cargo xtask test` runs the workspace tests one thread at a time, including the checks that need the local pipe. It also builds the x64 Rust DLL, loads it into the test process and calls the public SDK functions. The [Windows workflow](../.github/workflows/ci.yml) runs formatting, this suite and the x86 presentation, IPC and limiter tests on pushes and pull requests. Release builds require the same checks.

- Exact integer and fractional deadlines, wake-up errors, stall rebasing, resets, local ceilings and interval conversion.
- Full-path profiles, case and separator matching, migration of the version 1 JSON file, bad rates and preservation of unrecognized files.
- Game image identification, launch modes, supported arguments, missing layer files and preservation of the child’s existing Vulkan settings.
- Managed DXGI proxy installation, update, removal, interruption recovery and protection of third-party replacements. Controller tests use temporary game folders and stand-in DLL files. The [compatibility checks](#reshade-checks) exercise the packaged proxy with test renderers.
- Native DLL table size, supported API values, invalid graphics objects and the DXGI decision to skip test and nonblocking presents.
- Direct3D 8 callback selection with simulated wait times and Direct3D 9 swap-chain argument forwarding through a local test function.
- Rollback after a read-only file interrupts an update, including retry after a changed file becomes writable.
- Runtime package path and architecture checks, graphics callback selection, and startup status messages. A successful controller test alone does not verify a game's graphics integration.
- Vulkan loader negotiation and dispatch, surface selection and primary-chain handoff. The optional ReShade runtime checks run separately.
- Packet layout and validation, overflow across cap changes, ten-second history at capacity, statistics and CSV.
- [DirectDraw](DirectDraw.md) presentation filtering and callback arguments. The real Windows surface test requires the optional `runtime-diagnostics` feature and is outside the default suite.
- Frame generation reports, fallback multipliers, stale sample rejection and correction for changes in generation mode. The Auto tests simulate changing driver readings over a real pipe, use a synthetic Smooth Motion preference, and check manual overrides and profile persistence. They do not require a particular GPU.
- Portable settings, the 32 language dictionaries, four XInput slots, Windows.Gaming.Input and Sony mappings, disconnection and repeat handling, launcher mappings, foreground selection and refusal of protected integrations. Simulated input cannot validate hardware layouts or Bluetooth connections.
- Windows shortcut creation and readback, profile changes and invalidated launch modes.
- MSVC C++17 builds and runs `sdk/tests/latency.cpp` against the C++ latency header. Test doubles cover vendor selection, the Reflex threshold and generation changes without requiring a GPU.
- Saved launch methods, selection between two processes with the same executable and frozen CSV export after disconnection.
- Simulated pointer and keyboard input through GPUI with DirectWrite text and accessibility checks. The tests send events to a test window and leave the Windows cursor and keyboard alone.
- An actual Windows pipe listener, SDK and add-on clients, controller restart, a stalled handshake and cleanup.
- SDK requests above and below a local 60 FPS ceiling, a pre-input callback through the public DLL, changes between 3×, disabled and manual frame generation, and release of the remote limit when the host closes.

For just the Rust tests without exclusive use of the pipe, use `cargo test --workspace --locked --release --target x86_64-pc-windows-msvc -- --test-threads=1`. The endpoint-dependent checks are explicitly marked ignored for this command.

## Real-game injection check

The runtime DXGI hook was exercised with a private copy of Caravan SandWitch. ButterCap launched the copied x64 rendering EXE, injected the matching hook into that exact PID, received the DXGI injection session, and changed the live request through 30 FPS, 20.5 FPS, Off and 30 FPS again. The measured rates were 30.002, 20.501, 60.822 and 29.994 FPS with zero dropped intervals. No ButterCap file was placed in the game directory; the private copy was discarded after the run.

This validates CPU-side Present pacing for that game build. It does not establish compatibility with every Direct3D title or measure display scanout.

The 32-bit route was also exercised with a private x86 Direct3D 11 graphics process. The x64 controller started `ButterCapInjector32.exe`, the helper loaded the x86 DXGI hook into the selected PID, and the session reported eight samples at 29.973 FPS. The temporary process and package were removed after the run.

The legacy path was exercised with a private copy of the real 32-bit *Ys The Oath in Felghana* executable, which imports Direct3D 8. The x64 controller started the bundled x86 helper, the helper loaded the hook into that selected PID, and the process published a `Direct3D 8 injection` session. At a 30 FPS request it reported 41 samples at 15.988 FPS with a 31.501 ms mean limiter wait; the game's own render loop stayed below the ceiling, so this check confirms D3D8 interception and active pacing rather than promising a 30 FPS output for that title. The installed game directory was not modified.

### Installed games at 30 FPS

These short runs used 32-bit games and a build with diagnostic logging enabled. Each row identifies the graphics API ButterCap reported during that run. Dropped intervals count missing telemetry samples. The measurements cover about two seconds of CPU frame timing per run.

| Game | Reported API | Intervals | FPS | Mean limiter wait | Dropped intervals |
| --- | --- | ---: | ---: | ---: | ---: |
| Ys The Oath in Felghana (DX9 executable) | Direct3D 9 | 61 | 30.000 | 6.415 ms | 0 |
| STAR WARS Republic Commando (default renderer, main menu) | Direct3D 8 | 60 | 30.000 | 32.421 ms | 0 |
| STAR WARS Republic Commando (installed OpenGL renderer) | OpenGL | 62 | 29.915 | 32.087 ms | 0 |

The Ys run launched the DX9 executable directly. Steam launched Republic Commando (App ID 6000). The OpenGL run temporarily changed the renderer for startup. Both game configuration files matched their original hashes immediately after restoration. The test controller cleared the temporary request and exited. The game runs did not independently measure the rate after release.

The Steam runs used a separate test tool. The desktop app's **Runtime hook** mode still expects the selected executable to render the game itself. A launcher that hands off to a different process can leave ButterCap waiting for frames.

## Standalone integration checks

```powershell
cargo xtask graphics
cargo xtask desktop
```

Both commands are independent of ReShade and installed games. The full run needs Direct3D 9–12, desktop OpenGL and a Vulkan loader with working drivers for both architectures. A normal interactive user session is required. Rendering windows are small and time-limited.

**Graphics.** `cargo xtask graphics` covers six graphics APIs in x64 and x86 processes. The native renderer opts in to the cooperative DLLs explicitly. It uses device `Present` for Direct3D 9, DXGI `Present` for Direct3D 10 and 12, DXGI `Present1` for Direct3D 11 and Windows `SwapBuffers` for OpenGL. The Vulkan renderer uses the standard loader layer. These checks use private renderers and leave managed installation and removal untested.

Every test uses a fresh directory. The test host uses the desktop controller’s executable inspection and launch mode. An extra test-only argument enables the native renderer’s own integration. The controller never sends that argument to a game. The test checks that each renderer directory contains only its EXE and its own interval log. System layer registration and driver settings remain untouched.

The test checks the process ID, executable path, expected graphics source, single live session and an initial zero wait. It then switches from off to 30 FPS, to 20.5 FPS and back to off. At both caps it requires a positive limiter wait, no drops and a measured rate above 75% and at most 104% of the target. The final segment must exceed 31 FPS with zero limiter wait.

A second clock in the renderer records timestamps after the actual graphics calls. Independent checks look for sustained eight-interval segments within 1.5 FPS of each requested rate, in order, followed by a released segment above 31 FPS. Both clocks measure CPU timing.

Six negative controls repeat Direct3D 12, OpenGL and Vulkan for both architectures with a saved 20 FPS request. The two native cases omit the renderer’s opt-in argument. The Vulkan case inherits a selection for the same filename at a different path. Each process must draw at more than 31 FPS without opening a controller session.

To run selected cases, use `cargo xtask graphics Direct3D11-64 OpenGL-32 Vulkan-64`. See `intervals-us.txt` under the reported run directory. If the renderer fails, inspect `graphics-error.txt`. CPU saturation, VSync, competing limits and a locked desktop can invalidate a timing check.

### Direct3D 9 and OpenGL release checks

All four cases passed with the release presentation DLLs. These test apps explicitly use the ButterCap integration. The figures below come from the renderer's independent clock after presentation. Each capped rate covers eight intervals and each released rate covers six. Off measures recovery from the cap, so its value depends on the machine.

| Renderer | Process | 30 FPS | 20.5 FPS | Off |
| --- | --- | ---: | ---: | ---: |
| Direct3D 9 | x86 | 29.99 | 20.53 | 95.82 |
| Direct3D 9 | x64 | 29.96 | 20.49 | 91.75 |
| OpenGL | x86 | 29.62 | 20.49 | 97.11 |
| OpenGL | x64 | 30.00 | 20.50 | 97.94 |

All four reported zero limiter wait after release. With integration disabled, neither OpenGL control opened a session despite a saved 20 FPS request.

### Desktop checks

**Desktop.** The verification build runs in a private folder. Before launching it, the check asks the Windows loader to verify that both controller executables activate Common Controls v6 for GPUI. It captures the file browser, running games, Settings, Guide, game setup and advanced options in all three themes. It opens Settings and Advanced, changes the frame multiplier and installs and removes the packaged add-on beside a test EXE. It checks that the local ReShade configuration stays unchanged. It launches a Vulkan renderer and an integrated Direct3D 12 renderer at 30 FPS through the controller, including a check for duplicate launches. During the Vulkan run it selects Auto, verifies the saved profile and switches to manual 2× while rendering. It checks a 15 FPS base request and confirms that the Direct3D profile is unaffected. It runs Orbit through both the Direct3D 11 and OpenGL DLLs and checks the rendered background after switching themes in each renderer. It captures the running dashboard in Butter Yellow, Dark and Light, freezes the graph at the minimum window size, exports a CSV, applies 59.94 FPS and releases the cap. It checks both game directories, child shutdown and persistence of the three profiles and the demo renderer. The shipping executable excludes this automation.

## Optional engine test

Use the unmodified [Godot 4.5.1 Windows x64 editor](https://github.com/godotengine/godot-builds/releases/tag/4.5.1-stable) from the official non-.NET archive. Put only the EXE at `artifacts/verification/godot-4.5.1/Godot_v4.5.1-stable_win64.exe`. The test verifies the expected executable size and SHA-256 before launch and creates the [portable editor marker](https://docs.godotengine.org/en/stable/tutorials/io/data_paths.html#self-contained-mode). No editor or test scene is shipped.

```powershell
cargo xtask engine vulkan
cargo xtask engine opengl
cargo xtask engine d3d12
cargo xtask engine opengl-live d3d12-live
```

The test writes a small declarative scene without scripts, restricts the engine’s worker pool and frame count and uses dummy audio. The Vulkan case checks live command changes and release through the standalone DLL. The `opengl` and `d3d12` cases use Godot’s own 20 FPS launch option. They check the actual renderer printed by the engine and require at least two engine-reported seconds between 18 and 22 FPS. A renderer fallback must not be counted as a pass for the requested API. These checks cannot prove that other game builds will honor a startup request.

The `opengl-live` and `d3d12-live` cases install [both extension descriptors](Godot.md) in the private test project. They require one matching client and at least 2.25 seconds’ worth of requested frames at each rate. Separately, the engine’s own FPS reports must show 28–32, then 18–22 and finally over 31 after release. The project keeps its own 60 FPS ceiling. The extension reports main-loop intervals. Only the native renderer tests measure presentation calls directly.

## Package checks

```powershell
cargo xtask package
cargo xtask verify-package
```

Packaging reads back every staged file from the Windows, source and Godot archives and compares it with disk. The portable archive includes both optional ButterCap add-ons and the latency SDK. Personal profiles, exports, caches, test fixtures and third-party runtimes are excluded. The verification command compares the ZIP with the stage, extracts only the expected files into a fresh directory, opens and closes the shipping controller and retests the x64 SDK, four native graphics DLLs and both Vulkan layers. It never starts a game from a user profile. Append case names as for `graphics` to select a subset.

To build and check a fresh copy without changing your existing portable folder or ZIPs, run `cargo xtask verify-build`. This stages a new build under `artifacts/verification/build-<timestamp>` and runs the same checks there.

The Direct3D 12 x64 check also launches a saved profile with ButterCap closed and already running. Its renderer independently checks a 30 FPS base request from a 60 FPS target at 2×. This checks the multiplier calculation without generating frames.

With the optional editor available, run `cargo xtask engine-package` after packaging. It checks all nine files in the Godot ZIP and runs both live extension cases from the packaged files.

## ReShade checks

Run `cargo xtask compatibility` to test private Direct3D 9–12 and OpenGL renderers on x86 and x64. The default matrix includes delayed Direct3D 9 and 11 startup, plus separate DXGI proxy cases for Direct3D 10–12. No ButterCap add-on is placed beside the renderers. Missing ReShade DLLs cause the relevant cases to be marked **SKIP**. To run those cases too, supply both DLLs as described below.

Each case checks the graphics source, time to the first capped frame and at least 60 live samples. The renderer independently records the final 40 intervals. The rate derived from their median must be within 5% of 30 FPS, with at least 32 intervals within 25% of the target period. The check also rejects excessive average rates and repeated double waits.

Direct3D 11 and 12 fixtures also verify that the controller receives the actual device API from the swap chain, including with ReShade. This checks the path used by Auto without assuming that the driver generates any frames. The standalone presentation DLL and separate add-on checks require the same device identity.

Select individual cases with `cargo xtask compatibility OpenGL-64 Direct3D9-32`. On systems with the matching legacy runtimes, `cargo xtask compatibility Direct3D8-32 DirectDraw-32 DirectDraw-64` checks Direct3D 8 and windowed DirectDraw without ReShade. Both legacy APIs are opt-in checks.

To test a fresh release ZIP, use either command below. The first selects all 34 default checks, including 14 that require ReShade. The second selects two renderers, each with and without ReShade.

```powershell
cargo xtask verify-compatibility
cargo xtask verify-compatibility Direct3D9-64 OpenGL-32
```

Like `verify-build`, this stages new archives under `artifacts/verification/build-<timestamp>` and compares the Windows ZIP with the staged files before using the extracted payload. The fixtures use the extracted x64 and x86 runtime hooks and the extracted 32-bit helper. Only the local test renderers are built separately. One test host runs the selected cases. Controller startup, shortcut and SDK checks remain in `verify-build`. The same optional legacy case names work here.

Both compatibility commands print the run directory. Its `compatibility.txt` records the results, skipped cases and timings. For a timing failure, inspect `intervals-us.txt` (about 33,333 microseconds per interval at 30 FPS). A failed connection reports the last available startup status for that process, or says none was received. Check `graphics-error.txt` and `ReShade.log` in the case directory when present.

The shipped adapters require a separate ReShade installation. Their tests use the four files `ReShade64.dll`, `ReShade64.json`, `ReShade32.dll` and `ReShade32.json` from [ReShade with full add-on support](https://reshade.me/) in `artifacts/verification/reshade`. The tested runtime was 6.9.1. Run `cargo xtask legacy` to check this separate route across Direct3D 9–12, OpenGL and Vulkan. Passing those tests does not imply standalone Direct3D or OpenGL interception.

## Limits of these results

A passing check describes the tested renderer, bitness, machine and timing window. These checks do not measure display scanout, input latency, frame generation or compatibility with arbitrary commercial games. A frame limiter can delay an early frame. It cannot make a busy CPU or GPU complete a frame sooner.

## Runtime Attach demo checks

On 2026-12-30, the Running games **Attach** action loaded the runtime hook into three independent demo processes and reported live frames:

| Demo renderer | Bitness | Selected PID | Reported source | 30 FPS check |
| --- | ---: | ---: | --- | --- |
| Direct3D 11 | x64 | 40844 | DXGI injection | 30.0 FPS, 57 intervals, 24.41 ms average wait |
| Direct3D 11 | x86 | 68644 | DXGI injection | 30.0 FPS, 54 intervals, 24.70 ms average wait |
| Direct3D 8 | x86 | 78448 | Direct3D 8 injection | 30.0 FPS, 48 intervals, 24.59 ms average wait |

The x86 runs used the bundled 32-bit helper. The Direct3D 8 x64 demo could not start on this machine because `C:\Windows\System32\d3d8.dll` is absent; the 32-bit `SysWOW64` runtime was present. The demo source builds for both architectures and loads only the matching system runtime.
