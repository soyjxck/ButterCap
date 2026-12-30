#ifndef BUTTERCAP_GRAPHICS_H
#define BUTTERCAP_GRAPHICS_H
/* ButterCap native presentation ABI v1 for participating Windows renderers.
 * Use the import library matching the process. All rates are milli-FPS.
 * Keep one context per main render loop. Never use it concurrently or from
 * DllMain. The DLL does not take ownership of a graphics object.
 */
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct bc_context bc_context;
enum bc_api {
    BC_D3D9 = 9, BC_D3D10 = 10, BC_D3D11 = 11, BC_D3D12 = 12, BC_OPENGL = 13
};

typedef struct bc_frames_v1 {
    uint32_t table_bytes; /* sizeof the complete DirectX or OpenGL table */
    bc_context *(__cdecl *create)(uint32_t api, uint32_t local_ceiling);
    void (__cdecl *reset)(bc_context *);
    void (__cdecl *destroy)(bc_context *);
    uint32_t (__cdecl *last_limit)(bc_context *);
    /* For an engine that already owns presentation. Never combine with
     * one of the presentation functions below for the same frame. */
    uint32_t (__cdecl *wait)(bc_context *);
} bc_frames_v1;

typedef struct bc_directx_api_v1 {
    bc_frames_v1 frames;
    /* IDirect3DDevice9*, RECT*, RECT*, HWND, RGNDATA*. Returns HRESULT. */
    int32_t (__cdecl *present9)(bc_context *, void *device, const void *src,
                               const void *dst, void *window, const void *dirty);
    /* IDXGISwapChain*. The original interval, flags and HRESULT are preserved. */
    int32_t (__cdecl *present)(bc_context *, void *chain, uint32_t sync, uint32_t flags);
    /* IDXGISwapChain1* and a non-null DXGI_PRESENT_PARAMETERS*. */
    int32_t (__cdecl *present1)(bc_context *, void *chain, uint32_t sync,
                               uint32_t flags, const void *params);
} bc_directx_api_v1;

typedef struct bc_opengl_api_v1 {
    bc_frames_v1 frames;
    /* HDC with a current WGL context. Returns the Win32 BOOL result. */
    int32_t (__cdecl *swap_buffers)(bc_context *, void *dc);
} bc_opengl_api_v1;

__declspec(dllimport) const bc_directx_api_v1 *__cdecl bc_directx_v1(void);
__declspec(dllimport) const bc_opengl_api_v1 *__cdecl bc_opengl_v1(void);

#ifdef __cplusplus
}
static_assert(sizeof(bc_directx_api_v1) == 9 * sizeof(void *), "Unexpected packing");
static_assert(sizeof(bc_opengl_api_v1) == 7 * sizeof(void *), "Unexpected packing");
#endif
#endif
