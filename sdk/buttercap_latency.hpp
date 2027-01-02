#pragma once
// C++17 adapters for an application that already owns the vendor integration.
// Include the matching vendor headers before this file. See Latency.md.
#include "buttercap.h"

namespace buttercap {
// A snapshot for the next simulation frame, copied across the game's usual
// render/simulation synchronization point. It owns no vendor resources.
enum class Generator { unknown, off, dlss, dynamic_dlss, dlss_override, xess, fsr3 };
struct Generation {
    Generator source = Generator::unknown;
    uint32_t multiplier = 0; // zero delegates to the saved profile
    static constexpr Generation off() noexcept { return {Generator::off, 1}; }
};

namespace detail {
constexpr uint32_t checked(uint32_t frames) noexcept {
    return frames <= 8 ? frames : 0;
}

// The rate of shown frames in milli-FPS, or zero if the multiplier is unknown.
constexpr uint64_t shown_rate(uint32_t base, uint32_t multiplier) noexcept {
    return uint64_t{base} * checked(multiplier);
}

// The vendor limit, per shown frame. XeLL counts generated frames and Reflex
// appears to. If a vendor counts rendered frames instead, this limit is only
// looser and ButterCap's timer still holds the base rate. With an unknown
// multiplier any limit could be too low, so keep the game's own.
// Round up. A vendor that is a fraction faster would drift ahead of the timer
// and end up doing none of the waiting.
constexpr uint32_t interval_us(uint32_t base, uint32_t multiplier, uint32_t game_us) noexcept {
    const auto shown = shown_rate(base, multiplier);
    const auto us = shown ? static_cast<uint32_t>((999999999u + shown) / shown) : 0;
    return us > game_us ? us : game_us;
}

// A vendor can report success without waiting, or count frames differently.
// Never claim the cap was handled: ButterCap's timer then waits out whatever
// is left until the base-rate deadline, which is nothing after a full wait.
template<class Sleep>
inline uint32_t begin(fp_context* clock, uint32_t multiplier, Sleep sleep) noexcept {
    struct Callback {
        static int32_t __cdecl invoke(void* user, uint32_t rate) noexcept {
            (*static_cast<Sleep*>(user))(rate);
            return 0;
        }
    };
    return fp_begin_frame(clock, multiplier, &Callback::invoke, &sleep);
}

// The limit last accepted by the vendor. Changes are expensive on some
// renderers and XeLL requires a GPU idle boundary for each one. A dropped
// frame, or a new multiplier the controller has not answered yet, moves the
// limit only briefly. Let it settle first. ButterCap's timer holds the cap
// meanwhile.
class Limit {
    static constexpr uint32_t none = UINT32_MAX;
    static constexpr int32_t settle_us = 300'000;
    static constexpr int32_t retry_us = 1'000'000;
    uint32_t applied = none;
    uint32_t loosest = none;
    int32_t waited = 0; // negative after a failed update
public:
    template<class Set>
    void update(uint32_t us, uint32_t rate, Set set) noexcept {
        // Apply the first limit and a release at once.
        const bool immediate = waited >= 0 && (!rate || applied == none);
        if (!immediate) {
            // The controller rounds each base rate, so one output target can
            // differ by a microsecond between multipliers.
            if (us + 1 == applied || us == applied + 1) us = applied;
            if (us == applied && !waited) return;
            // A capped frame takes at least its base interval, so counting
            // those needs no clock. Assume 10 ms without a cap.
            waited += rate ? static_cast<int32_t>(1000000000u / rate) : 10'000;
            // Use the loosest recent limit. One that is too low would lower
            // the frame rate, which the timer cannot correct.
            if (waited > settle_us / 2 && us < loosest) loosest = us;
            if (waited < settle_us) return;
            us = loosest;
        }
        waited = 0;
        loosest = none;
        if (us == applied) return;
        if (set(us)) applied = us;
        else waited = -retry_us;
    }
};

enum class Provider { reflex, xell, anti_lag };

constexpr bool compatible(Generator source, Provider provider) noexcept {
    if (source == Generator::xess) return provider == Provider::xell;
    if (source == Generator::dlss || source == Generator::dynamic_dlss ||
        source == Generator::dlss_override)
        return provider == Provider::reflex;
    return true;
}

// In order of preference. A disabled provider, or one this GPU does not
// support, may still owe the game a pass-through sleep/marker.
enum class State { ready, disabled, unsupported, missing };

// Provider descriptors live only until the synchronous begin_frame call.
template<class Call>
struct Candidate {
    Provider provider;
    State state;
    Call call;
};

template<class Call>
inline auto candidate(Provider provider, State state, Call call) {
    return Candidate<Call>{provider, state, call};
}
} // namespace detail

// Supply only contexts initialized by this engine. Try enabled providers
// first, following the game's preference order. Once a call starts, only
// the local deadline timer may make up a shortfall, never a second vendor.
template<class... Candidates>
inline uint32_t begin_frame(fp_context* clock, Generation generation,
                            const Candidates&... candidates) noexcept {
    // An empty pack makes the condition constant, which VS 2022 warns about.
    if constexpr (sizeof...(Candidates) > 0) {
        using detail::State;
        uint32_t rate = 0;
        const auto use = [&](const auto& choice, State state) {
            if (choice.state != state ||
                !detail::compatible(generation.source, choice.provider)) return false;
            rate = choice.call(clock, generation);
            return true;
        };
        for (const auto state : {State::ready, State::disabled, State::unsupported})
            if ((use(candidates, state) || ...)) return rate;
    }
    return fp_begin_frame(clock, generation.multiplier, nullptr, nullptr);
}

// Pass the last successfully applied ffxConfigureDescFrameGeneration.
// FSR 3 generates one frame per application frame in normal operation.
template<class FsrConfig>
constexpr uint32_t fsr3_multiplier(const FsrConfig& settings) noexcept {
    return settings.frameGenerationEnabled && !settings.onlyPresentGenerated ? 2u : 1u;
}

template<class FsrConfig>
constexpr Generation fsr3_generation(const FsrConfig& settings) noexcept {
    return settings.frameGenerationEnabled
        ? Generation{Generator::fsr3, fsr3_multiplier(settings)}
        : Generation::off();
}

#ifdef BUTTERCAP_REFLEX
// The game owns the token, device, Reflex mode and PCL markers. Use this
// instead of a separate slReflexSleep call on the simulation thread.
class Reflex {
    sl::ReflexOptions game;
    detail::Limit limit;
    uint32_t until_check = 0;
    bool supported = false;
public:
    explicit Reflex(const sl::ReflexOptions& original) : game(original) {}
    const sl::ReflexOptions& settings() const noexcept { return game; }
    void configure(const sl::ReflexOptions& original) {
        game = original;
        limit = {};
        until_check = 0;
    }

