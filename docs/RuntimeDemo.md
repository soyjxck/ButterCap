# Runtime hook demos

Build the small, independent renderer demos with:

```powershell
cargo xtask runtime-demo
```

The command writes x86 and x64 executables to `artifacts/runtime-demo`. They contain no ButterCap integration. The frame loop idles briefly to keep the demo lightweight; a runtime hook should still have headroom to apply a lower cap. Press **Esc** or close the window to exit.

`ButterCapRuntimeDemo-64.exe` and `ButterCapRuntimeDemo-32.exe` accept one renderer name. Opened without one, they use Direct3D 12:

| Argument | Presentation API |
| --- | --- |
| `Direct3D8` | Direct3D 8 |
| `Direct3D9` | Direct3D 9 |
| `Direct3D10` | Direct3D 10 / DXGI |
| `Direct3D11` | Direct3D 11 / DXGI |
| `Direct3D12` | Direct3D 12 / DXGI |
| `OpenGL` | Desktop WGL OpenGL |

The Direct3D 8 demo uses the system `d3d8.dll` for the matching bitness. It does not bundle that legacy runtime; if Windows or the graphics setup lacks it, that variant reports a startup error.

Start ButterCap, then launch a renderer demo. For example:

```powershell
Start-Process .\artifacts\runtime-demo\ButterCapRuntimeDemo-64.exe -ArgumentList 'Direct3D11'
```

Open **Running games** in ButterCap and click **Attach** on the demo's visible window. The app checks the selected PID's full executable path and architecture before loading its matching hook. Select an FPS preset and confirm the renderer, PID, **Live** status and graph samples. For a 32-bit process, the x64 controller uses its bundled 32-bit helper.

The Vulkan demo is separate because Vulkan uses the standard loader layer, not the Direct3D/OpenGL runtime hook. Add `ButterCapVulkanDemo-64.exe` or `ButterCapVulkanDemo-32.exe` as a game in ButterCap and launch it with **Live Vulkan** to exercise that path. The copied name keeps the renderer open until **Esc** or close.

The demo APIs do not represent every presentation path used by games. They cover the Windows presentation interfaces ButterCap implements. They do not install system settings, edit drivers or use anti-cheat bypasses.

## Delayed first frame

With ButterCap open, run this Direct3D 12 test from the project root.

```powershell
Start-Process .\artifacts\runtime-demo\ButterCapRuntimeDemo-64.exe -ArgumentList 'Direct3D12', '--delayed-frames' -WorkingDirectory .\artifacts\runtime-demo
```

Click **Attach** on the demo as soon as its window appears. It waits 12 seconds before presenting the first frame. During that pause, ButterCap should show that it is waiting for frames. No cap is active yet. Once rendering begins, look for **Live**, a measured FPS value and graph samples. The test renders for nine seconds, then exits and writes the measured intervals to `artifacts/runtime-demo/intervals-us.txt`. The startup pause is excluded from the measurements.
