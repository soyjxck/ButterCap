# DirectDraw games

For permitted offline games, select **Runtime hook** when launching the game, or use **Attach** on its running window. Check for **DirectDraw** beside the process ID and verify that the graph responds to a change of limit. Leave games with anti-cheat alone.

ButterCap uses the system DirectDraw runtime. Its probe creates an 8 × 8 offscreen surface with normal windowed cooperation. The probe leaves the display mode unchanged and writes no files in the game directory.

| Presentation path | What gets paced |
| --- | --- |
| Flipping primary surface | A synchronous `Flip` on the primary. Copies into a flip chain do not consume additional intervals. |
| Non-flipping primary surface | A synchronous `Blt` or `BltFast` from another surface to the primary. |
| Offscreen rendering | No cap is applied to the individual drawing operations. |

The runtime checks surface interfaces 1, 2, 3, 4 and 7. Older interfaces need a wait flag for the corresponding operation. `BltFast` needs `DDBLTFAST_WAIT`. Interface 7 also supports the default wait behavior of `Blt` and `Flip`.

ButterCap skips explicit nonblocking requests, asynchronous copies, color and depth fills, and copies within one surface. It also skips color-keyed, alpha-blended and Z-buffered copies. A game can use many of these operations to draw individual objects in one frame.

Games that paint the screen through `Lock`/`Unlock`, use only nonblocking calls or replace the system runtime with a wrapper may have no eligible frame boundary. A game that copies several unkeyed rectangles to the primary for each frame may report several intervals per frame. In that case, switch the cap off.

## Verification

Run `cargo xtask compatibility DirectDraw-64 DirectDraw-32` to check real windowed presentation in the project's own renderers. Each test attaches a clipper to its window, fills an offscreen surface and copies it into the visible client area using a synchronous primary `Blt`. The test checks the DirectDraw session and measures intervals after the copies return. It leaves the display mode unchanged. Fullscreen flipping requires a separate check.

On an interactive Windows system with both Rust targets installed, run these commands in the repository root.

```powershell
cargo test --locked --release -p buttercap-dxgi-proxy --features runtime-diagnostics --target x86_64-pc-windows-msvc -- directdraw::tests --include-ignored --test-threads=1
cargo test --locked --release -p buttercap-dxgi-proxy --features runtime-diagnostics --target i686-pc-windows-msvc -- directdraw::tests --include-ignored --test-threads=1
```

The interactive test uses a hidden window with normal cooperation and two 8 × 8 offscreen surfaces in system memory. For each of the five surface interfaces, it calls the callbacks directly and compares their return codes with the system runtime. It checks the copied pixels for `Blt` and `BltFast` and verifies that `Flip` returns the native error on a surface without a flip chain. The test uses `Lock` and `Unlock` only to inspect offscreen pixels.

The test reads primary surface capabilities and classifies proposed copies without writing to the desktop or changing the display mode. It does not install hooks, exercise a successful fullscreen flip or measure in-game timing.
