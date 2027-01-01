// C++17 adapter regression test. Compile against the generated buttercap.h
// and the source buttercap_latency.hpp. No vendor runtime or GPU is required.
#include "buttercap.h"
#include <cassert>
#include <cstdio>
#include <type_traits>

struct fp_context {
    uint32_t rate{};
    uint32_t reported{};
    int callbacks{};
    bool handled{};
};
static uint32_t __cdecl simulate(fp_context* clock, uint32_t factor,
                                 fp_sleep_fn sleep, void* user) {
    clock->reported = factor;
    clock->callbacks += sleep != nullptr;
    clock->handled = sleep && sleep(user, clock->rate);
    return clock->rate;
}
static_assert(std::is_same_v<decltype(&simulate), decltype(&fp_begin_frame)>);

namespace sl {
enum class Result { eOk, error };
enum class DLSSGMode { eOn, eOff, eDynamic };
enum class DLSSGStatus { eOk, error };
struct DLSSGOptions { DLSSGMode mode; uint32_t numFramesToGenerate; };
struct DLSSGState { DLSSGStatus status; uint32_t numFramesActuallyPresented; };
struct FrameToken {};
enum class ReflexMode { eOff, eLowLatency };
struct ReflexOptions { uint32_t frameLimitUs; ReflexMode mode; };
}
static uint32_t presented = 2;
static int samples, writes, reflex_sleeps, xell_sleeps, amd_updates;
static uint32_t interval, amd_limit;
static bool fail_set, fail_sleep;
static sl::ReflexMode applied_mode;
static sl::Result slDLSSGGetState(int, sl::DLSSGState& state, const sl::DLSSGOptions* options) {
    ++samples;
    assert(!options);
    state = {sl::DLSSGStatus::eOk, presented};
    return sl::Result::eOk;
}
static sl::Result slReflexSetOptions(const sl::ReflexOptions& o) {
    ++writes;
    if (fail_set) return sl::Result::error;
    applied_mode = o.mode;
    interval = o.frameLimitUs;
    return sl::Result::eOk;
}
static sl::Result slReflexSleep(const sl::FrameToken&) {
    ++reflex_sleeps;
    return fail_sleep ? sl::Result::error : sl::Result::eOk;
}

using xell_context_handle_t = int*;
using xefg_swapchain_handle_t = int*;
struct xell_sleep_params_t { uint32_t minimumIntervalUs; bool bLowLatencyMode; };
struct xefg_swapchain_present_status_t { uint32_t framesPresented, isFrameGenEnabled; };
constexpr int XELL_RESULT_SUCCESS = 0;
static int xellSetSleepMode(int*, const xell_sleep_params_t* settings) {
    interval = settings->minimumIntervalUs;
    return XELL_RESULT_SUCCESS;
}
static int xellSleep(int*, uint32_t id) {
    assert(id == 51);
    ++xell_sleeps;
    return XELL_RESULT_SUCCESS;
}
static int xefgSwapChainGetLastPresentStatus(int* context, xefg_swapchain_present_status_t* value) {
    *value = {presented, *context > 0};
    return *context < 0 ? -1 : 0;
}
constexpr int S_OK = 0;
struct AmdContext {};
static int Update(AmdContext*, bool, uint32_t fps) {
    ++amd_updates;
    amd_limit = fps;
    return S_OK;
}

#define BUTTERCAP_REFLEX
#define BUTTERCAP_DLSSG
#define BUTTERCAP_XELL
#define BUTTERCAP_XESS_FG
#define BUTTERCAP_ANTILAG2
#define fp_begin_frame simulate
#include "buttercap_latency.hpp"
#undef fp_begin_frame

