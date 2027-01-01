# ButterCap v0.6.1

ButterCap now recognizes GitHub’s lowercase `soyjxck/buttercap` download URLs for both the Windows ZIP and its signature. The updater still checks the repository, file size, SHA-256 digest and project signature before installation.

## Upgrading from v0.6.0 or v0.5.0

**Install this release manually.** The v0.6.0 updater expects the old capitalization, and v0.5.0 has no updater.

1. Close Orbit and your games. In the old copy, turn off **Start with Windows** if enabled. Remove any managed DXGI proxies and installed ButterCap add-ons before closing ButterCap.
2. [Download the Windows ZIP](https://github.com/soyjxck/buttercap/releases/download/v0.6.1/ButterCap-0.6.1-win-x64.zip) and extract the whole archive into a new writable folder. Keep the old folder as a backup.
3. Copy `profiles.json` and any `ButterCap.settings.json`, `ButterCap.theme` and `ButterCap.updates` files into the folder beside the new `ButterCap.exe`.
4. Launch the new copy. Restore startup and game integrations as needed, and recreate any game shortcuts that point to the old copy.

For future compatible updates, press **F1** and choose **Check for updates**.