    // Streamline accepts every call on a GPU without Reflex, and after the
    // driver's sleep has failed. Its state tells them apart. Call this once
    // per frame. It reads the state again every 60 calls, as it can change.
    bool available() noexcept {
        if (!until_check) {
            until_check = 60;
            sl::ReflexState state{};
            supported = slReflexGetState(state) == sl::Result::eOk && state.lowLatencyAvailable;
        }
        --until_check;
        return supported;
    }

    uint32_t begin_frame(fp_context* clock, uint32_t multiplier,
                         const sl::FrameToken& token) noexcept {
        return pace(clock, {Generator::unknown, multiplier}, token, true);
    }

    uint32_t pace(fp_context* clock, Generation generation,
                  const sl::FrameToken& token, bool enabled) noexcept {
        return detail::begin(clock, generation.multiplier, [&](uint32_t rate) {
            // Fixed DLSS FG favours the driver at low base rates. Streamline
            // recommends the Reflex limiter for Dynamic MFG at every rate.
            // Don't look at the count, which falls to 1 for a dropped frame.
            const bool fixed_fg = generation.source == Generator::dlss;
            const bool driver = enabled && (!fixed_fg || rate < 50'000);
            const auto wanted = driver
                ? detail::interval_us(rate, generation.multiplier, game.frameLimitUs)
                : game.frameLimitUs;
            limit.update(wanted, rate, [&](uint32_t us) {
                auto options = game;
                options.frameLimitUs = us;
                return slReflexSetOptions(options) == sl::Result::eOk;
            });
            slReflexSleep(token);
        });
    }
};

inline auto reflex(Reflex* adapter, const sl::FrameToken* token, bool enabled) noexcept {
    using detail::State;
    const auto state = !adapter || !token ? State::missing
        : !adapter->available() ? State::unsupported
        : enabled ? State::ready : State::disabled;
    return detail::candidate(detail::Provider::reflex, state,
        [=](fp_context* clock, Generation generation) {
            return adapter->pace(clock, generation, *token, enabled);
        });
}

template<class Adapter>
inline auto reflex(Adapter* adapter, const sl::FrameToken* token) noexcept {
    using Mode = decltype(adapter->settings().mode);
    return reflex(adapter, token, adapter && adapter->settings().mode != Mode::eOff);
}
#endif

#ifdef BUTTERCAP_DLSSG
// Use the game's existing state query exactly once per real Present.
// numFramesActuallyPresented counts all presents since the previous query.
inline uint32_t dlss_multiplier(const sl::DLSSGState& state) noexcept {
    return detail::checked(state.numFramesActuallyPresented);
}

// Consume the renderer's one state query per real Present. Even if an
// external override changes the requested mode, the observed count wins.
template<class Options, class State>
inline Generation dlss_generation(sl::Result result, const State& state,
                                  const Options& options) noexcept {
    using Mode = decltype(options.mode);
    const bool dynamic = options.mode == Mode::eDynamic;
    const auto source = dynamic ? Generator::dynamic_dlss : Generator::dlss;
    if (result != sl::Result::eOk || state.status != decltype(state.status)::eOk)
        return {source, 0};
    const uint32_t count = dlss_multiplier(state);
    if (options.mode == Mode::eOff && count <= 1) return Generation::off();
    // A count beyond the configured ratio is also possible with a driver
    // override. Use the dynamic-safe policy without changing DLSS options.
    const bool override_ratio = !dynamic && count > 1 &&
        (options.mode == Mode::eOff || count - 1 != options.numFramesToGenerate);
    return {override_ratio ? Generator::dlss_override : source, count};
}

// Only when this is the engine's sole state query. Omitting the optional
// options argument avoids requesting a fresh VRAM estimate on every frame.
template<class Viewport, class Options>
inline Generation sample_dlss(const Viewport& viewport, const Options& options) noexcept {
    sl::DLSSGState state{};
    const auto result = slDLSSGGetState(viewport, state, nullptr);
    return dlss_generation(result, state, options);
}
#endif

#ifdef BUTTERCAP_XELL
class XeLL {
    xell_context_handle_t context;
    xell_sleep_params_t game;
    detail::Limit limit;
public:
    XeLL(xell_context_handle_t handle, xell_sleep_params_t original)
        : context(handle), game(original) {}
    const xell_sleep_params_t& settings() const noexcept { return game; }
    void configure(xell_sleep_params_t original) {
        game = original;
        limit = {};
    }

