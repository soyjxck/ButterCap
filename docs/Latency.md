# Input timing and generated frames

Use this integration in an x64 Windows renderer you maintain. It moves the pacing point to the start of each simulation frame, before polling input. You can supply the game's active frame generation mode and let its existing latency SDK handle the wait. ButterCap supplies no vendor runtimes, changes no driver preferences and cannot insert input markers into an arbitrary game.

## One pacing point

Link `ButterCapNative.lib`, ship `ButterCapNative.dll` and include `buttercap.h` from the matching release. Create one `fp_context` outside DLL initialization. Call `fp_begin_frame` once per **real** frame. Skip `fp_wait`, presentation wrappers, hooks and other ButterCap limiters on that loop. Keep rendering and presentation in the engine.

```c
fp_context *clock = fp_create(0);
while (running()) {
    uint32_t base_millifps = fp_begin_frame(clock, output_multiplier(), NULL, NULL);
    poll_input();
    simulate_and_present();
}
fp_destroy(clock);
```

The multiplier is the total output count per simulation frame, including the original. Report 1 when generation is known to be off, 2 through 8 when on, or 0 when unknown. With 0, the controller uses the profile's manual multiplier. The generic SDK supplies no graphics device, so Auto uses 1× on an unknown SDK report. A user can select 2× for an externally enabled [NVIDIA Smooth Motion](https://docs.nvidia.com/datacenter/tesla/driver-installation-guide/620/gaming.html) setting. Leave the manual multiplier at 1× if each callback already corresponds to an output frame.

The controller divides the requested output rate once, rounds to the nearest 0.001 FPS, and clamps nonzero base rates to at least 10 FPS. For example, a 120 FPS target at 3× requests 40 real frames per second. A 30 FPS target at 4× would require 7.5 real FPS and cannot be met. A local ceiling from `fp_create` always applies to base frames. The return value and graph describe the base loop. Actual output depends on what the renderer generates and the display shows. The graph cannot establish input latency or scanout timing.

Mode changes reach the controller through its regular asynchronous exchange, typically every 100 ms. A changed multiplier clears the live timing history. The SDK reports known factors using the optional `FPF2` packet and sends the ordinary `FPP2` packet when unknown. Use a matching controller for `FPF2`.

## Automatic detection at presentation

