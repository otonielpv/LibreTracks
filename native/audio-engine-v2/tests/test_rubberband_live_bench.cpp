// Banco del motor en directo con voces R3 / Bungee. Solo corre con LT_BENCH=1
// (mide, no comprueba). Imita una canción de 20 pistas con warp y tono:
// TrackRenderer + BungeeVoiceManager en un solo hilo, bloques de 512.
#include "test_audio_fixtures.h"

#include <doctest/doctest.h>
#include <lt_engine/pitch/bungee_voice_manager.h>
#include <lt_engine/pitch/pitch_backend.h>
#include <lt_engine/pitch/voice_priming.h>
#include <lt_engine/render/track_renderer.h>
#include <lt_engine/session/session.h>
#include <lt_engine/sources/source_manager.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <random>
#include <atomic>
#include <thread>
#include <vector>
#if defined(_WIN32)
#include <windows.h>
#include <psapi.h>
#endif

using namespace lt;

namespace {
constexpr int kSR = 48000;
const int kBlock = std::getenv("LT_BLOCK") ? std::atoi(std::getenv("LT_BLOCK")) : 512;

Session make_session(int tracks, SourceManager& sm, double ratio_bpm, int semis) {
    Session s;
    s.id = "s";
    s.sample_rate = kSR;
    Song song;
    song.id = "song1";
    song.start_frame = 0;
    song.end_frame = kSR * 60;
    song.bpm = 67.5;
    Region region;
    region.id = "region1";
    region.start_frame = 0;
    region.end_frame = kSR * 60;
    region.warp_enabled = true;
    region.warp_source_bpm = ratio_bpm;
    region.transpose_semitones = semis;
    song.regions.push_back(region);
    std::mt19937 rng(7);
    std::uniform_real_distribution<float> dist(-0.2f, 0.2f);
    for (int i = 0; i < tracks; ++i) {
        const Id id = "src" + std::to_string(i);
        Source src;
        src.id = id;
        s.sources.push_back(src);
        std::vector<float> data(static_cast<std::size_t>(kSR) * 60 * 2);
        float tone = 0.0f;
        for (std::size_t f = 0; f < data.size() / 2; ++f) {
            tone += 0.01f * (1 + i % 7);
            const float v = 0.2f * std::sin(tone) + dist(rng) * 0.3f;
            data[2 * f] = v;
            data[2 * f + 1] = v;
        }
        sm.register_source(id, "");
        REQUIRE(sm.store_decoded_source(id, data, 2, kSR, kSR * 60).is_ok());
        Track t;
        t.id = "trk" + std::to_string(i);
        t.kind = TrackKind::Audio;
        t.transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
        t.clips.push_back(Clip{"clip" + std::to_string(i), id, 0, 0, kSR * 60});
        song.tracks.push_back(t);
    }
    s.songs.push_back(song);
    return s;
}

struct Stats { double avg, p99, mx; int over; };

Stats run(PitchBackend backend, int tracks, double ratio_bpm, int semis, int blocks) {
    pitch_backend::set(backend);
    SourceManager sm;
    Session session = make_session(tracks, sm, ratio_bpm, semis);
    BungeeVoiceManager mgr;
    REQUIRE(mgr.prepare(kSR, 2, kBlock));
    const auto t_build = std::chrono::steady_clock::now();
    mgr.rebuild_for_session(session, sm, 0);
    const double build_ms = std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - t_build).count();
    std::vector<TrackRenderer> renderers(static_cast<std::size_t>(tracks));
    for (auto& r : renderers) r.prepare(kBlock);
    std::vector<float> L(kBlock), R(kBlock);
    std::vector<double> times;
    const double budget_us = 1e6 * kBlock / kSR;
    int over = 0;
    Frame cursor = kSR * 2;
    const auto& song = session.songs[0];
    for (int b = 0; b < blocks; ++b) {
        const auto t0 = std::chrono::steady_clock::now();
        for (int i = 0; i < tracks; ++i) {
            std::fill(L.begin(), L.end(), 0.0f);
            std::fill(R.begin(), R.end(), 0.0f);
            float* out[2] = {L.data(), R.data()};
            renderers[static_cast<std::size_t>(i)].render(
                song.tracks[static_cast<std::size_t>(i)], cursor, kBlock, out, 2, sm,
                &mgr, kSR, semis, &song);
        }
        const double us = std::chrono::duration<double, std::micro>(
            std::chrono::steady_clock::now() - t0).count();
        cursor += kBlock;
        if (b >= 20) { times.push_back(us); if (us > budget_us) ++over; }
    }
    std::sort(times.begin(), times.end());
    double sum = 0; for (double t : times) sum += t;
    const Stats st{sum / times.size() / budget_us * 100.0,
                   times[times.size() * 99 / 100] / budget_us * 100.0,
                   times.back() / budget_us * 100.0, over};
    std::fprintf(stderr, "  build %.0f ms\n", build_ms);
    return st;
}
} // namespace

