# ButterCap v0.6.0

Choose **Butter Yellow**, **Dark** or **Light** from the new dashboard. Switch games from **Game profiles**, edit the large FPS number or choose a preset. Menus, dialogs, the file browser, tray commands and both Orbit renderers follow your theme. The Orbit dial moves as frames arrive. A dashed line marks your target so you can see when a frame takes longer than expected. Freeze the graph to inspect a hitch while the limiter keeps running.

## What’s new

- **Desktop controls** let you adjust limits with global hotkeys or a supported gamepad. Keep ButterCap in the tray, pin it above other windows or have it follow the active game. The main controls and tray now offer 32 languages.
- **Game shortcuts** launch a saved game with its latest limit. You can also link a launcher to the executable that renders the game.
- **Frame generation** lets you select a fixed multiplier or use **Auto** per game. At 120 FPS with 3× generation, ButterCap requests 40 base FPS. The graph shows base frames. Auto can use live NVIDIA reports on supported Direct3D 11 and 12 games. A saved driver preference can overestimate generation, so use a fixed multiplier or **Off** if needed.
- **DirectDraw support** extends the runtime hook to compatible older games. Use ButterCap only with offline games that permit your chosen method and have no anti-cheat.

## Upgrading from v0.5.0

This upgrade is manual. Close your games and use the old version to remove any managed DXGI proxy. Close ButterCap and back up `profiles.json`. Extract the entire `ButterCap-0.6.0-win-x64.zip` into a new writable folder. Copy your profiles there and run `ButterCap.exe`.

**Updating from v0.6.0** — When the next version is available, download the Windows ZIP from [GitHub Releases](https://github.com/soyjxck/buttercap/releases/latest) and follow the manual steps above with the new ZIP. The v0.6.0 updater expects the old capitalization of the repository name and rejects the new download URLs.
