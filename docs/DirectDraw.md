# DirectDraw games

For permitted offline games, select **Runtime hook** when launching the game, or use **Attach** on its running window. Check for **DirectDraw** beside the process ID and verify that the graph responds to a change of limit. Leave games with anti-cheat alone.

ButterCap uses the system DirectDraw runtime. Its probe creates an 8 × 8 offscreen surface with normal windowed cooperation. The probe leaves the display mode unchanged and writes no files in the game directory.

| Presentation path | What gets paced |
| --- | --- |
| Flipping primary surface | A synchronous `Flip` on the primary. Copies into a flip chain do not consume additional intervals. |
| Non-flipping primary surface | A synchronous `Blt` or `BltFast` from another surface to the primary. |
| Offscreen rendering | No cap is applied to the individual drawing operations. |

The runtime checks surface interfaces 1, 2, 3, 4 and 7. It skips explicit nonblocking requests, asynchronous copies, color fills, color-keyed copies and copies within one surface. Older interfaces need a wait flag for the corresponding operation. `BltFast` needs `DDBLTFAST_WAIT`. Interface 7 also supports the default wait behavior of `Blt` and `Flip`.

Games that paint the screen through `Lock`/`Unlock`, use only nonblocking calls or replace the system runtime with a wrapper may have no eligible frame boundary. A game that copies several unkeyed rectangles to the primary for each frame may report several intervals per frame. In that case, switch the cap off.

## Verification

On an interactive Windows system with both Rust targets installed, run these commands in the repository root.

```powershell
cargo test --locked --release -p buttercap-dxgi-proxy --features runtime-diagnostics --target x86_64-pc-windows-msvc -- directdraw::tests --include-ignored --test-threads=1
cargo test --locked --release -p buttercap-dxgi-proxy --features runtime-diagnostics --target i686-pc-windows-msvc -- directdraw::tests --include-ignored --test-threads=1
```

The tests cover flag filtering, primary-surface selection, argument and result forwarding, and reading capabilities from both DirectDraw surface descriptor revisions. The interactive test creates real system surfaces, reads the primary surface capabilities and classifies a proposed copy without writing to the desktop. It does not measure in-game timing.