// Salto: coste de armar las voces del destino y qué se oye en los primeros bloques.
void jump_bench(PitchBackend backend, int tracks) {
    pitch_backend::set(backend);
    SourceManager sm;
    Session session = make_session(tracks, sm, 70.0, 3);
    BungeeVoiceManager mgr;
    REQUIRE(mgr.prepare(kSR, 2, kBlock));
    mgr.rebuild_for_session(session, sm, kSR * 2);
    std::vector<TrackRenderer> renderers(static_cast<std::size_t>(tracks));
    for (auto& r : renderers) r.prepare(kBlock);
    const auto& song = session.songs[0];
    std::vector<float> L(kBlock), R(kBlock);
    auto render_block = [&](Frame at, double* rms_out) {
        std::vector<float> mixL(kBlock, 0.0f);
        for (int i = 0; i < tracks; ++i) {
            std::fill(L.begin(), L.end(), 0.0f);
            std::fill(R.begin(), R.end(), 0.0f);
            float* out[2] = {L.data(), R.data()};
            renderers[static_cast<std::size_t>(i)].render(
                song.tracks[static_cast<std::size_t>(i)], at, kBlock, out, 2, sm,
                &mgr, kSR, 3, &song);
            for (int k = 0; k < kBlock; ++k) mixL[static_cast<std::size_t>(k)] += L[static_cast<std::size_t>(k)];
        }
        double e = 0; for (float v : mixL) e += static_cast<double>(v) * v;
        *rms_out = std::sqrt(e / kBlock);
    };
    Frame cursor = kSR * 2;
    double rms = 0;
    for (int b = 0; b < 60; ++b) { render_block(cursor, &rms); cursor += kBlock; }
    const double steady = rms;
    const Frame target = kSR * 20;
    const auto t0 = std::chrono::steady_clock::now();
    auto prepared = mgr.build_seek_voice_map(target, session, sm);
    const double ms = std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - t0).count();
    REQUIRE(prepared);
    mgr.swap_in_prepared_voices(*prepared);   // el motor lo publica entre bloques
    cursor = target;
    std::fprintf(stderr, "  salto %2d pistas: armar voces %.0f ms; rms estable %.3f; rms por bloque tras saltar:", tracks, ms, steady);
    for (int b = 0; b < 12; ++b) {
        const auto tb = std::chrono::steady_clock::now();
        render_block(cursor, &rms);
        const double us = std::chrono::duration<double, std::micro>(std::chrono::steady_clock::now() - tb).count();
        std::fprintf(stderr, " %.2f(%.0f%%)", rms, us / (1e6 * kBlock / kSR) * 100.0);
        cursor += kBlock;
    }
    std::fprintf(stderr, "\n");
}

