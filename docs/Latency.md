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

The multiplier is the total output count per simulation frame, including the original. Report 1 when generation is known to be off, 2 through 8 when on, or 0 when unknown. With 0, the controller uses the profile's manual multiplier. This also covers an externally enabled [NVIDIA Smooth Motion](https://docs.nvidia.com/datacenter/tesla/driver-installation-guide/620/gaming.html) setting when the user selects 2×. The SDK cannot detect that driver setting. Leave the manual multiplier at 1× if each callback already corresponds to an output frame.

The controller divides the requested output rate once, rounds to the nearest 0.001 FPS, and clamps nonzero base rates to at least 10 FPS. For example, a 120 FPS target at 3× requests 40 real frames per second. A 30 FPS target at 4× would require 7.5 real FPS and cannot be met. A local ceiling from `fp_create` always applies to base frames. The return value and graph describe the base loop. Actual output depends on what the renderer generates and the display shows. The graph cannot establish input latency or scanout timing.

Mode changes reach the controller through its regular asynchronous exchange, typically every 100 ms. A changed multiplier clears the live timing history. The SDK reports known factors using the optional `FPF2` packet and sends the ordinary `FPP2` packet when unknown. Use a matching controller for `FPF2`.

## Custom sleep callback

The third and fourth arguments are an optional `fp_sleep_fn` and its opaque user pointer. A callback runs synchronously on the calling thread, with the effective **base** rate in milli-FPS. It must neither throw across the C boundary nor call back into the same context. Always handle rate zero to release a previous ButterCap cap. Even with no controller, the game must retain its own latency mode and settings.

Return nonzero after the vendor has handled the cap. Return zero if unavailable or unsuccessful. ButterCap then waits until its own deadline, crediting the time already spent in the call. A null context still calls a supplied callback with zero so initialization failure leaves the normal game sleep in place. Rust renderers can use `Limiter::begin_frame(multiplier, |base_rate| ...)` with the same boolean convention.

## C++17 vendor adapters

Initialize and validate the vendor feature in your game first. Include its headers and define the corresponding `BUTTERCAP_*` macros before including `buttercap_latency.hpp`. Choose one latency provider at a time. Maintain the vendor's required frame IDs, markers, presentation options, resource lifetimes and threading rules. Call `fp_reset` on pauses or device resets and recreate adapters when their vendor context changes.

### NVIDIA Streamline

For [Reflex](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideReflex.md), include `sl_reflex.h` and define `BUTTERCAP_REFLEX`. Use the game's existing frame token and retain the PCL markers. Construct the adapter once and call `configure` if the game changes its Reflex settings.

```cpp
buttercap::Reflex latency(gameOptions);
// At the start of each frame, after obtaining the Streamline token
latency.begin_frame(clock, multiplier, *token);
```

The adapter updates `frameLimitUs` on a rate or settings change, respecting a lower game cap, and calls `slReflexSleep` once even in Off mode. Remove the game's separate sleep call. Keep the original options and any chained structures alive.

For [DLSS Frame Generation and Dynamic MFG](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideDLSS_G.md), include `sl_dlss_g.h` and define `BUTTERCAP_DLSSG`. After a successful `slDLSSGGetState`, pass `buttercap::dlss_multiplier(state)` to the next simulation frame. The count spans the time since the last query. Use the game's existing query **exactly once per real Present**. If the game queries with a different cadence, use a known configuration or report 0. Synchronize the transfer between render and simulation threads.

### Intel XeLL and XeSS-FG

For [XeLL](https://github.com/intel/xess/blob/main/doc/xell_developer_guide_english.md), include `xell.h` and define `BUTTERCAP_XELL`. Construct `buttercap::XeLL latency(xellContext, gameSleepParams)` once. Call `latency.configure(gameSleepParams)` after settings changes. The adapter calls `xellSleep` with the game's frame ID. The supplied GPU wait runs only when applying a new interval or configuration. Return true only after all GPU work has completed. If it fails, the previous XeLL settings may still apply while ButterCap uses its fallback timer.

```cpp
latency.begin_frame(clock, multiplier, frameId, [&] {
    return wait_for_gpu_idle();
});
```

For [XeSS Frame Generation](https://github.com/intel/xess/blob/main/doc/xess_fg_developer_guide_english.md), include `xefg_swapchain.h` and define `BUTTERCAP_XESS_FG`. Call `buttercap::xess_multiplier(xefgContext)` after a normal Present, before any test present, for the next base frame. Keep XeLL active and use matching frame IDs as required by Intel.

### AMD Anti-Lag 2 and FSR 3

Include the appropriate Direct3D and [Anti-Lag 2](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK) headers (`ffx_antilag2_dx11.h` or `ffx_antilag2_dx12.h`) and define `BUTTERCAP_ANTILAG2`. After the game initializes the context, use `buttercap::anti_lag_frame(clock, multiplier, context, enabled, game_fps)` in place of the game's pre-input `Update`. The last argument is the optional original whole-FPS ceiling. Fractional ButterCap requests use the local timer because the AMD cap accepts whole FPS.

For [FSR 3](https://gpuopen.com/manuals/fsr_sdk/techniques/frame-interpolation-api/), `buttercap::fsr3_multiplier(config)` uses the last successfully applied `ffxConfigureDescFrameGeneration` settings. Standard interpolation gives 2×, while disabled or generated-only presentation gives 1×. It describes the configuration and cannot see individual skipped interpolations. For other ratios report the actual count yourself.

For FSR 3.1.1+ with DX12 Anti-Lag 2, include the DXGI declarations and define `BUTTERCAP_ANTILAG2_FSR`. Call `buttercap::fsr_before_present(chain, context, enabled)` after submitting the real frame and before the FSR Present. Check its HRESULT. It supplies the swap chain's Anti-Lag binding and issues the end-of-render marker when enabled. Keep the context alive until the swap chain stops using it. Older FSR releases require the engine's own per-presentation markers.

## Validation

The x64 adapters were compiled against the vendors' public headers. Local checks exercised callback dispatch, settings restoration and timer fallback with test doubles. Verify actual provider operation and latency on supported hardware with the vendor's validation tools before shipping.
