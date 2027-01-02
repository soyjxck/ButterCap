# ButterCap user guide

ButterCap runs on 64-bit Windows 10 version 1803 or later. Windows may warn that the executable is unsigned. Extract the complete ZIP to a folder you can write to and start **ButterCap.exe** as a normal user. Keep the app, demo, `graphics` and `vulkan` folders together. The standalone package needs no ReShade installation. Game profiles go into `profiles.json` beside the app.

## Settings and shortcuts

Open **Settings** with the gear beside **Theme** or press **Ctrl+,**. ButterCap saves your choices in `ButterCap.settings.json`. Language changes take effect immediately. The dashboard, main controls and tray have 32 language choices, including Malay. Longer instructions, diagnostic messages and some dynamic labels remain in English. Windows needs a font for the chosen script.

- **Always on top** pins the dashboard above ordinary windows. Exclusive fullscreen can cover it.
- **Minimize to tray** keeps the controller running in the notification area. Open the icon to restore it, or right-click to adjust the selected limit, pin the dashboard or quit. Closing the window exits.
- **Start with Windows** registers this copy for the current user with `--tray`. This is off initially. If you move the folder, turn it on in the new copy to replace the old startup entry. Turn it off to remove this copy’s entry before deleting the folder. Launching the same copy again restores its window.
- **Follow foreground games** selects the focused connected game, saved game or recognised game window. It keeps your frozen capture, and manual selection wins until the focus changes. Turn this off to keep control on a specific game.
- **Global hotkeys** use **Alt+Shift+L** to toggle the selected profile, **Alt+Shift+Up/Down** to raise or lower its limit by 1 FPS, and **Alt+Shift+B** to show or hide the controller. Turn these off if another program needs those keys.
- **Gamepad controls** are off by default. Turn them on to use the [gamepad shortcuts](#gamepad-shortcuts). ButterCap reads buttons without sending input to the game.

### Gamepad shortcuts

ButterCap listens to up to four controllers. If Windows reports any XInput device, including a virtual controller from a remapper, ButterCap uses only XInput to avoid processing a press twice. To try the native mapping, disconnect any XInput pads and turn off virtual XInput output first. Allow about two seconds for detection, then release any held buttons before trying a shortcut.

When no XInput device is connected, ButterCap uses Windows.Gaming.Input. Generic USB pads and handheld controls need a Windows UI navigation mapping. If Windows has no mapping, ButterCap also recognises specific DualShock 4, DualSense and DualSense Edge layouts. Other unmapped devices are ignored.

| Action | XInput | Native PlayStation layout | Windows navigation |
| --- | --- | --- | --- |
| Show or minimize ButterCap from any window | View + Menu | Share + Options or Create + Options | View + Menu |
| Toggle the selected limit | A | Cross | Accept |
| Minimize ButterCap | B | Circle | Cancel |
| Adjust the limit by 1 FPS | D-pad up/down | D-pad up/down | Up/down |
| Previous or next game | LB/RB | L1/R1 | Page left/right, if available |

Only the two-button shortcut works outside the focused dashboard, while editing FPS or while a menu is open. Hold up or down for 400 ms to repeat. Changing the selected game, switching windows or disconnecting the pad stops the repeat.

To check your setup, choose a game with a saved limit of 999 FPS or less. Note whether the limit is on. Tap up once to increase the limit by 1 FPS, then tap down to restore the previous value. Changing the rate enables the limit. If it was off, turn it back off with **A**, **Cross** or **Accept**, depending on your controller. Switch to another window and try the two-button shortcut to bring ButterCap back. Automated tests cover button mappings and simulated device changes. Physical controllers and handhelds still need verification, and USB and Bluetooth layouts can differ.

## Appearance

Open **Game profiles** in the title bar or click the large application name to switch between saved games, connected processes and Orbit. At narrow window sizes, the grid, gamepad and plus icons open **Game profiles**, **Attach** and **Add game**.

Open **Theme** in the title bar to switch between **Butter Yellow**, **Light** and **Dark**. Butter Yellow is the default. The controller saves your choice in `ButterCap.theme` beside the app, independently of game profiles. The dial moves while frames arrive from the selected application. The app applies the same palette to menus, dialogs, tooltips, tray commands and the running Orbit demo, including when you switch themes during a test.

**Choosing files.** Use the built-in file browser for games, launchers, shortcuts and CSV exports. You can paste a path, use the arrow keys to select a file, press **Enter** to open it or **Esc** to cancel. Choose **Windows…** to switch to the system file dialog, which uses your Windows appearance settings.

## Updates

**Upgrading from v0.5.0 or v0.6.0?** Install the [latest Windows ZIP](https://github.com/soyjxck/buttercap/releases/latest) manually. Version 0.5.0 predates the updater, and v0.6.0 expects the previous capitalization of the repository name.

1. Close Orbit and your games. In the old copy, turn off **Start with Windows** if enabled, remove managed DXGI proxies and ButterCap add-ons, then exit.
2. Extract the complete ZIP into a fresh writable folder. Keep your old folder as a backup. Copy `profiles.json`, `ButterCap.settings.json`, `ButterCap.theme` and `ButterCap.updates` beside the new `ButterCap.exe` if present.
3. Launch the new copy, restore startup and game integrations as needed, and recreate any shortcuts that point to the old copy.

### In-app updates

Open **Guide** using the question mark in the title bar or press **F1**. A complete Windows build checks for a newer stable [GitHub release](https://github.com/soyjxck/buttercap/releases/latest) on startup. Turn off **Check on startup** for manual checks only. The preference lives in `ButterCap.updates`. The check contacts GitHub without uploading game profiles or frame data.

1. Choose **Check for updates** to check manually. A dot beside the question mark indicates a newer version.
2. Select **Download update**. ButterCap checks the size and SHA-256 digest against GitHub’s release metadata, then verifies the ZIP's project signature with its built-in public key. Closing the app before installation discards the download.
3. Close Orbit and your games. Leave any game-side ownership records and backup files in place. You can update or remove older integrations after updating ButterCap. See [removal and recovery](#troubleshooting-and-removal).
4. Choose **Install & restart**. ButterCap closes and a helper replaces the files from the Windows ZIP, then reopens the app. The previous build stays in a `ButterCap-backup-…` folder. Profiles, theme preferences and CSV exports stay in the active folder. If an update stops partway through, the next startup checks the saved recovery record and restores the previous package when needed. Keep the backup and recovery record until that succeeds. The helper and downloaded ZIP remain in a `.buttercap-worker-…` folder.

The update needs write access and a complete portable folder. If the package layout changes, download and extract the complete ZIP manually.

## Try the limiter

Select **Orbit demo**. Click the arrow beside **Start demo** to choose **Direct3D 11** or **OpenGL**, then press **Start demo**. The small Orbit window uses the corresponding ButterCap DLL. Stop the demo before changing renderers. ButterCap remembers the selected renderer. Select **60** and look for the dashed line at **16.67 ms**. Hover over the trace to compare individual frames with that target. ButterCap does not change the display mode or VSync.

With the Orbit window focused, **Space** pauses or resumes it and **Esc** closes it. Stopping Orbit from ButterCap closes the demo it started. Orbit always keeps its own 144 FPS ceiling, including when you switch ButterCap off.

## Running games

When **Detected** appears on your dashboard, use **Attach** beside the game to connect to the identified process. Check that the executable and PID match the game first.

Choose **Attach** in the title bar, double-click the status above the application name or the time axis under the graph or press **Ctrl+R** to select a different game. ButterCap lists connected games, visible open applications and Steam titles. The number on the button counts the entries. The list updates automatically.

| What you see | What you can do |
| --- | --- |
| **Attach** | For a connected game, select it and create a profile if needed. For a visible running application, load the matching ButterCap hook into that PID. New profiles start with the cap off. Choose a preset or enter an FPS value. |
| **View** | Open the graph for an attached session. Check the renderer and PID if two copies of a game are open. |
| **Detach** | Release this session's cap and clear its graph. The game stays open. Choose **Attach** again to resume the saved limit. |
| **No connection** | Steam or ButterCap reported the launch. Use **Choose EXE** to add the rendering executable or **Profile** to edit a saved limit. This run has no live control through that profile. |

**Attach** keeps an existing profile’s launch method. If two copies of the same game are running, the graph follows the PID you chose when it connects, unless you have since selected another application.

ButterCap sends an enabled cap as soon as a game connects with the matching executable path, even when another graph is selected. Attaching checks the selected PID's executable path and architecture before loading the hook. A successful hook still needs the game to present through DirectDraw, Direct3D 8–12 or desktop OpenGL. **Detach** lasts for one connection. A fresh connection uses the saved profile again. Switch the profile **Off** to keep the limit off for future connections and release it for all attached copies.

For games without a profile, ButterCap looks for common installation markers near the foreground EXE. These include a Unity player and its matching data folder, packaged Unreal builds, Microsoft Game configuration, Epic, GOG Galaxy and Steam files. These hints can also match other apps. They suggest a window for **Attach**. They never start a game, create a profile or connect on their own.

Steam detection reads the current user's local Steam status and library metadata every few seconds. It can include Steam tools or stale entries. Unavailable library information can leave a numeric Steam app ID in the list. The folder helps identify the title and open the file picker. Only the full EXE path selects a limit.

For packaged Windows games, ButterCap checks the package family and looks for the game window inside a shared Windows frame. A package listing does not grant access. Restricted titles may be unavailable. No elevation, permission changes or files inside WindowsApps are required for discovery.

ButterCap checks for signs of anti-cheat protection before attaching, launching through a runtime hook, Vulkan layer or managed proxy, or installing a proxy or ReShade add-on. A match blocks the operation.

Launching outside ButterCap can load an installed proxy before the controller gets a chance to check the game. The controller can warn about protection files when the game connects. If a game adds protection, save and quit, then remove the integration before you play again.

If **Attach** opens **Connection blocked**, the dialog names the possible anti-cheat product when known and explains whether the match came from the selected executable, its game folder or a system-wide check. A system-wide match may belong to another game. A generic match shows **product unknown**. Close the dialog with **Close** or **Esc**. ButterCap does not save these checks. They can miss protection, so use integrations only with permitted offline games without anti-cheat.

The open application list includes visible windows in the current Windows session whose executable paths and 32-bit or 64-bit PE files can be read. Games without a titled visible window and processes protected by Windows may not appear. A process can reject or bypass a hook. Use only trusted offline games that permit in-process hooks and have no anti-cheat. Check for **Live** and the measured FPS.

## Add a game

Use only an offline game that permits the chosen method and has no anti-cheat. Use a trusted copy of ButterCap and a trusted EXE. If a game blocks a method, stop there.

1. If the game is already open, use [Running games](#running-games). To choose a startup method, select **Add game** or drop its local EXE onto the controller. Choose the executable that renders frames. A store launcher or bootstrapper may start a different process.
2. Select **Live Vulkan**, **Runtime hook** for a selected-process graphics hook, **DXGI proxy** for a restart-based DXGI hook, **DX / OpenGL** for an integrated game, or **Game option** for a startup-only request. Check the requirements below.

   A local folder link resolves to the game's actual location. If two profiles point to one EXE, the selected profile wins. Otherwise ButterCap prefers the direct path.
3. Choose a preset. For another value, select **Later**, edit the number on the dashboard, and open **Play options**. Each new game starts with the limit off.
4. Check the EXE and choose **Launch game**. Hover over the EXE to see its full path. Selecting a file or opening a profile never starts a game. You can also [create a Windows shortcut](#advanced-game-options) for future launches.
5. For live control, confirm **Live**, the API and the process ID before adjusting the cap. **Starting** means ButterCap has launched the program and is waiting for the first connection. A saved limit by itself cannot control a running game.

### Advanced game options

Open **Game setup → Advanced** on the rendering EXE's profile.

**Create game shortcut** saves a Windows shortcut at a location you choose. Pick an unused name. Open the shortcut to start the game with its saved launch method and latest cap. It starts ButterCap if needed. If the game is already running, switch to **Running games**. After changing the launch method or moving the game, create a new shortcut. Deleting a shortcut leaves your profile intact.

**Frame generation** treats your FPS setting as the output target. For the DXGI proxy, the DirectX runtime and the Vulkan layer, use **Off** or **Auto**. Both keep the full target because these paths can see generated frames. Choosing a fixed multiplier divides the target even on these paths and can make the game run too slowly.

For integrations that call ButterCap only on base frames, select the total number of output frames per base frame. At 120 FPS with 3× generation, ButterCap requests 40 base FPS. The minimum base request is 10 FPS. The graph and CSV show the measured callback intervals and requested rate. The monitor can display a different rate.

Choose **Auto** separately for each game. On supported Direct3D 11 and 12 base-frame integrations, **NVAPI** shows the latest multiplier the driver reports, including changes during Dynamic MFG. A 1× report keeps the full rate. When no multiplier is available, ButterCap checks the NVIDIA profile for the game's executable and renderer. If Smooth Motion is enabled for that Direct3D 11, Direct3D 12 or Vulkan renderer, the **Driver preference** label indicates an assumed 2×. Otherwise Auto uses 1×. A saved preference can be present even when the GPU generates no frames. Choose **Off** or a fixed multiplier if the estimate is wrong.

The controller reads that profile once per opted-in renderer connection in the background. Reconnect the renderer after changing the driver profile. ButterCap leaves the profile unchanged. The status line can also show a low-latency flag or an existing NVIDIA sleep call from the game. Neither flag measures input latency. If you install the separate ReShade add-on, Auto uses the renderer identity and profile hint only. Live driver readings are available through the Direct3D presentation DLLs and DXGI runtime, including its built-in ReShade support.

Participating SDK games can report their current factor, including 1× when generation is disabled. This overrides the manual choice. The optional pre-input SDK can select an enabled Reflex, AMD Anti-Lag 2 or Intel XeLL integration from the contexts the game supplies. With fixed DLSS frame generation and Reflex enabled, it switches to Reflex pacing below 50 base FPS. Dynamic MFG uses Reflex across the range. See `sdk/Latency.md`. Choosing a multiplier does not enable a vendor feature.

**Choose launcher** links the window of a launcher or emulator to the exact rendering executable selected for this profile. Start the game normally. When one matching process is available ButterCap follows that process, including if its own window is hidden. If several copies match, select the intended PID in **Attach**. The link never starts an executable. A connected renderer gets its saved limit automatically. For an unconnected game, confirm **Attach**. Vulkan still requires a Vulkan-enabled launch.

**ReShade** is optional. If your game already loads ReShade with full add-on support beside its EXE, try **Runtime hook** for Direct3D 9–12 or desktop OpenGL. ButterCap uses the loaded proxy's presentation event when ReShade accepts API 21 registration. This requires no separate ButterCap add-on. A proxy that loads later, uses a custom location or declines registration may leave the game disconnected.

For the separate **Install add-on** option, use a full add-on installation with the default add-on directory and a local `ReShade.ini`. Close the game before installation. Start it from its usual shortcut or the **DX / OpenGL** launch option. Avoid simultaneous limiters. To change versions, close the game and choose **Update** or **Remove add-on** in **Advanced**. Keep the adjacent ownership record with the add-on. ButterCap leaves custom directories and unrelated files alone.

### Live Vulkan

ButterCap uses the [standard Vulkan layer interface](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderLayerInterface.md). The Vulkan loader finds the matching ButterCap DLL in the portable folder. Nothing is installed beside the game. Use normal user privileges. The loader ignores custom layer discovery paths for elevated processes. Live Vulkan needs loader version 1.3.234 or newer. If the game bundles an older loader, check for a game update.

| Choice | What is passed to the game |
| --- | --- |
| Default | No renderer argument. Use this when the game already renders with Vulkan. |
| [Unity](https://docs.unity3d.com/6000.0/Documentation/Manual/PlayerCommandLineArguments.html) | `-force-vulkan` |
| [Unreal](https://dev.epicgames.com/documentation/unreal-engine/unreal-engine-command-line-arguments-reference?lang=en-US) | `-vulkan` |
| [Godot](https://docs.godotengine.org/en/stable/tutorials/editor/command_line_tutorial.html) | `--rendering-driver vulkan` |

The engine choices request an existing Vulkan renderer. They cannot add Vulkan support to a game built without it. If a switch is unsupported, the game can ignore it or fail to start. Return to **Default** if that happens. Normal launches outside ButterCap receive no layer settings from ButterCap.

### DX / OpenGL

Choose this for a game that already supports ButterCap directly or through an approved plug-in. The button **View x64 DLLs** or **View x86 DLLs** opens the files that match the selected EXE's architecture.

- **Direct3D 9, 10, 11 and 12** use `ButterCapDirectX.dll`.
- **Windows desktop OpenGL** uses `ButterCapOpenGL.dll`.
- **Godot 4.5** project owners can use the optional extension package on Direct3D 12 and OpenGL. See `sdk/Godot.md` and `sdk/Integration.md` in the Windows ZIP.

**Launch game** starts the original EXE without command arguments or loader changes. The application or plug-in calls ButterCap once per frame. An integrated game can also start from its usual shortcut and connect while ButterCap is open.

**An ordinary game without this integration will remain uncapped.** Selecting it or copying a DLL next to the EXE cannot add the required calls. No frames means that ButterCap has received no timing samples. Check whether the game actually supports an integration. The launcher never installs files, edits game code or changes graphics driver settings.

### Runtime hook

Use **Runtime hook** for a trusted offline 32-bit or 64-bit DirectDraw game, Direct3D 8, 9, 10, 11 or 12 game, or a desktop WGL OpenGL game, without anti-cheat. The selected EXE must use the standard Windows presentation interfaces. This follows the runtime loading technique used by GlassCap and is included under the MIT attribution in the package. From the setup panel, **Launch game** starts the selected EXE and loads the hook into that child. From **Running games**, **Attach** loads the hook into the selected visible process. For a 32-bit target, the x64 controller starts the bundled `ButterCapInjector32.exe` helper, which performs the remote LoadLibraryW call from a 32-bit process.

1. For an already running game, open **Running games** and choose **Attach** on its visible window. For a new launch, select its actual rendering EXE, choose **Runtime hook**, then **Launch game**.
2. ButterCap checks the PID's full executable path and architecture, writes the absolute hook path into the process and calls LoadLibraryW through a remote thread.
3. The runtime reports startup progress before the first frame. When it finds local graphics libraries beside the EXE, it gives the game up to 30 seconds to load them. An unused library in that folder can prevent timing from starting. Leave the game’s files in place and check the connection status.

For a 32-bit Direct3D 8 game, open the game and let it start rendering before choosing **Attach**. ButterCap checks Direct3D 8 only when the game has already loaded it. This avoids a slow startup check for other 32-bit games.

**Runtime connected** means the game has contacted ButterCap. The graph explains what the runtime is waiting for, including unavailable DirectX timing or nonblocking presentation. If **Waiting** appears, return to gameplay and let the game render. ButterCap switches to **Live** when it receives frame measurements and the renderer acknowledges the selected limit. The saved FPS value alone does not confirm pacing.

**No response** means ButterCap received no startup or frame connection within ten seconds. A late connection clears the message automatically. Check the selected game in **Running games**. After updating ButterCap, restart the game before trying again so it can load the new runtime.

**Couldn’t verify the DirectX presentation layer** means Windows created a display surface, but ButterCap could not confirm that the system DXGI library handles presentation. A renderer or an overlay can provide its own presentation layer. ButterCap leaves that layer alone. The limit stays inactive unless a supported frame source starts reporting. This message does not identify a particular overlay or indicate an anti-cheat match.

If **Attach** shows this message in a permitted offline Direct3D 10–12 game without anti-cheat, you can try the [managed DXGI proxy](#managed-dxgi-proxy). Save and close the game first. Review the installation details below, especially if you use mods.

**Runtime hook** leaves the game directory unchanged. The runtime stays loaded until the game exits. A protected process, an elevated game, an anti-cheat system, security software, a custom loader or an unsupported renderer can prevent the connection.

Direct3D 8 hooks device `Present` and `EndScene`. Direct3D 9 hooks device and swap-chain `Present`, plus `PresentEx` for D3D9Ex. Both hook the code addresses returned by temporary devices directly. Desktop OpenGL hooks the GDI `SwapBuffers` and WGL `wglSwapLayerBuffers` entry points. These paths measure CPU-side handoff to the graphics runtime, not GPU completion or display scanout. ButterCap does not install a graphics DLL beside the game or modify a driver profile. DirectDraw supports synchronous primary flips and qualifying primary blits. It skips offscreen, nonblocking and color-keyed copies. Lock/Unlock drawing, Direct3D 7 and earlier, EGL, custom renderers and API translation layers are not covered by these hooks. A game can reject or bypass a hook, and no method is safe to use with anti-cheat.

### Managed DXGI proxy

Use **DXGI proxy** only for a trusted offline Direct3D 10–12 game that permits this integration and has no anti-cheat.

1. Close the game and select its rendering EXE in **Play options** or **Add game**.
2. Choose **DXGI proxy**. Check the warning about any existing `dxgi.dll` before installing. ButterCap refuses to replace an active ReShade proxy. Another mod’s `dxgi.dll` will stop loading while ButterCap’s proxy is installed.
3. Choose **Install proxy**. ButterCap installs the matching `dxgi.dll` beside the EXE, saves any existing file as `dxgi.dll.buttercap-original` and records ownership in `ButterCap.dxgi.proxy.json`. Keep the backup and ownership record in place.
4. Choose **Launch game**, or choose **Later** and start the game normally through Steam. Leave ButterCap running and look for **Live**, **DXGI proxy** and measured FPS. You don’t need to click **Attach**.

Close the game before choosing **Update** or **Remove proxy**. Removal restores the original when the backup can be verified and the destination is free or still holds ButterCap’s proxy. If another program replaced `dxgi.dll`, ButterCap leaves the replacement in place and preserves any distinct backup. See [removal and recovery](#troubleshooting-and-removal) for older installations.

### Game option

The controller sends one numeric limit when starting the EXE. **Launch only** means the game handles pacing. The graph stays empty and the request is unconfirmed. Settings changed during play apply on the next launch. Closing ButterCap leaves this game-owned limit alone.

| Choice | What it requests |
| --- | --- |
| [Godot 4.2+](https://docs.godotengine.org/en/stable/tutorials/editor/command_line_tutorial.html) | `--max-fps 117` for a whole-number cap of 117 FPS |
| [Unreal Engine](https://dev.epicgames.com/documentation/en-us/unreal-engine/console-variables-cplusplus-in-unreal-engine) | `-ExecCmds="t.MaxFPS 117"` when the build accepts startup console commands |

These requests can work regardless of the game’s graphics API. Packaged Unreal games often disable or override console commands. Choose a nonzero preset to enable **Launch game** in this mode. To start without a ButterCap argument, use the game’s usual shortcut. No shell, free-form command, driver change or DLL is needed for this method.

## Set a live rate

- **Presets** immediately enable 30, 60, 90, 117, 120 or 144 FPS. Click the number field to enter **10–1000 FPS** with up to three decimals, such as **59.94** or **23,976**. Press Enter to apply or Esc to discard the edit. The plus and minus controls change the rate by one FPS. Hold to repeat.
- Turning off the **Frame limit** switch releases ButterCap’s requested limit and keeps the saved number. The game’s own limits, rendering time, display synchronization and SDK ceilings still apply. A cap cannot make a slow game run faster.
- **Profiles** are keyed by full executable path. The application selector lists connected processes and saved profiles. Attached instances of one EXE share a limit and have separate measurements. Switching the graph to another application leaves previously enabled profiles running.
- **Closing ButterCap** releases a live limit after the local connection closes. An SDK client can keep its own ceiling. Launch ButterCap again to reconnect to a running renderer that already loaded ButterCap.

## Read the graph

The graph covers the last ten seconds of **CPU-side frame intervals**. The native presentation functions and Vulkan layer report just before presentation. The Godot extensions report once per main-loop iteration. It cannot measure GPU completion, display scanout, total input latency or frames generated after that point. A lower line means less time between releases. The dashed line marks the target period or a lower app-owned ceiling. A flat line near it indicates regular pacing.

| Readout | Meaning |
| --- | --- |
| Frame rate | 1000 divided by the average interval in milliseconds |
| Average | Arithmetic mean frame interval |
| 99th percentile | Nearest-rank frame time at or below which 99% of samples fall |
| Jitter | Population standard deviation of the intervals |
| Longest | Largest single interval in the window |
| Average wait | Time per interval spent waiting inside ButterCap, included in the frame time |

Hover over the FPS readout beside the graph or tab to it to see the longest interval. Hover over the status above the application name for the sample count and average wait.

Hover over the trace for an individual interval and wait. **Freeze** holds the visible samples while pacing and data collection continue. With the graph frozen, tab to the trace and use **Left** or **Right** to step through individual frames. **Home** and **End** jump to the oldest and newest samples. If the game exits, the frozen capture stays available for export. **Resume** returns to the current window. **Clear history** starts a new view. Switching applications also ends the freeze.

**Export CSV** saves the currently displayed samples in chronological order, including the requested limit, app ceiling and any dropped intervals. Frozen captures retain the limits in effect when you froze the graph. Zero in a rate column means that particular limit was off.

Changing the limit starts a fresh graph. **Applying** means the client has not acknowledged the new request yet. **Waiting** means no recent complete interval, for example while paused, minimized or loading. **Starting** indicates an outstanding launch. **Launch only** indicates a game startup option. **Idle** means the selected app has no active connection.

## Keyboard

| Shortcut | Action |
| --- | --- |
| Ctrl+O | Choose a game EXE |
| Ctrl+R | Open Running games |
| Ctrl+L | Select the FPS field |
| Up or Down in the field | Adjust by one FPS |
| Enter or Esc in the field | Apply or discard |
| Ctrl+S | Export the current graph when it contains samples |
| F1 | Show or close the guide |
| Esc in a panel | Close the panel |

## Troubleshooting and removal

**Another cap seems to win.** An [NVIDIA program profile](https://www.nvidia.com/content/Control-Panel-Help/vLatest/en-us/mergedProjects/nv3d/Manage_3D_Settings_%28reference%29.htm) stores graphics preferences for an application. Its **Max Frame Rate** setting belongs to the graphics driver and can remain active after ButterCap closes. A lower game or driver cap can keep the renderer below the number in ButterCap. This build leaves NVIDIA profiles alone.

**No Live status.** Check the rendering EXE and the actual graphics API. For DirectX or OpenGL verify the game integration and matching architecture. For Vulkan launch from **Play options** with **Live Vulkan**. A store, broker, elevated launcher or helper process can discard the launch settings. Use the same Windows account and elevation. The Vulkan layer does not intercept native Direct3D or OpenGL calls.

**Orbit cannot start.** Extract the complete package. Check that both DLLs are in `graphics/x64`. Try the other Orbit renderer if one is unavailable. Launching the DLL itself has no effect.

**Missing Vulkan files.** Extract the entire ZIP into a writable directory without a semicolon in its path. Both `vulkan\x64` and `vulkan\x86` should contain `ButterCapVulkan.dll` and `ButterCapVulkan.json`. Restore these files from the official project build if missing or modified. Do not copy them into a game or Windows directory.

**Updating from 0.2 or 0.3.** Existing FPS profiles are read automatically. If you installed the older `ButterCap.addon32` or `ButterCap.addon64`, use one method at a time. Close the game and remove only the ButterCap add-on you installed before using the new launcher. Check custom add-on directories too. ButterCap leaves existing game files and third-party installations untouched.

**Before deleting ButterCap**, turn off Windows startup, close the games and remove installed proxies and add-ons. New installs record a SHA-256 digest beside the file. Keep the JSON record and backup so later builds can check ownership. Versions up to 0.6.1 did not record a digest. When updating or removing a recognizable older integration that differs from the package, ButterCap keeps the old file under an unused `.kept-N` name. If recognition fails, use the original build to remove it.

**Damaged installation record.** ButterCap leaves an unverified `dxgi.dll.buttercap-original` backup in place. Check which mod created the file before restoring it. If an installed add-on still matches the packaged copy, removal preserves its damaged record as a `.kept-N` file. When a newer version created the record, use that version to manage it.

**Forget a game.** Choose **Game setup** or **Play options** and then **Forget profile**. This clears the saved profile and releases a connected live cap. It leaves game files, including any managed proxy and backup, in place. A startup-only limit remains under the game’s control until you exit it.

**Remove ButterCap.** After removing managed proxies, close the controller and save any profiles or CSV files you want to keep. You can then remove the portable folder.
