#pragma once
// C++17 adapters for an application that already owns the vendor integration.
// Include the matching vendor headers before this file. See Latency.md.
#include "buttercap.h"

namespace buttercap {
namespace detail {
constexpr uint32_t interval_us(uint32_t base, uint32_t game_us) noexcept {
    const auto us = base ? (1000000000u + base / 2) / base : 0;
    return us > game_us ? us : game_us;
}

template<class Sleep>
inline uint32_t begin(fp_context* clock, uint32_t multiplier, Sleep sleep) noexcept {
    struct Callback {
        static int32_t __cdecl invoke(void* user, uint32_t rate) noexcept {
            return (*static_cast<Sleep*>(user))(rate) ? 1 : 0;
        }
    };
    return fp_begin_frame(clock, multiplier, &Callback::invoke, &sleep);
}

// Cache successful updates only. Settings changes are expensive on some
// renderers and XeLL requires a GPU idle boundary for each one.
struct Interval {
    uint32_t applied = UINT32_MAX;

    template<class Set>
    bool update(uint32_t us, Set set) noexcept {
        if (applied == us) return true;
        if (!set()) return false;
        applied = us;
        return true;
    }
};

constexpr uint32_t checked(uint32_t frames) noexcept {
    return frames <= 8 ? frames : 0;
}
} // namespace detail

// Pass the last successfully applied ffxConfigureDescFrameGeneration.
// FSR 3 generates one frame per application frame in normal operation.
template<class FsrConfig>
constexpr uint32_t fsr3_multiplier(const FsrConfig& settings) noexcept {
    return settings.frameGenerationEnabled && !settings.onlyPresentGenerated ? 2u : 1u;
}

#ifdef BUTTERCAP_REFLEX
// The game owns the token, device, Reflex mode and PCL markers. Use this
// instead of a separate slReflexSleep call on the simulation thread.
class Reflex {
    sl::ReflexOptions game;
    detail::Interval interval;
public:
    explicit Reflex(const sl::ReflexOptions& original) : game(original) {}
    void configure(const sl::ReflexOptions& original) {
        game = original;
        interval = {};
    }

    uint32_t begin_frame(fp_context* clock, uint32_t multiplier,
                         const sl::FrameToken& token) noexcept {
        return detail::begin(clock, multiplier, [&](uint32_t rate) {
            auto options = game;
            options.frameLimitUs = detail::interval_us(rate, game.frameLimitUs);
            const bool set = interval.update(options.frameLimitUs, [&] {
                return slReflexSetOptions(options) == sl::Result::eOk;
            });
            const auto result = slReflexSleep(token);
            return set && result == sl::Result::eOk;
        });
    }
};
#endif

#ifdef BUTTERCAP_DLSSG
// Use the game's existing state query exactly once per real Present.
// numFramesActuallyPresented counts all presents since the previous query.
inline uint32_t dlss_multiplier(const sl::DLSSGState& state) noexcept {
    return detail::checked(state.numFramesActuallyPresented);
}
#endif

#ifdef BUTTERCAP_XELL
class XeLL {
    xell_context_handle_t context;
    xell_sleep_params_t game;
    detail::Interval interval;
public:
    XeLL(xell_context_handle_t handle, xell_sleep_params_t original)
        : context(handle), game(original) {}
    void configure(xell_sleep_params_t original) {
        game = original;
        interval = {};
    }

    // wait_idle must return true only after GPU work has completed.
    template<class WaitIdle>
    uint32_t begin_frame(fp_context* clock, uint32_t multiplier,
                         uint32_t frame_id, WaitIdle wait_idle) noexcept {
        return detail::begin(clock, multiplier, [&](uint32_t rate) {
            if (!context) return false;
            auto options = game;
            options.minimumIntervalUs = detail::interval_us(rate, game.minimumIntervalUs);
            const bool set = interval.update(options.minimumIntervalUs, [&] {
                return wait_idle() && xellSetSleepMode(context, &options) == XELL_RESULT_SUCCESS;
            });
            const auto result = xellSleep(context, frame_id);
            return set && result == XELL_RESULT_SUCCESS;
        });
    }
};
#endif

#ifdef BUTTERCAP_XESS_FG
inline uint32_t xess_multiplier(xefg_swapchain_handle_t swap) noexcept {
    xefg_swapchain_present_status_t status = {};
    if (!swap || static_cast<int>(xefgSwapChainGetLastPresentStatus(swap, &status)) < 0)
        return 0;
    return status.isFrameGenEnabled ? detail::checked(status.framesPresented) : 1;
}
#endif

#ifdef BUTTERCAP_ANTILAG2
// Accepts AMD::AntiLag2DX11::Context or AMD::AntiLag2DX12::Context.
// Keep the game's own integral cap when lower. For fractional requests,
// the SDK timer supplies the remaining delay after the Anti-Lag call.
template<class AmdContext>
inline uint32_t anti_lag_frame(fp_context* clock, uint32_t multiplier,
                               AmdContext& context, bool enabled,
                               uint32_t game_fps = 0) noexcept {
    return detail::begin(clock, multiplier, [&](uint32_t rate) {
        const bool integral = (rate % 1000) == 0;
        const auto requested_fps = enabled && integral ? rate / 1000 : 0;
        const auto limit = game_fps && (!requested_fps || game_fps < requested_fps)
            ? game_fps : requested_fps;
        // Argument-dependent lookup selects the correct SDK namespace.
        return Update(&context, enabled, limit) == S_OK && enabled && integral;
    });
}
#endif

#ifdef BUTTERCAP_ANTILAG2_FSR
// FSR 3.1.1+ reads its Anti-Lag context from the DXGI swap chain at Present.
// Call after submitting the real frame. The context must outlive the chain.
inline HRESULT fsr_before_present(IDXGISwapChain* chain,
                                  AMD::AntiLag2DX12::Context& context,
                                  bool enabled) noexcept {
    if (!chain) return E_POINTER;
    static constexpr GUID key = {0x5083ae5b, 0x8070, 0x4fca,
        {0x8e, 0xe5, 0x35, 0x82, 0xdd, 0x36, 0x7d, 0x13}};
    struct Binding {
        AMD::AntiLag2DX12::Context* context;
        bool enabled;
    } binding{&context, enabled};
    HRESULT hr = chain->SetPrivateData(key, sizeof(binding), &binding);
    if (FAILED(hr) || !enabled) return hr;
    return AMD::AntiLag2DX12::MarkEndOfFrameRendering(&context);
}
#endif
} // namespace buttercap
