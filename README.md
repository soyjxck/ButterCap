# ButterCap

**A portable Windows frame limiter with live frame times.** ButterCap is written in Rust and released under the MIT license. The Windows build runs without ReShade, RTSS or a .NET runtime.

[Download the latest Windows build](https://github.com/soyjxck/ButterCap/releases/latest) · [All releases](https://github.com/soyjxck/ButterCap/releases)

![ButterCap connected to the Direct3D 12 example](docs/DirectX.png)

## Try both DLLs

Extract the entire Windows x64 ZIP into a writable folder. Start **ButterCap.exe** as a normal user. Select **Orbit demo**, use the arrow beside **Start demo** to choose **Direct3D 11** or **OpenGL**, then start it. Try 30 FPS, 59.94 FPS and Off. Stop the demo to change renderers. Both modes use the same native DLLs supplied for game integrations. Orbit keeps a 144 FPS ceiling.

## Use a game

Already playing? Select **Attach** or press **Ctrl+R** to see [running games](docs/Usage.md#running-games). ButterCap lists connected games, visible open applications and titles Steam reports as running. Select a visible application to load the architecture-matched hook into that exact process.

Select **Add game** and choose the local EXE that actually draws frames. A saved profile alone cannot cap an application. Use only offline games that permit your chosen method and have no anti-cheat.

| Method | Compatible applications | Live adjustment and graph |
| --- | --- | --- |
| Live Vulkan | A compatible 32-bit or 64-bit Vulkan renderer launched through ButterCap | Yes |
| Runtime hook | A selected running or newly launched 32-bit or 64-bit Direct3D 8, 9, 10, 11 or 12 game, or desktop WGL OpenGL, with no anti-cheat | Yes |
| Managed DXGI proxy | A selected 32-bit or 64-bit Direct3D 10, 11 or 12 game with no anti-cheat | Yes |
| DX / OpenGL | A renderer using the Direct3D 9–12 or Windows OpenGL [presentation DLLs](docs/Integration.md) | Yes |
| DX / OpenGL with [Godot](docs/Godot.md) | A Godot 4.5 project with the native extension enabled, using Direct3D 12 or desktop OpenGL | Yes, main-loop timing |
| Game option | A Godot 4.2+ or Unreal build accepting a startup frame limit | No |
| Rust or x64 native SDK | A renderer explicitly calling the [SDK](docs/Integration.md) | Yes |

The presentation DLLs still require a participating game or plug-in. **Managed DXGI proxy** is the separate launch-time path for an ordinary Direct3D 10–12 game: when you explicitly install it, ButterCap copies its `dxgi.dll` proxy beside the selected EXE, keeps any original local DLL as a recoverable backup, and restores it only after verifying the proxy is unchanged. It applies on the next launch and never injects into a running process. It does not cover Direct3D 9, OpenGL or Vulkan. Use only offline games that permit this kind of in-process detour and have no anti-cheat. ButterCap never changes a driver profile. **Live Vulkan** uses the standard loader for the selected launch. Check [game setup](docs/Usage.md#add-a-game) and [test scope](docs/Verification.md) before relying on a particular mode.

The runtime hook can start a selected EXE or attach to a visible running application through **Attach**. It checks the exact PID, executable path and architecture before loading the matching hook with the GlassCap runtime-loading technique. The x64 controller uses a bundled x86 helper for 32-bit games. Direct3D 8 uses device Present/EndScene, Direct3D 9 uses device or swap-chain Present including D3D9Ex PresentEx, Direct3D 10–12 use DXGI Present/Present1, and desktop OpenGL uses WGL SwapBuffers entry points. All paths feed ButterCap's frame cap and live CPU-side frame timing. Use the runtime hook only with trusted offline games that have no anti-cheat.

## Packages

- **Windows x64** includes the app, the x86 runtime hook helper, the two-renderer Orbit demo, x86 and x64 graphics DLLs, the runtime graphics hook and managed DXGI proxy, the Vulkan layers and SDK files. Keep the extracted folders together.
- **Godot** is an optional extension ZIP for project owners. It contains the same DirectX and OpenGL DLLs under `addons/buttercap`, with two native extension descriptors.
- **Source** contains the Rust workspace, lockfile, tests, SDK header, assets and documentation.

## Build from source

Use Windows x64, stable Rust with the MSVC toolchain, and Visual Studio Build Tools with **Desktop development with C++** for the Windows linker, SDK and resource compiler. Run these commands in PowerShell from the project root.

```powershell
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
cargo xtask build
cargo xtask test
cargo xtask graphics
cargo xtask desktop
cargo xtask package
cargo xtask verify-package
cargo xtask runtime-demo
```

The portable folder is `artifacts\ButterCap`. Packaging creates versioned Windows, Godot and source ZIPs under `artifacts`. The ordinary build, graphics tests and desktop verification require no external add-on. The complete graphics tests need Direct3D 9–12, desktop OpenGL and Vulkan drivers for both architectures and an interactive Windows desktop. Cargo runs one compilation job by default. Close ButterCap before testing.

## More information

- [Setup, shortcuts and removal](docs/Usage.md)
- [DirectX and OpenGL setup](docs/GraphicsSetup.png), [Vulkan setup](docs/GameSetup.png) and [startup options](docs/GameOption.png)
- [Orbit in Direct3D 11](docs/Orbit.png) and [Orbit in OpenGL](docs/OrbitOpenGL.png)
- [Architecture and timing](docs/Design.md)
- [Integration and SDK examples](docs/Integration.md)
- [Reproducing the checks](docs/Verification.md)
- [Multi-API x86/x64 Attach demos](docs/RuntimeDemo.md)
- [License](LICENSE), [GlassCap attribution](third_party/glasscap/NOTICE.md) and [legacy add-on attribution](third_party/reshade/README.md)

The optional legacy ReShade add-on source remains available for existing users. The standalone Windows package neither ships nor requires it.