    // wait_idle must return true only after GPU work has completed.
    template<class WaitIdle>
    uint32_t begin_frame(fp_context* clock, uint32_t multiplier,
                         uint32_t frame_id, WaitIdle wait_idle) noexcept {
        return pace(clock, multiplier, frame_id, wait_idle, true);
    }

    template<class WaitIdle>
    uint32_t pace(fp_context* clock, uint32_t multiplier, uint32_t frame_id,
                  WaitIdle& wait_idle, bool enabled) noexcept {
        return detail::begin(clock, multiplier, [&](uint32_t rate) {
            if (!context) return;
            const auto wanted = enabled
                ? detail::interval_us(rate, multiplier, game.minimumIntervalUs)
                : game.minimumIntervalUs;
            limit.update(wanted, rate, [&](uint32_t us) {
                auto options = game;
                options.minimumIntervalUs = us;
                return wait_idle() && xellSetSleepMode(context, &options) == XELL_RESULT_SUCCESS;
            });
            xellSleep(context, frame_id);
        });
    }
    bool available() const noexcept { return context != nullptr; }
};

template<class WaitIdle>
inline auto xell(XeLL* adapter, uint32_t frame_id, WaitIdle wait_idle, bool enabled) {
    using detail::State;
    const auto state = !adapter || !adapter->available() ? State::missing
        : enabled ? State::ready : State::disabled;
    return detail::candidate(detail::Provider::xell, state,
        [=](fp_context* clock, Generation generation) {
            return adapter->pace(clock, generation.multiplier, frame_id, wait_idle, enabled);
        });
}

template<class Adapter, class WaitIdle>
inline auto xell(Adapter* adapter, uint32_t frame_id, WaitIdle wait_idle) {
    return xell(adapter, frame_id, wait_idle, adapter && adapter->settings().bLowLatencyMode);
}
#endif

#ifdef BUTTERCAP_XESS_FG
inline Generation sample_xess(xefg_swapchain_handle_t swap) noexcept {
    xefg_swapchain_present_status_t status = {};
    if (!swap || static_cast<int>(xefgSwapChainGetLastPresentStatus(swap, &status)) < 0)
        return {Generator::xess, 0};
    return status.isFrameGenEnabled
        ? Generation{Generator::xess, detail::checked(status.framesPresented)}
        : Generation::off();
}

inline uint32_t xess_multiplier(xefg_swapchain_handle_t swap) noexcept {
    return sample_xess(swap).multiplier;
}
#endif

#ifdef BUTTERCAP_ANTILAG2
// Accepts AMD::AntiLag2DX11::Context or AMD::AntiLag2DX12::Context.
// AMD accepts whole FPS only and does not say whether generated frames count,
// so it gets the limit for shown frames. ButterCap's timer covers the rest.
// Keep the game's own cap when lower.
template<class AmdContext>
inline uint32_t anti_lag_frame(fp_context* clock, uint32_t multiplier,
                               AmdContext& context, bool enabled,
                               uint32_t game_fps = 0) noexcept {
    return detail::begin(clock, multiplier, [&](uint32_t rate) {
        const auto shown = detail::shown_rate(rate, multiplier);
        const auto requested_fps = enabled && shown % 1000 == 0
            ? static_cast<uint32_t>(shown / 1000) : 0;
        const auto limit = game_fps && (!requested_fps || game_fps < requested_fps)
            ? game_fps : requested_fps;
        // Argument-dependent lookup selects the correct SDK namespace.
        Update(&context, enabled, limit);
    });
}

template<class AmdContext>
inline auto anti_lag(AmdContext* context, bool enabled, uint32_t game_fps = 0) noexcept {
    using detail::State;
    const auto state = !context ? State::missing
        : enabled ? State::ready : State::disabled;
    return detail::candidate(detail::Provider::anti_lag, state,
        [=](fp_context* clock, Generation generation) {
            return anti_lag_frame(clock, generation.multiplier, *context, enabled, game_fps);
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
