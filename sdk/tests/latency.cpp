// C++17 adapter regression test. Compile against the generated buttercap.h
// and the source buttercap_latency.hpp. No vendor runtime or GPU is required.
// It runs in virtual time, so nothing here depends on the speed of this PC.
#include "buttercap.h"
#include <algorithm>
#include <cassert>
#include <cstdio>
#include <cstdlib>
#include <initializer_list>
#include <type_traits>

constexpr int64_t hz = 10'000'000;
static int64_t now = hz; // virtual time in 100 ns ticks
static uint32_t noise = 1;
static int64_t late(uint32_t ticks) { // a repeatable wake-up error
    noise = noise * 1664525 + 1013904223;
    return ticks ? (noise >> 8) % ticks : 0;
}

// The deadline arithmetic of crates/limiter/src/schedule.rs and the order of
// Limiter::pace. The callback must always leave the cap to this timer.
struct fp_context {
    uint32_t rate{};
    uint32_t reported{};
    int callbacks{};
    uint32_t target{};
    int64_t due{};
    int64_t fraction{};
    int64_t held{}; // how long this timer waited after the vendor call
};
static uint32_t __cdecl simulate(fp_context* clock, uint32_t factor,
                                 fp_sleep_fn sleep, void* user) {
    clock->reported = factor;
    if (clock->rate != clock->target) {
        clock->target = clock->rate;
        clock->fraction = 0;
        clock->due = now;
    }
    if (sleep) {
        ++clock->callbacks;
        const int32_t handled = sleep(user, clock->rate);
        assert(!handled);
    }
    clock->held = 0;
    if (!clock->rate) return 0;
    const auto released = now;
    if (now < clock->due) now = clock->due + late(100);
    clock->held = now - released;
    const int64_t whole = hz * 1000 / clock->rate;
    if (now - clock->due > std::min(whole / 8, hz / 1000)) {
        clock->due = now;
        clock->fraction = 0;
    }
    clock->fraction += hz * 1000 % clock->rate;
    clock->due += whole;
    if (clock->fraction >= clock->rate) {
        ++clock->due;
        clock->fraction -= clock->rate;
    }
    return clock->rate;
}
static_assert(std::is_same_v<decltype(&simulate), decltype(&fp_begin_frame)>);

// A vendor limiter. The vendors don't all say which frames they count.
enum class Counts { nothing, rendered, shown };
struct Vendor {
    Counts counts = Counts::nothing;
    bool keeps_phase = false; // or measure from the actual last release
    int64_t last{};
    uint32_t shown = 1; // frames presented since the last release

    void sleep(uint32_t us) {
        if (us && counts != Counts::nothing) {
            const int64_t frames = counts == Counts::shown ? shown : 1;
            const int64_t due = last + int64_t{us} * 10 * frames;
            if (now < due) {
                now = due + late(200);
                last = keeps_phase ? due : now;
            } else last = now;
        }
        shown = 0;
    }
};
static Vendor vendor;

namespace sl {
enum class Result { eOk, error };
enum class DLSSGMode { eOn, eOff, eDynamic };
enum class DLSSGStatus { eOk, error };
struct DLSSGOptions { DLSSGMode mode; uint32_t numFramesToGenerate; };
struct DLSSGState { DLSSGStatus status; uint32_t numFramesActuallyPresented; };
struct FrameToken {};
enum class ReflexMode { eOff, eLowLatency };
struct ReflexOptions { uint32_t frameLimitUs; ReflexMode mode; };
struct ReflexState { bool lowLatencyAvailable; };
}
static uint32_t presented = 2;
static int samples, writes, reflex_sleeps, xell_sleeps, amd_updates, checks;
static uint32_t interval, amd_limit;
static bool fail_set, fail_sleep, fail_state, no_reflex;
static sl::ReflexMode applied_mode;
static sl::Result slDLSSGGetState(int, sl::DLSSGState& state, const sl::DLSSGOptions* options) {
    ++samples;
    assert(!options);
    state = {sl::DLSSGStatus::eOk, presented};
    return sl::Result::eOk;
}
static sl::Result slReflexGetState(sl::ReflexState& state) {
    ++checks;
    state.lowLatencyAvailable = !no_reflex;
    return fail_state ? sl::Result::error : sl::Result::eOk;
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
    vendor.sleep(interval);
    return fail_sleep ? sl::Result::error : sl::Result::eOk;
}

