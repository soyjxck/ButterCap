<p align="center">
  <a href="https://soyjxck.github.io/buttercap/"><img src="website/assets/ButterCap-60.webp" width="100%" alt="ButterCap website — frame limiting and live pacing for Windows"></a>
</p>

<div align="center">

**Set an FPS cap for each game and see how evenly the frames arrive.**

[![Latest version](https://img.shields.io/github/v/release/soyjxck/buttercap?include_prereleases&sort=date&label=version&color=ffd32a&labelColor=282C34)](https://github.com/soyjxck/buttercap/releases)
[![Total release asset downloads](https://img.shields.io/github/downloads/soyjxck/buttercap/total?label=downloads&color=2278c4&labelColor=282C34)](https://github.com/soyjxck/buttercap/releases)
[![GitHub stars](https://img.shields.io/github/stars/soyjxck/buttercap?style=flat&label=stars&color=e7ac3b&labelColor=282C34)](https://github.com/soyjxck/buttercap/stargazers)
[![Open issues](https://img.shields.io/github/issues/soyjxck/buttercap?label=issues&color=8658bb&labelColor=282C34)](https://github.com/soyjxck/buttercap/issues)
[![license MIT](https://img.shields.io/badge/license-MIT-298168?labelColor=282C34)](LICENSE)
[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D6?labelColor=282C34)](https://github.com/soyjxck/buttercap/releases)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-ffd32a?labelColor=171611)](Cargo.toml)

<p align="center">
  <a href="https://github.com/soyjxck/buttercap/releases/latest"><img src=".github/buttons/download.svg" height="42" alt="Download for Windows x64"></a>
  &nbsp;
  <a href="https://ko-fi.com/soyjack"><img src=".github/buttons/kofi.svg" height="42" alt="Support on Ko-fi"></a>
  &nbsp;
  <a href="https://buymeacoffee.com/soyjack"><img src=".github/buttons/coffee.svg" height="42" alt="Buy Me a Coffee"></a>
</p>

[Website](https://soyjxck.github.io/buttercap/) &nbsp; · &nbsp; [User guide](docs/Usage.md) &nbsp; · &nbsp; [Release history](https://github.com/soyjxck/buttercap/releases) &nbsp; · &nbsp; [SDK](docs/Integration.md)

<img src="docs/ButterCap.png" width="760" alt="ButterCap in Butter Yellow, showing the Orbit demo with a 60 FPS cap and a 16.67 ms frame-time target">

[**Butter Yellow**](docs/ButterCap.png) · [Dark](docs/ButterCapDark.png) · [Light](docs/ButterCapLight.png)

</div>

ButterCap is a portable frame limiter for 64-bit Windows 10 version 1803 or later. Choose a preset or click the large FPS number to type a rate like **59.94**. The live graph shows the last ten seconds of frame times, so you can spot a hitch even when the average FPS looks steady.

It runs without RTSS, ReShade or .NET and leaves your graphics driver settings alone.

Choose **Theme** to change the appearance of the dashboard, dialogs, file browser, tray menu and Orbit together.

## Try it with Orbit

1. Download the ZIP ending in `-win-x64.zip` from the [latest release](https://github.com/soyjxck/buttercap/releases/latest). Extract the whole folder somewhere writable and open **ButterCap.exe**. Windows may show a publisher warning because the executable is unsigned.
2. Open **Game profiles**, select **Orbit demo** and click **Start demo**. The arrow beside the button lets you choose Direct3D 11 or OpenGL.
3. Select **60 FPS**. The dashed line marks the **16.67 ms** target. A spike above the line means that frame took longer.
4. Hover over the graph to inspect a frame. **Freeze** holds the view while the demo keeps running. Press <kbd>Ctrl</kbd> + <kbd>S</kbd> to save the visible samples as CSV.

<p align="center">
  <img src="docs/Orbit.png" width="460" alt="Orbit demo with three markers moving around a dial at a 60 FPS cap">
</p>

Turn off **Frame limit** to release ButterCap’s limit. Orbit still has its own 144 FPS ceiling. Games can also have a lower limit of their own.

## Control a game from the desktop

Open **Settings** with **Ctrl+,** for global hotkeys, tray controls, window pinning, startup, gamepad controls and language choices. **Alt+Shift+L** toggles the selected profile and **Alt+Shift+Up/Down** adjusts the rate. **Alt+Shift+B** shows or hides ButterCap. [Gamepad shortcuts](docs/Usage.md#gamepad-shortcuts) use XInput first, then Windows.Gaming.Input for supported controllers.

Use [Advanced game options](docs/Usage.md#advanced-game-options) to create a shortcut, link a launcher or choose how to count generated frames. **Auto** keeps the full FPS target for the DXGI proxy, DirectX runtime and Vulkan layer. For integrations that report only base frames, Auto can use NVIDIA driver readings or a matching Smooth Motion setting. Games using the [pre-input latency SDK](docs/Latency.md) can report their own multiplier.

## Use a game

Choose **Add game** and select the executable that draws the frames. For an open game, **Attach** opens the [running games list](docs/Usage.md#running-games). Look for **Live** and a measured frame rate before relying on a cap. A saved profile alone doesn’t control a game.

Use only offline games that allow your chosen method and have no anti-cheat. Compatibility depends on the game, its renderer and how it starts.

| Game or project | ButterCap mode | What to expect |
| --- | --- | --- |
| Vulkan | [Live Vulkan](docs/Usage.md#live-vulkan) | Live control when launched through ButterCap |
| [DirectDraw](docs/DirectDraw.md), Direct3D 8–12 or desktop OpenGL (WGL) | Runtime hook | Live control in compatible 32-bit and 64-bit games |
| Direct3D 10–12 | DXGI proxy | Live control after installation and a game restart |
| ReShade with full add-on support | [Runtime hook or optional add-on](docs/Usage.md#advanced-game-options) | The runtime can use an already loaded Direct3D 9–12 or OpenGL ReShade proxy. Use one method per game. |
| Godot 4.2+ or Unreal Engine | [Game option](docs/Usage.md#game-option) | Startup cap only, if the game accepts it. No live graph |
| Your own renderer or plug-in | [Native integration](docs/Integration.md) or [Godot extension](docs/Godot.md) | Live control through the SDK or an integrated frame callback |

**Profiles** remember the rate and on/off state for each executable in `profiles.json` beside the app. Switching graphs keeps other enabled profiles active.

## Read the graph

The dashed line marks your target. A spike above it means a frame took longer than planned. **99th percentile** shows the time that 99% of sampled intervals stayed at or below. **Jitter** describes how much the intervals varied.

ButterCap measures CPU timing before presentation, or main loop timing in the Godot extension. GPU completion, display scanout and input latency are outside that measurement. See [all readouts](docs/Usage.md#read-the-graph) and [tested configurations](docs/Verification.md).

## Build from source

Use stable Rust with the MSVC toolchain on Windows x64. In Visual Studio Build Tools, install **Desktop development with C++** for the linker, Windows SDK and resource compiler.

```powershell
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
cargo xtask build
```

Open `artifacts\ButterCap\ButterCap.exe`. Cargo uses one build job by default. The desktop uses [GPUI v0.3.0-hibiki.1](https://github.com/soyjxck/gpui/releases/tag/v0.3.0-hibiki.1) with the Direct3D 11 Windows backend. Cargo fetches the pinned Git dependencies on the first build.

<details>
<summary><strong>Developer commands and packaging</strong></summary>

Run these from the repository root. Close ButterCap before running the checks. Graphics checks need an interactive Windows desktop and the corresponding x86 and x64 graphics drivers.

| Command | Purpose |
| --- | --- |
| `cargo xtask test` | Run workspace and native SDK checks |
| `cargo xtask graphics` | Exercise the graphics integrations |
| `cargo xtask desktop` | Check the Windows app and Orbit together |
| `cargo xtask runtime-demo` | Build the [standalone graphics demos](docs/RuntimeDemo.md) |
| `cargo xtask package` | Write Windows, Godot and source ZIPs to `artifacts` |
| `cargo xtask verify-package` | Check the portable package |
| `cargo xtask verify-build` | Build and verify a separate copy under `artifacts/verification` |

[Architecture and timing](docs/Design.md) · [Verification guide](docs/Verification.md) · [Release workflow](.github/workflows/release.yml)

</details>

## License and credits

ButterCap is written in Rust and distributed under the [MIT license](LICENSE). See the acknowledgements for [GlassCap](third_party/glasscap/NOTICE.md), [MinHook](third_party/minhook/LICENSE.txt) and the [legacy ReShade add-on](third_party/reshade/README.md).