// Igual que el banco anterior pero repartiendo las pistas entre hilos, como el
// pool del mezclador (barrera por bloque): mide el tiempo de PARED del bloque.
Stats run_threads(PitchBackend backend, int tracks, int threads, int blocks) {
    pitch_backend::set(backend);
    SourceManager sm;
    Session session = make_session(tracks, sm, 70.0, 3);
    BungeeVoiceManager mgr;
    REQUIRE(mgr.prepare(kSR, 2, kBlock));
    mgr.rebuild_for_session(session, sm, 0);
    std::vector<TrackRenderer> renderers(static_cast<std::size_t>(tracks));
    for (auto& r : renderers) r.prepare(kBlock);
    const auto& song = session.songs[0];
    std::atomic<int> go{0}, done{0}, next{0};
    std::atomic<bool> quit{false};
    Frame cursor = kSR * 2;
    auto work = [&](int /*id*/) {
        std::vector<float> L(kBlock), R(kBlock);
        int seen = 0;
        for (;;) {
            while (go.load(std::memory_order_acquire) == seen) {
                if (quit.load()) return;
                std::this_thread::yield();
            }
            seen = go.load(std::memory_order_acquire);
            for (;;) {
                const int i = next.fetch_add(1);
                if (i >= tracks) break;
                std::fill(L.begin(), L.end(), 0.0f);
                std::fill(R.begin(), R.end(), 0.0f);
                float* out[2] = {L.data(), R.data()};
                renderers[static_cast<std::size_t>(i)].render(
                    song.tracks[static_cast<std::size_t>(i)], cursor, kBlock, out, 2, sm,
                    &mgr, kSR, 3, &song);
            }
            done.fetch_add(1, std::memory_order_acq_rel);
        }
    };
    std::vector<std::thread> pool;
    for (int t = 1; t < threads; ++t) pool.emplace_back(work, t);
    std::vector<double> times;
    const double budget_us = 1e6 * kBlock / kSR;
    int over = 0;
    for (int b = 0; b < blocks; ++b) {
        const auto t0 = std::chrono::steady_clock::now();
        next.store(0); done.store(0);
        go.fetch_add(1, std::memory_order_acq_rel);
        // el director trabaja también
        std::vector<float> L(kBlock), R(kBlock);
        for (;;) {
            const int i = next.fetch_add(1);
            if (i >= tracks) break;
            std::fill(L.begin(), L.end(), 0.0f);
            std::fill(R.begin(), R.end(), 0.0f);
            float* out[2] = {L.data(), R.data()};
            renderers[static_cast<std::size_t>(i)].render(
                song.tracks[static_cast<std::size_t>(i)], cursor, kBlock, out, 2, sm,
                &mgr, kSR, 3, &song);
        }
        while (done.load(std::memory_order_acquire) < threads - 1) std::this_thread::yield();
        const double us = std::chrono::duration<double, std::micro>(
            std::chrono::steady_clock::now() - t0).count();
        cursor += kBlock;
        if (b >= 20) { times.push_back(us); if (us > budget_us) ++over; }
    }
    quit.store(true);
    for (auto& t : pool) t.join();
    std::sort(times.begin(), times.end());
    double sum = 0; for (double t : times) sum += t;
    return Stats{sum / times.size() / budget_us * 100.0,
                 times[times.size() * 99 / 100] / budget_us * 100.0,
                 times.back() / budget_us * 100.0, over};
}

TEST_CASE("bench: hilos" * doctest::skip(!std::getenv("LT_BENCH"))) {
    struct B { PitchBackend b; const char* n; } backends[] = {
        {PitchBackend::Bungee, "bungee"},
        {PitchBackend::RubberBandFast, "r3-fast"},
        {PitchBackend::RubberBandQuality, "r3-default"}};
    for (int threads : {4, 8}) {
        for (const auto& b : backends) {
            const Stats s = run_threads(b.b, 24, threads, 500);
            std::fprintf(stderr, "%-10s 24 pistas %d hilos: media %.1f%%  p99 %.1f%%  max %.1f%%  bloques >100%%: %d\n",
                         b.n, threads, s.avg, s.p99, s.mx, s.over);
        }
    }
    pitch_backend::set(PitchBackend::Bungee);
}