The Direct3D 11 and 12 presentation wrappers and DXGI runtime borrow the current swap chain to identify its device. When that runtime uses ReShade callbacks it borrows the [device provided by ReShade](https://github.com/crosire/reshade/blob/v6.9.1/include/reshade_api_device.hpp#L264-L273). ButterCap samples [NVIDIA's public sleep status](https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L16662-L16705) at most every 100 ms on a stable device or swap chain. It retries unavailable readings after two seconds. The monitor retains no graphics references. Positive multipliers from 1 through 8 take priority over a profile hint in Auto mode. Dynamic generation, low latency and game sleep flags are informational. This path never configures Reflex or moves the wait ahead of input.

ReShade can unload the separate add-on during device destruction. That add-on reports the renderer API only, so Auto can use a profile hint without loading or unloading a driver library in the add-on. A fixed multiplier remains available.

Without a reported multiplier, Auto can use a 2× hint for an identified Direct3D 11, Direct3D 12 or Vulkan renderer. A worker reads the [NVIDIA driver profile](https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L22998-L23060) using the full executable path, falling back to the current global profile only for an unmatched application. The [Smooth Motion setting IDs and renderer masks](https://github.com/Orbmu2k/nvidiaProfileInspector/blob/master/nvidiaProfileInspector/CustomSettingNames.xml#L1108-L1164) are community documented and can change. Missing enable flags, failed queries, unfamiliar values and unidentified renderers leave the rate unscaled. No driver settings are written. Use the manual option if the driver preference does not match actual output.

## Custom sleep callback

The third and fourth arguments are an optional `fp_sleep_fn` and its opaque user pointer. A callback runs synchronously on the calling thread, with the effective **base** rate in milli-FPS. It must neither throw across the C boundary nor call back into the same context. Always handle rate zero to release a previous ButterCap cap. Even with no controller, the game must retain its own latency mode and settings.

Return nonzero after the vendor has handled the cap. Return zero if unavailable or unsuccessful. ButterCap then waits until its own deadline, crediting the time already spent in the call. A null context still calls a supplied callback with zero so initialization failure leaves the normal game sleep in place. Rust renderers can use `Limiter::begin_frame(multiplier, |base_rate| ...)` with the same boolean convention.

## C++17 vendor adapters

Initialize and validate the vendor feature in your game first. Include its headers and define the corresponding `BUTTERCAP_*` macros before including `buttercap_latency.hpp`. Choose one latency provider at a time. Maintain the vendor's required frame IDs, markers, presentation options, resource lifetimes and threading rules. Call `fp_reset` on pauses or device resets and recreate adapters when their vendor context changes.

### Automatic selection before input

Pass the latest `buttercap::Generation` snapshot from the render thread to the simulation thread through the engine's normal synchronization point. Use `Generation::off()` for known 1× and `Generation{}` for unknown. The examples below show the two integration points in a game with Streamline.

```cpp
// Render thread, after the game's existing slDLSSGGetState call
auto generation = buttercap::dlss_generation(result, state, lastAppliedOptions);

// Simulation thread, after acquiring the next frame token and before polling input
auto baseMilliFps = buttercap::begin_frame(clock, generation,
    buttercap::reflex(&nvidia, token));
```

For an engine that supports several vendors, build the candidate list each frame in the game's preference order. Omit integrations you don't use. Supply only supported, initialized contexts or typed null pointers for unavailable ones.

```cpp
auto baseMilliFps = buttercap::begin_frame(clock, generation,
    buttercap::reflex(nvidia, token),
    buttercap::xell(intel, frameId, [&] { return wait_for_gpu_idle(); }),
    buttercap::anti_lag(amd, antiLagEnabled, gameFps));
```

Here `nvidia` and `intel` are pointers to the persistent adapters below. `amd` points to the game's Anti-Lag 2 context. The selector reads the adapters' original Reflex mode and XeLL low-latency flag. Keep just one low-latency feature enabled. DLSS-G selects Reflex and XeSS-FG selects XeLL. Otherwise the first compatible enabled provider wins. If all compatible providers are disabled, the first available one still receives its ordinary per-frame call with the game's settings. If none is available, the native timer runs alone.

The selected call replaces the game's regular sleep or Update. After a failed vendor call the native timer covers only the time left until the deadline. A second vendor never runs in the same call. A zero target restores the selected provider's original cap. When switching providers, restore the departing provider's own settings in the engine before retiring it. Call `configure` with the game's new original options whenever they change.

### NVIDIA Streamline

For [Reflex](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideReflex.md), include `sl_reflex.h` and define `BUTTERCAP_REFLEX`. Use the game's existing frame token and retain the PCL markers. Construct the adapter once and call `configure` if the game changes its Reflex settings.

```cpp
buttercap::Reflex nvidia(gameOptions);
```

The adapter updates `frameLimitUs` on a rate or settings change, respecting a lower game cap, and calls `slReflexSleep` once even in Off mode. Remove the game's separate sleep call. Keep the original options and any chained structures alive.

For [DLSS Frame Generation and Dynamic MFG](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideDLSS_G.md), include `sl_dlss_g.h` and define `BUTTERCAP_DLSSG`. Use a Streamline version with `DLSSGMode::eDynamic` for the automatic helpers. Pass the result and state from the game's existing query plus the last successfully applied DLSS-G options to `dlss_generation`. Only if the game has no other state query, use `buttercap::sample_dlss(viewport, lastAppliedOptions)` instead. Both use `numFramesActuallyPresented`, which counts every presentation since the previous query. Query **exactly once per real Present**. With a different cadence use a known configuration or report 0.

For fixed DLSS-G above 1×, ButterCap uses enabled Reflex to pace base targets below 50 FPS. At 50 FPS and above it restores the game's Reflex cap and uses the native timer for any remaining delay. Both paths retain the regular Reflex sleep. For example, 90 FPS at 2× requests 45 base FPS and uses Reflex. At 100 FPS and 2× the base target reaches 50 FPS and switches back.

For Dynamic MFG the selector uses the Reflex limiter at every rate, following NVIDIA's guidance. A valid observed count above one that disagrees with a fixed request also uses this policy. Such a mismatch can reflect a driver override or a transient change. It does not identify the driver setting. Failed state queries or unusable counts fall back to the profile multiplier. The older `nvidia.begin_frame(clock, multiplier, *token)` and `dlss_multiplier(state)` APIs remain available. A bare multiplier carries no generation mode, so the older call continues using Reflex at all rates.

### Intel XeLL and XeSS-FG

For [XeLL](https://github.com/intel/xess/blob/main/doc/xell_developer_guide_english.md), include `xell.h` and define `BUTTERCAP_XELL`. Construct `buttercap::XeLL latency(xellContext, gameSleepParams)` once. Call `latency.configure(gameSleepParams)` after settings changes. The adapter calls `xellSleep` with the game's frame ID. The supplied GPU wait runs only when applying a new interval or configuration. Return true only after all GPU work has completed. If it fails, the previous XeLL settings may still apply while ButterCap uses its fallback timer.

```cpp
latency.begin_frame(clock, multiplier, frameId, [&] {
    return wait_for_gpu_idle();
});
```

For [XeSS Frame Generation](https://github.com/intel/xess/blob/main/doc/xess_fg_developer_guide_english.md), include `xefg_swapchain.h` and define `BUTTERCAP_XESS_FG`. Call `buttercap::sample_xess(xefgContext)` after a normal Present, before any test present, for the next base frame. It reads the last presentation count, reports 1× when disabled and uses the profile on a failed query. The older `xess_multiplier` returns just the count. Keep XeLL active and use matching frame IDs as required by Intel.

### AMD Anti-Lag 2 and FSR 3

Include the appropriate Direct3D and [Anti-Lag 2](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK) headers (`ffx_antilag2_dx11.h` or `ffx_antilag2_dx12.h`) and define `BUTTERCAP_ANTILAG2`. After the game initializes the context, use `buttercap::anti_lag_frame(clock, multiplier, context, enabled, game_fps)` in place of the game's pre-input `Update`. The last argument is the optional original whole-FPS ceiling. Fractional ButterCap requests use the local timer because the AMD cap accepts whole FPS.

For [FSR 3](https://gpuopen.com/manuals/fsr_sdk/techniques/frame-interpolation-api/), pass the last successfully applied `ffxConfigureDescFrameGeneration` settings to `buttercap::fsr3_generation(config)`. Standard interpolation gives 2×, while disabled or generated-only presentation gives 1×. It describes the configuration and cannot see individual skipped interpolations. The older `fsr3_multiplier` returns just the count. For other ratios report the actual count yourself.

For FSR 3.1.1+ with DX12 Anti-Lag 2, include the DXGI declarations and define `BUTTERCAP_ANTILAG2_FSR`. Call `buttercap::fsr_before_present(chain, context, enabled)` after submitting the real frame and before the FSR Present. Check its HRESULT. It supplies the swap chain's Anti-Lag binding and issues the end-of-render marker when enabled. Keep the context alive until the swap chain stops using it. Older FSR releases require the engine's own per-presentation markers.

## Validation

After `cargo xtask build`, run the adapter regression test from the source checkout in an x64 Visual Studio Developer Command Prompt.

```bat
cl /nologo /std:c++17 /permissive- /EHsc /W4 /WX /Isdk /Iartifacts\ButterCap\sdk sdk\tests\latency.cpp /Foartifacts\latency-test.obj /Feartifacts\latency-test.exe
artifacts\latency-test.exe
```

The x64 adapters were compiled against the vendors' public headers. Local checks exercised callback dispatch, settings restoration and timer fallback with test doubles. Verify actual provider operation and latency on supported hardware with the vendor's validation tools before shipping.
