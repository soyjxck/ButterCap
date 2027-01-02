# ButterCap v0.6.2

[Download ButterCap for Windows x64](https://github.com/soyjxck/buttercap/releases/download/v0.6.2/ButterCap-0.6.2-win-x64.zip)

ButterCap now keeps tracking games after you use the Windows file picker, preserves the full FPS target when Auto already counts generated frames, and lets you manage integrations installed by older versions.

## What changed

- **Frame pacing.** Multi-window games use the main rendering surface for pacing. High FPS caps handle late timer wake-ups better, and a long pause no longer appears as one enormous frame on the graph.
- **Game connections.** Running games shows clearer status and failure details. After a timeout you can retry Attach without starting a second copy of the game. A failed connection leaves the game open.
- **Game setup.** ButterCap can update or remove older managed DXGI proxies and ReShade add-ons. Setup warns when a proxy would temporarily disable another mod’s `dxgi.dll`. New installs record file hashes to help protect replacements and backups.
- **Desktop.** Improved keyboard navigation, screen reader labels, file selection, controller shortcuts and translations. The dashboard keeps tracking games when you switch away while editing the FPS field.
- **Profiles and updates.** Profiles now follow local folder links and retry failed saves. Updates check the packaged app version and recover more reliably from interruptions.
- **SDK.** Updated frame generation handling for Reflex and XeLL, with timer fallback when vendor pacing is unavailable.

## Upgrading from v0.6.1

Close Orbit and your games, then press **F1** in ButterCap and choose **Check for updates**. Select **Download update**, then **Install & restart**. Keep existing game-side install records and backups. After upgrading, open **Game setup** to review installed integrations. If the updater is unavailable, follow the manual steps below.

## Manual installation

**Use these steps for v0.6.0 and earlier.** The v0.6.0 updater expects the old capitalization, and v0.5.0 has no updater.

1. Close Orbit and your games. In the old copy, turn off **Start with Windows** if enabled. Remove any managed DXGI proxies and installed ButterCap add-ons before closing ButterCap.
2. Download the Windows ZIP above and extract the whole archive into a new writable folder. Keep the old folder as a backup.
3. Copy `profiles.json` and any `ButterCap.settings.json`, `ButterCap.theme` and `ButterCap.updates` files into the folder beside the new `ButterCap.exe`.
4. Launch the new copy. Restore startup and game integrations as needed, and recreate any game shortcuts that point to the old copy.

## Compatibility

Use ButterCap only with offline games that permit the integration and have no anti-cheat. Some games still have a DirectX presentation layer that Attach cannot verify. Check for **Live** and measured FPS before relying on a limit. The 32-bit helper may briefly show a console. High frame rates can vary under heavy CPU load.

The updater verifies the Windows ZIP against the separate `.zip.sig` file. Windows may still warn about the unsigned executable. See the [user guide](https://github.com/soyjxck/buttercap/blob/v0.6.2/docs/Usage.md) for setup and recovery.