using xell_context_handle_t = int*;
using xefg_swapchain_handle_t = int*;
struct xell_sleep_params_t { uint32_t minimumIntervalUs; bool bLowLatencyMode; };
struct xefg_swapchain_present_status_t { uint32_t framesPresented, isFrameGenEnabled; };
constexpr int XELL_RESULT_SUCCESS = 0;
static int xellSetSleepMode(int*, const xell_sleep_params_t* settings) {
    ++writes;
    if (fail_set) return -1;
    interval = settings->minimumIntervalUs;
    return XELL_RESULT_SUCCESS;
}
static int xellSleep(int*, uint32_t id) {
    assert(id == 51);
    ++xell_sleeps;
    vendor.sleep(interval);
    return XELL_RESULT_SUCCESS;
}
static int xefgSwapChainGetLastPresentStatus(int* context, xefg_swapchain_present_status_t* value) {
    *value = {presented, *context > 0};
    return *context < 0 ? -1 : 0;
}

using HRESULT = long;
struct GUID { unsigned long a; unsigned short b, c; unsigned char d[8]; };
constexpr HRESULT S_OK = 0, E_POINTER = -1;
constexpr bool FAILED(HRESULT hr) { return hr < 0; }
struct IDXGISwapChain {
    HRESULT result;
    unsigned int size;
    HRESULT SetPrivateData(const GUID&, unsigned int bytes, const void*) {
        size = bytes;
        return result;
    }
};
namespace AMD::AntiLag2DX12 {
struct Context { int marks; };
static HRESULT Update(Context*, bool, uint32_t fps) {
    ++amd_updates;
    amd_limit = fps;
    vendor.sleep(fps ? (999'999 + fps) / fps : 0);
    return S_OK;
}
static HRESULT MarkEndOfFrameRendering(Context* context) {
    ++context->marks;
    return S_OK;
}
}

#define BUTTERCAP_REFLEX
#define BUTTERCAP_DLSSG
#define BUTTERCAP_XELL
#define BUTTERCAP_XESS_FG
#define BUTTERCAP_ANTILAG2
#define BUTTERCAP_ANTILAG2_FSR
#define fp_begin_frame simulate
#include "buttercap_latency.hpp"
#undef fp_begin_frame

using namespace buttercap;
static sl::FrameToken token;
static int device = 1;
static AMD::AntiLag2DX12::Context amd_context;

static void adapters() {
    fp_context clock{};
    Reflex nvidia({5000, sl::ReflexMode::eLowLatency});
    const auto nv = [&] { return reflex(&nvidia, &token); };
    XeLL intel(&device, {5000, true});
    int syncs = 0;
    auto xe = xell(&intel, 51, [&] { ++syncs; return true; });
    auto amd = anti_lag(&amd_context, true);
    const auto settle = [&](Generation generation, const auto&... candidates) {
        for (int64_t end = now + hz; now < end;)
            begin_frame(&clock, generation, candidates...);
    };

    // The vendor gets the limit for shown frames, ButterCap's timer the base rate.
    sl::DLSSGOptions options{sl::DLSSGMode::eOn, 1};
    const auto fixed = sample_dlss(1, options);
    assert(fixed.source == Generator::dlss && fixed.multiplier == 2 && samples == 1);
    clock.rate = 45'000;
    begin_frame(&clock, fixed, xe, amd, nv());
    assert(interval == 11'112 && writes == 1);
    assert(applied_mode == sl::ReflexMode::eLowLatency);
    assert(clock.reported == 2 && reflex_sleeps == 1 && !xell_sleeps && !amd_updates);
    clock.rate = 50'000;
    settle(fixed, nv());
    assert(interval == 5000 && writes == 2);
    clock.rate = 59'940;
    settle(fixed, nv());
    presented = 1; // Dropped frames must not hand the cap back to Reflex.
    settle(sample_dlss(1, options), nv());
    assert(interval == 5000 && writes == 2);

    presented = 4; // Observed ratio differs from the game's fixed request.
    clock.rate = 29'970;
    const auto override_result = sample_dlss(1, options);
    assert(override_result.source == Generator::dlss_override);
    settle(override_result, nv());
    assert(interval == 8342 && clock.reported == 4 && writes == 3);
    options.mode = sl::DLSSGMode::eDynamic;
    for (uint32_t count = 1; count <= 8; ++count) {
        presented = count;
        begin_frame(&clock, sample_dlss(1, options), nv());
        assert(clock.reported == count);
        settle(override_result, nv());
    }
    assert(writes == 3);
    presented = 9;
    assert(sample_dlss(1, options).multiplier == 0);
    sl::DLSSGState state{sl::DLSSGStatus::error, 4};
    assert(dlss_generation(sl::Result::eOk, state, options).multiplier == 0);
    state.status = sl::DLSSGStatus::eOk;
    assert(dlss_generation(sl::Result::error, state, options).multiplier == 0);
    options.mode = sl::DLSSGMode::eOff;
    presented = 1;
    assert(sample_dlss(1, options).source == Generator::off);

    // One failed query keeps the limit. Without a count for longer, any
    // limit could be too low, so the vendor gets the game's own.
    begin_frame(&clock, {Generator::dynamic_dlss, 0}, nv());
    settle(override_result, nv());
    assert(interval == 8342 && writes == 3);
    settle(Generation{}, nv());
    assert(interval == 5000 && writes == 4);

    // No second sleep if a selected provider fails. Restore the original cap
    // at once on release and try a failed write again later.
    clock.rate = 30'000;
    settle(Generation::off(), nv());
    assert(interval == 33'334);
    clock.rate = 0;
    begin_frame(&clock, Generation::off(), nv());
    assert(interval == 5000);
    clock.rate = 30'000;
    fail_set = true;
    fail_sleep = true;
    settle(Generation::off(), nv(), xe, amd);
    assert(interval == 5000 && !xell_sleeps && !amd_updates);
    fail_set = false;
    settle(Generation::off(), nv(), xe, amd);
    settle(Generation::off(), nv(), xe, amd);
    assert(interval == 33'334 && !xell_sleeps && !amd_updates);
    fail_sleep = false;
    nvidia.configure({40'000, sl::ReflexMode::eLowLatency});
    begin_frame(&clock, fixed, nv());
    assert(interval == 40'000);

    presented = 3;
    const auto xess = sample_xess(&device);
    begin_frame(&clock, xess, amd, nv(), xe);
    assert(clock.reported == 3 && xell_sleeps == 1 && syncs == 1 && interval == 11'112);
    begin_frame(&clock, xess, xe);
    assert(xell_sleeps == 2 && syncs == 1);
    const int before = clock.callbacks;
    begin_frame(&clock, xess, amd, nv());
    assert(clock.callbacks == before);
    device = -1;
    assert(sample_xess(&device).multiplier == 0);
    device = 0;
    assert(sample_xess(&device).multiplier == 1);
    device = 1;

    // A failing XeLL must not wait for an idle GPU on every frame.
    intel.configure({5000, true});
    fail_set = true;
    syncs = 0;
    const auto start = now;
    while (now < start + 10 * hz) begin_frame(&clock, xess, xe);
    assert(syncs > 5 && syncs <= 11);
    clock.rate = 0;
    for (int i = 0; i < 90; ++i) begin_frame(&clock, xess, xe);
    assert(syncs <= 12);
    fail_set = false;
    for (int i = 0; i < 101; ++i) begin_frame(&clock, xess, xe);
    assert(interval == 5000);
    clock.rate = 30'000;

    struct Fsr { bool frameGenerationEnabled, onlyPresentGenerated; };
    constexpr auto fsr = fsr3_generation(Fsr{true, false});
    static_assert(fsr.multiplier == 2);
    static_assert(fsr3_generation(Fsr{true, true}).multiplier == 1);
    static_assert(fsr3_generation(Fsr{false, false}).source == Generator::off);
    nvidia.configure({5000, sl::ReflexMode::eOff});
    intel.configure({5000, false});
    begin_frame(&clock, fsr, nv(), xell(&intel, 51, [] { return true; }), amd);
    assert(amd_updates == 1 && amd_limit == 60 && clock.reported == 2);
    const int sleeps = reflex_sleeps;
    begin_frame(&clock, fixed, amd, nv());
    assert(interval == 5000 && applied_mode == sl::ReflexMode::eOff);
    assert(reflex_sleeps == sleeps + 1 && amd_updates == 1);
    const int xell_before = xell_sleeps;
    begin_frame(&clock, xess, xell(&intel, 51, [] { return true; }), amd);
    assert(interval == 5000 && xell_sleeps == xell_before + 1 && amd_updates == 1);
    clock.rate = 59'940;
    begin_frame(&clock, Generation::off(), reflex(&nvidia, nullptr, true),
                anti_lag(&amd_context, true, 90));
    assert(amd_updates == 2 && amd_limit == 90);
    begin_frame(&clock, Generation::off());
    assert(clock.reported == 1);

    IDXGISwapChain chain{S_OK, 0};
    assert(fsr_before_present(nullptr, amd_context, true) == E_POINTER);
    assert(fsr_before_present(&chain, amd_context, false) == S_OK && !amd_context.marks);
    assert(fsr_before_present(&chain, amd_context, true) == S_OK && amd_context.marks == 1);
    assert(chain.size == 2 * sizeof(void*));
    chain.result = -2;
    assert(fsr_before_present(&chain, amd_context, true) == -2 && amd_context.marks == 1);
}

// Streamline accepts every call without Reflex. Another provider must still
// run, and Reflex gets its regular call if there is none.
static void availability() {
    fp_context clock{};
    clock.rate = 60'000;
    Reflex nvidia({0, sl::ReflexMode::eLowLatency});
    XeLL intel(&device, {0, true});
    const auto frame = [&](Generation generation) {
        reflex_sleeps = xell_sleeps = amd_updates = 0;
        begin_frame(&clock, generation, reflex(&nvidia, &token),
                    anti_lag(&amd_context, true), xell(&intel, 51, [] { return true; }));
    };
    checks = 0;
    no_reflex = true;
    frame(Generation::off());
    assert(amd_updates == 1 && !reflex_sleeps && checks == 1);
    begin_frame(&clock, Generation::off(), reflex(&nvidia, &token), xell(&intel, 51, [] { return true; }));
    assert(xell_sleeps == 1 && !reflex_sleeps);
    frame({Generator::dlss, 2});
    assert(reflex_sleeps == 1 && !amd_updates && !xell_sleeps);
    begin_frame(&clock, Generation::off(), reflex(&nvidia, &token));
    assert(reflex_sleeps == 2);

    no_reflex = false; // The game created its device after the adapter.
    for (int i = 0; i < 60; ++i) frame(Generation::off());
    assert(reflex_sleeps == 1 && !amd_updates && checks == 2);
    no_reflex = true; // The driver's sleep failed later on.
    for (int i = 0; i < 60; ++i) frame(Generation::off());
    assert(!reflex_sleeps && amd_updates == 1 && checks == 3);
    no_reflex = false;
    nvidia.configure({0, sl::ReflexMode::eLowLatency});
    frame(Generation::off());
    assert(reflex_sleeps == 1);
    fail_state = true;
    for (int i = 0; i < 60; ++i) frame(Generation::off());
    assert(!reflex_sleeps && amd_updates == 1);
    fail_state = false;
}

// A whole game against the vendor limiter above and a controller that answers
// every 100 ms, with an output target of base * multiplier.
enum class Path { timer, reflex, old_reflex, xell, old_xell, anti_lag };
enum class Mode { steady, drops, dynamic };
struct Result {
    double rendered, shown;
    int writes;
    int64_t shortest, longest; // release to release
    double held; // average wait of ButterCap's timer after the vendor
};

static Result play(Path path, Counts counts, bool phase, uint32_t base, uint32_t multiplier,
                   Mode mode, Generator source, int64_t work = hz / 1000) {
    noise = 1;
    vendor = {counts, phase, now, 1};
    interval = 0;
    fp_context clock{};
    Reflex nvidia({0, sl::ReflexMode::eLowLatency});
    XeLL intel(&device, {0, true});
    const auto idle = [] { return true; };
    const uint64_t target = uint64_t{base} * multiplier;
    const auto start = now, warm = start + hz, end = start + 11 * hz;
    int64_t exchange = start, last = 0, held = 0, changed = start, first = 0, shown = 0;
    int frames = 0, writes_before = 0, intervals = 0;
    uint32_t count = multiplier, previous = multiplier;
    Result result{0, 0, 0, INT64_MAX, 0, 0};
    for (uint32_t n = 0; now < end; ++n) {
        if (now >= exchange) {
            exchange = now + hz / 10;
            // Ignoring a single dropped frame is up to the controller.
            const auto factor = clock.reported && mode != Mode::drops ? clock.reported : multiplier;
            clock.rate = static_cast<uint32_t>((target + factor / 2) / factor);
        }
        const Generation generation{source, previous};
        switch (path) {
        case Path::timer: begin_frame(&clock, generation); break;
        case Path::reflex: begin_frame(&clock, generation, reflex(&nvidia, &token)); break;
        case Path::old_reflex: nvidia.begin_frame(&clock, previous, token); break;
        case Path::xell: begin_frame(&clock, generation, xell(&intel, 51, idle)); break;
        case Path::old_xell: intel.begin_frame(&clock, previous, 51, idle); break;
        case Path::anti_lag: begin_frame(&clock, generation, anti_lag(&amd_context, true)); break;
        }
        if (now < warm) writes_before = writes;
        else if (!first) first = now;
        // Leave out the time in which the controller can't know the new mode.
        else if (now - changed > 4 * hz / 10 || mode != Mode::dynamic) {
            result.shortest = std::min(result.shortest, now - last);
            result.longest = std::max(result.longest, now - last);
            shown += previous;
            held += now - last;
            result.held += static_cast<double>(clock.held);
            ++intervals;
        }
        last = now;
        ++frames;
        now += work;
        // The count is known once the frame has been presented.
        if (mode == Mode::dynamic && now - changed >= hz) {
            changed = now;
            count = count % 4 + 1;
        }
        previous = mode == Mode::drops && n % 7 == 3 ? 1 : count;
        vendor.shown += previous;
    }
    const double seconds = static_cast<double>(held) / hz;
    result.rendered = intervals / seconds;
    result.shown = static_cast<double>(shown) / seconds;
    result.writes = writes - writes_before;
    result.held /= intervals * 10.0; // microseconds
    return result;
}

static int runs;
static void expect(bool pass, const char* what, Path path, Counts counts, bool phase,
                   uint32_t base, uint32_t multiplier, const Result& r) {
    ++runs;
    if (pass) return;
    std::printf("FAIL %s: path %d, counts %d, phase %d, base %u at %ux\n"
                "  rendered %.3f, shown %.3f, writes %d, interval %lld to %lld, held %.1f us\n",
                what, static_cast<int>(path), static_cast<int>(counts), phase, base, multiplier,
                r.rendered, r.shown, r.writes, static_cast<long long>(r.shortest),
                static_cast<long long>(r.longest), r.held);
    std::exit(1);
}
static bool close(double value, double wanted) {
    return value > wanted * 0.99 && value < wanted * 1.0005;
}

static void pacing() {
    for (const auto path : {Path::timer, Path::reflex, Path::old_reflex, Path::xell, Path::old_xell, Path::anti_lag})
    for (const auto counts : {Counts::nothing, Counts::rendered, Counts::shown})
    for (const bool phase : {false, true})
    for (const uint32_t base : {30'000u, 45'000u, 49'500u, 59'940u, 90'000u, 120'000u, 138'000u, 240'000u})
    for (uint32_t multiplier = 1; multiplier <= 4; ++multiplier) {
        const bool nvidia = path == Path::reflex || path == Path::old_reflex;
        const auto fixed = multiplier == 1 ? Generator::off
            : nvidia ? Generator::dlss : path == Path::xell ? Generator::xess : Generator::unknown;
        const double fps = base / 1000.0;
        const auto report = [&](bool pass, const char* what, const Result& r) {
            expect(pass, what, path, counts, phase, base, multiplier, r);
        };
        const auto alone = play(Path::timer, counts, phase, base, multiplier, Mode::steady, fixed);
        const auto r = play(path, counts, phase, base, multiplier, Mode::steady, fixed);
        report(close(r.rendered, fps) && close(r.shown, fps * multiplier), "steady", r);
        report(r.writes == 0, "steady writes", r);
        // Two limiters at one rate: no more jitter than either has alone
        // (10 us for the timer, 20 us for the vendor), and no second wait.
        report(r.longest - r.shortest <= std::max<int64_t>(alone.longest - alone.shortest, 400) + 20,
               "jitter", r);
        const bool vendor_paces = path != Path::timer &&
            (counts == Counts::shown || (counts == Counts::rendered && multiplier == 1)) &&
            !(path == Path::reflex && multiplier > 1 && base >= 50'000) &&
            !(path == Path::anti_lag && base * multiplier % 1000);
        report(!vendor_paces || r.held <= 20, "second wait", r);

        if (multiplier > 1) {
            const auto d = play(path, counts, phase, base, multiplier, Mode::drops, fixed);
            report(close(d.rendered, fps), "drops", d);
            report(path == Path::anti_lag || d.writes == 0, "drop writes", d);
        }
        // A frame that takes longer than the cap must not wait at all.
        const int64_t slow = hz * 1000 / base * 5 / 4;
        const auto s = play(path, counts, phase, base, multiplier, Mode::steady, fixed, slow);
        report(s.longest == slow && s.held == 0, "slower than the cap", s);

        if (path == Path::anti_lag || base * multiplier < 120'000) continue;
        const auto m = play(path, counts, phase, base, multiplier, Mode::dynamic,
                            nvidia ? Generator::dynamic_dlss : fixed);
        report(close(m.shown, fps * multiplier), "changing multiplier", m);
        report(m.writes == 0, "changing multiplier writes", m);
    }
}

int main() {
    adapters();
    availability();
    pacing();
    std::printf("PASS frame generation, Reflex threshold, provider selection, fallback and %d pacing checks\n", runs);
}