TEST_CASE("bench: armar una voz por fases" * doctest::skip(!std::getenv("LT_BENCH"))) {
    std::vector<float> mono(static_cast<std::size_t>(kSR) * 30);
    float ph = 0; for (auto& v : mono) { ph += 0.03f; v = 0.2f * std::sin(ph); }
    const voice_priming::SourceSpanReader reader = [&](Frame start, int frames, float* const* into) {
        for (int i = 0; i < frames; ++i) {
            const Frame p = start + i;
            const float v = (p >= 0 && p < static_cast<Frame>(mono.size())) ? mono[static_cast<std::size_t>(p)] : 0.0f;
            into[0][i] = v; into[1][i] = v;
        }
        return frames;
    };
    const double ratio = 70.0 / 67.5, pitch = std::pow(2.0, 3.0 / 12.0);
    const int max_in = kBlock * 4;
    for (PitchBackend b : {PitchBackend::Bungee, PitchBackend::RubberBandFast, PitchBackend::RubberBandQuality}) {
        double t_cfg = 0, t_warm = 0, t_align = 0;
        const int n = 10;
        for (int k = 0; k < n; ++k) {
            BungeePitchVoice v;
            auto t0 = std::chrono::steady_clock::now();
            REQUIRE(v.configure(kSR, 2, max_in, b));
            auto t1 = std::chrono::steady_clock::now();
            voice_priming::warm(v, kSR, 2, max_in, ratio, pitch);
            auto t2 = std::chrono::steady_clock::now();
            (void)voice_priming::align_on_source(v, static_cast<Frame>(mono.size()), reader,
                                                 kSR * 5, 2, max_in, pitch, ratio);
            auto t3 = std::chrono::steady_clock::now();
            t_cfg += std::chrono::duration<double, std::milli>(t1 - t0).count();
            t_warm += std::chrono::duration<double, std::milli>(t2 - t1).count();
            t_align += std::chrono::duration<double, std::milli>(t3 - t2).count();
        }
        std::fprintf(stderr, "backend %d: configure %.1f ms  warm %.1f ms  align %.1f ms  (por voz)\n",
                     static_cast<int>(b), t_cfg / n, t_warm / n, t_align / n);
    }
}

#if defined(_WIN32)
TEST_CASE("bench: memoria por voz" * doctest::skip(!std::getenv("LT_BENCH"))) {
    auto private_bytes = [] {
        PROCESS_MEMORY_COUNTERS_EX pmc{};
        GetProcessMemoryInfo(GetCurrentProcess(), reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&pmc), sizeof(pmc));
        return static_cast<double>(pmc.PrivateUsage);
    };
    std::vector<float> zeros(4096 * 2, 0.0f);
    for (PitchBackend b : {PitchBackend::Bungee, PitchBackend::RubberBandFast, PitchBackend::RubberBandQuality}) {
        const double before = private_bytes();
        std::vector<std::unique_ptr<BungeePitchVoice>> voices;
        for (int i = 0; i < 100; ++i) {
            auto v = std::make_unique<BungeePitchVoice>();
            REQUIRE(v->configure(kSR, 2, kBlock * 4, b));
            voice_priming::warm(*v, kSR, 2, kBlock * 4, 1.0, 1.1);
            voices.push_back(std::move(v));
        }
        const double after = private_bytes();
        std::fprintf(stderr, "backend %d: %.2f MB por voz\n", static_cast<int>(b), (after - before) / 100.0 / 1048576.0);
    }
}
#endif

TEST_CASE("bench: saltos" * doctest::skip(!std::getenv("LT_BENCH"))) {
    for (PitchBackend b : {PitchBackend::Bungee, PitchBackend::RubberBandFast, PitchBackend::RubberBandQuality}) {
        std::fprintf(stderr, "backend %d\n", static_cast<int>(b));
        jump_bench(b, 20);
    }
    pitch_backend::set(PitchBackend::Bungee);
}

TEST_CASE("bench: motor en directo, una canción de 20 pistas con warp y tono" * doctest::skip(!std::getenv("LT_BENCH"))) {
    struct B { PitchBackend b; const char* n; } backends[] = {
        {PitchBackend::Bungee, "bungee"},
        {PitchBackend::RubberBandFast, "r3-fast"},
        {PitchBackend::RubberBandQuality, "r3-default"}};
    for (int tracks : {9, 20}) {
        for (const auto& b : backends) {
            const Stats s = run(b.b, tracks, 70.0, 3, 400);
            std::fprintf(stderr, "%-10s %2d pistas: media %.1f%%  p99 %.1f%%  max %.1f%%  bloques >100%%: %d\n",
                         b.n, tracks, s.avg, s.p99, s.mx, s.over);
        }
    }
    pitch_backend::set(PitchBackend::Bungee);
}