int main() {
    using namespace buttercap;
    fp_context clock{};
    Reflex nvidia({5000, sl::ReflexMode::eLowLatency});
    sl::FrameToken token;
    auto nv = reflex(&nvidia, &token);
    int device = 1;
    XeLL intel(&device, {5000, true});
    int syncs = 0;
    auto xe = xell(&intel, 51, [&] { ++syncs; return true; });
    AmdContext context;
    auto amd = anti_lag(&context, true);

    sl::DLSSGOptions options{sl::DLSSGMode::eOn, 1};
    const auto fixed = sample_dlss(1, options);
    assert(fixed.source == Generator::dlss && fixed.multiplier == 2 && samples == 1);
    clock.rate = 49'999;
    begin_frame(&clock, fixed, xe, amd, nv);
    assert(clock.handled && interval == 20'000 && writes == 1);
    assert(applied_mode == sl::ReflexMode::eLowLatency);
    assert(clock.reported == 2 && reflex_sleeps == 1 && !xell_sleeps && !amd_updates);
    clock.rate = 50'000;
    begin_frame(&clock, fixed, nv);
    assert(!clock.handled && interval == 5000 && writes == 2 && reflex_sleeps == 2);
    clock.rate = 59'940;
    begin_frame(&clock, fixed, nv);
    assert(!clock.handled && writes == 2 && reflex_sleeps == 3);

    presented = 4; // Observed ratio differs from the game's fixed request.
    const auto override_result = sample_dlss(1, options);
    assert(override_result.source == Generator::dlss_override);
    begin_frame(&clock, override_result, nv);
    assert(clock.handled && interval == 16'683 && clock.reported == 4 && samples == 2);
    options.mode = sl::DLSSGMode::eDynamic;
    for (uint32_t count = 1; count <= 8; ++count) {
        presented = count;
        begin_frame(&clock, sample_dlss(1, options), nv);
        assert(clock.handled && clock.reported == count);
    }
    assert(samples == 10 && writes == 3);
    presented = 9;
    assert(sample_dlss(1, options).multiplier == 0);
    sl::DLSSGState state{sl::DLSSGStatus::error, 4};
    assert(dlss_generation(sl::Result::eOk, state, options).multiplier == 0);
    state.status = sl::DLSSGStatus::eOk;
    assert(dlss_generation(sl::Result::error, state, options).multiplier == 0);
    options.mode = sl::DLSSGMode::eOff;
    presented = 1;
    assert(sample_dlss(1, options).source == Generator::off);

    // No second sleep if a selected provider fails. Keep the original cap
    // on release and retry a failed write on the next frame.
    clock.rate = 0;
    begin_frame(&clock, {}, nv);
    assert(interval == 5000);
    clock.rate = 30'000;
    fail_set = true;
    begin_frame(&clock, {}, nv, xe, amd);
    assert(!clock.handled && interval == 5000 && !xell_sleeps && !amd_updates);
    fail_set = false;
    fail_sleep = true;
    begin_frame(&clock, {}, nv, xe, amd);
    assert(!clock.handled && interval == 33'333 && !xell_sleeps && !amd_updates);
    fail_sleep = false;
    nvidia.configure({40'000, sl::ReflexMode::eLowLatency});
    begin_frame(&clock, fixed, nv);
    assert(clock.handled && interval == 40'000);

    presented = 3;
    const auto xess = sample_xess(&device);
    begin_frame(&clock, xess, amd, nv, xe);
    assert(clock.reported == 3 && xell_sleeps == 1 && syncs == 1 && interval == 33'333);
    begin_frame(&clock, xess, xe);
    assert(xell_sleeps == 2 && syncs == 1);
    const int before = clock.callbacks;
    begin_frame(&clock, xess, amd, nv);
    assert(!clock.handled && clock.callbacks == before);
    device = -1;
    assert(sample_xess(&device).multiplier == 0);
    device = 0;
    assert(sample_xess(&device).multiplier == 1);

    struct Fsr { bool frameGenerationEnabled, onlyPresentGenerated; };
    constexpr auto fsr = fsr3_generation(Fsr{true, false});
    static_assert(fsr.multiplier == 2);
    static_assert(fsr3_generation(Fsr{true, true}).multiplier == 1);
    static_assert(fsr3_generation(Fsr{false, false}).source == Generator::off);
    nvidia.configure({5000, sl::ReflexMode::eOff});
    intel.configure({5000, false});
    begin_frame(&clock, fsr, reflex(&nvidia, &token), xell(&intel, 51, [] { return true; }), amd);
    assert(amd_updates == 1 && amd_limit == 30 && clock.handled && clock.reported == 2);
    const int sleeps = reflex_sleeps;
    begin_frame(&clock, fixed, amd, reflex(&nvidia, &token));
    assert(!clock.handled && interval == 5000 && applied_mode == sl::ReflexMode::eOff);
    assert(reflex_sleeps == sleeps + 1 && amd_updates == 1);
    begin_frame(&clock, xess, xell(&intel, 51, [] { return true; }), amd);
    assert(!clock.handled && interval == 5000 && xell_sleeps == 3 && amd_updates == 1);
    clock.rate = 59'940;
    begin_frame(&clock, {}, reflex(&nvidia, nullptr, true), anti_lag(&context, true, 90));
    assert(amd_updates == 2 && amd_limit == 90 && !clock.handled);
    begin_frame(&clock, Generation::off());
    assert(clock.reported == 1 && !clock.handled);
    std::puts("PASS frame generation, Reflex threshold, provider selection and fallback");
}
