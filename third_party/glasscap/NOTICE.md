ButterCap's runtime DXGI injection path is adapted from the GlassCap project
by samuelthomask.

Source: https://github.com/samuelthomask/glasscap
License: MIT

The adapted technique is the explicit process handle, remote UTF-16 DLL path,
LoadLibraryW remote thread, and architecture check. ButterCap keeps its own
named-pipe telemetry and limiter state.
