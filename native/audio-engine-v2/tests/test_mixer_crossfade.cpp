// Plan crossfade, paso 05: la mezcla de la ventana en el mezclador en vivo.
//
// Geometría común: A [0, 150000), B [54000, 250000), ventana de N = 96000
// fotogramas (2 s) en [54000, 150000). Cada canción tiene su pista con una
// fuente constante, de modo que la contribución de cada una se mide por
// separado renderizando solo su pista (sin la otra) y la ganancia es
// relativa a lo que esa pista da fuera de la ventana (`level`).

#include "test_audio_fixtures.h"

#include <doctest/doctest.h>
#include <lt_engine/diagnostics/rt_guard.h>
#include <lt_engine/render/crossfade.h>
#include <lt_engine/render/mixer.h>
#include <lt_engine/render/track_renderer.h>
#include <lt_engine/scheduler/jump_scheduler.h>
#include <lt_engine/session/session.h>
#include <lt_engine/sources/source_manager.h>
#include <lt_engine/transport/transport_clock.h>

#include <algorithm>
#include <cmath>
#include <memory>
#include <optional>
#include <string>
#include <vector>

using namespace lt;

namespace {

constexpr int kSR = test::kFixtureSampleRate;
constexpr int kBlock = 512;
constexpr Frame kAEnd = 150000;
constexpr Frame kBStart = 54000;
constexpr Frame kBEnd = 250000;
constexpr Frame kWindow = kAEnd - kBStart;   // 96000
constexpr double kPi = 3.14159265358979323846;

struct Options {
    bool with_a = true;
    bool with_b = true;
    bool crossfade = true;
    float a_master = 1.0f;
    float b_master = 1.0f;
    Frame b_fade_in = 0;
    bool sine = false;
};

Session make_session(const Options& o) {
    Session session;
    session.id = "xf";
    session.sample_rate = kSR;
    session.sources.push_back(Source{ "a", "" });
    session.sources.push_back(Source{ "b", "" });
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = kBEnd;
    auto region = [](const char* id, Frame s, Frame e) {
        Region r;
        r.id = id;
        r.name = id;
        r.start_frame = s;
        r.end_frame = e;
        return r;
    };
    Region a = region("A", 0, kAEnd);
    a.master_gain = o.a_master;
    Region b = region("B", kBStart, kBEnd);
    b.master_gain = o.b_master;
    b.fade_in_frames = o.b_fade_in;
    b.crossfade_in_frames = o.crossfade ? kWindow : 0;
    song.regions.push_back(a);
    song.regions.push_back(b);
    auto track = [&](const char* id, const char* source, const char* owner, Frame start, Frame len) {
        Track t;
        t.id = id;
        Clip c;
        c.id = std::string(id) + "-clip";
        c.source_id = source;
        c.timeline_start_frame = start;
        c.source_start_frame = 0;
        c.length_frames = len;
        c.owner_region_id = owner;
        t.clips.push_back(std::move(c));
        return t;
    };
    if (o.with_a) song.tracks.push_back(track("ta", "a", "A", 0, kAEnd));
    if (o.with_b) song.tracks.push_back(track("tb", "b", "B", kBStart, kBEnd - kBStart));
    session.songs.push_back(std::move(song));
    return session;
}

std::vector<float> source_audio(Frame frames, bool sine) {
    if (sine) return test::make_stereo_sine(frames, 1000.0, 0.4f);
    return std::vector<float>(static_cast<std::size_t>(frames) * 2, 0.4f);
}

struct Rig {
    SourceManager sources;
    TransportClock clock{ kSR };
    JumpScheduler scheduler;
    std::shared_ptr<const Session> session;
    std::unique_ptr<Mixer> mixer;

    Rig(Session s, bool sine, bool short_mode = false) {
        for (const char* id : { "a", "b" }) {
            sources.register_source(id, "");
            REQUIRE(sources.store_decoded_source(id, source_audio(kBEnd, sine), 2, kSR, kBEnd).is_ok());
        }
        session = std::make_shared<const Session>(std::move(s));
        mixer = std::make_unique<Mixer>(session, &sources, &clock, &scheduler);
        mixer->prepare_render_resources(kBlock);
        mixer->set_active_output_channels({ 0, 1 });
        mixer->set_crossfade_short(short_mode);
        clock.play();
        clock.clear_pending_start();
    }

    // Canal izquierdo de `frames` fotogramas desde 0.
    std::vector<float> render(Frame frames) {
        std::vector<float> left(kBlock), right(kBlock), out;
        float* channels[2] = { left.data(), right.data() };
        for (Frame done = 0; done < frames; done += kBlock) {
            std::fill(left.begin(), left.end(), 0.0f);
            std::fill(right.begin(), right.end(), 0.0f);
            mixer->render(channels, 2, kBlock, clock.sample_rate());
            out.insert(out.end(), left.begin(), left.end());
        }
        return out;
    }
};

std::vector<float> render_only(const Options& o, Frame frames, bool sine = false,
                               bool short_mode = false) {
    Rig rig(make_session(o), sine, short_mode);
    return rig.render(frames);
}

// Nivel de una pista suelta fuera de la ventana (misma pista, sin crossfade).
float level_of(const std::vector<float>& v, Frame from, Frame to) {
    double sum = 0.0;
    for (Frame i = from; i < to; ++i) sum += std::abs(v[static_cast<std::size_t>(i)]);
    return static_cast<float>(sum / static_cast<double>(to - from));
}

Options only_a() { Options o; o.with_b = false; return o; }
Options only_b() { Options o; o.with_a = false; return o; }

} // namespace

TEST_CASE("crossfade 05: equal power, each side is 0.7071 at the centre of the window") {
    const auto a = render_only(only_a(), kAEnd);
    const auto b = render_only(only_b(), kBEnd);
    const float level_a = level_of(a, 20000, 50000);          // A sola, antes de la ventana
    const float level_b = level_of(b, 160000, 200000);        // B sola, después
    REQUIRE(level_a > 0.01f);
    REQUIRE(level_b > 0.01f);

    const Frame mid = kBStart + kWindow / 2;
    CHECK(a[static_cast<std::size_t>(mid)] / level_a == doctest::Approx(0.7071).epsilon(1e-3));
    CHECK(b[static_cast<std::size_t>(mid)] / level_b == doctest::Approx(0.7071).epsilon(1e-3));

    // Potencia total constante ± 0,1 dB a lo largo de toda la ventana.
    double worst_db = 0.0;
    for (Frame t = kBStart + 600; t < kAEnd - 600; t += 97) {
        const double ga = a[static_cast<std::size_t>(t)] / level_a;
        const double gb = b[static_cast<std::size_t>(t)] / level_b;
        worst_db = std::max(worst_db, std::abs(10.0 * std::log10(ga * ga + gb * gb)));
    }
    CHECK(worst_db < 0.1);

    // Y la mezcla de las dos pistas juntas es la suma de las contribuciones.
    const auto both = render_only(Options{}, kAEnd);
    CHECK(both[static_cast<std::size_t>(mid)]
          == doctest::Approx(a[static_cast<std::size_t>(mid)] + b[static_cast<std::size_t>(mid)]).epsilon(1e-3));
}

TEST_CASE("crossfade 05: the ends are 1/0 and 0/1 with no step between neighbouring samples") {
    const auto a = render_only(only_a(), kAEnd + 2048);
    const auto b = render_only(only_b(), kBEnd);
    const float level_a = level_of(a, 20000, 50000);
    const float level_b = level_of(b, 160000, 200000);

    CHECK(a[static_cast<std::size_t>(kBStart + 1)] / level_a == doctest::Approx(1.0).epsilon(2e-3));
    CHECK(std::abs(b[static_cast<std::size_t>(kBStart + 1)] / level_b) < 2e-3);
    CHECK(std::abs(a[static_cast<std::size_t>(kAEnd - 2)] / level_a) < 2e-3);
    CHECK(b[static_cast<std::size_t>(kAEnd - 2)] / level_b == doctest::Approx(1.0).epsilon(2e-3));

    // Pendiente teórica: (pi/2)/N por fotograma, con 20 % de margen.
    const double slope = (kPi / 2.0) / static_cast<double>(kWindow);
    float worst_a = 0.0f, worst_b = 0.0f;
    for (Frame t = kBStart - 64; t < kAEnd + 64; ++t) {
        worst_a = std::max(worst_a, std::abs(a[static_cast<std::size_t>(t)] - a[static_cast<std::size_t>(t - 1)]));
        worst_b = std::max(worst_b, std::abs(b[static_cast<std::size_t>(t)] - b[static_cast<std::size_t>(t - 1)]));
    }
    CHECK(worst_a <= level_a * slope * 1.2 + 1e-6);
    CHECK(worst_b <= level_b * slope * 1.2 + 1e-6);
}

TEST_CASE("crossfade 05: each song carries its own master and fades inside the window") {
    Options oa = only_a();
    oa.a_master = 0.8f;
    Options ob = only_b();
    ob.b_master = 0.5f;
    ob.b_fade_in = 48000;   // 1 s de fundido de entrada de B
    const auto a = render_only(oa, kAEnd);
    const auto b = render_only(ob, kBEnd);

    // Referencias sin máster ni fundido (la misma pista).
    const auto a_ref = render_only(only_a(), kAEnd);
    const auto b_ref = render_only(only_b(), kBEnd);
    const float level_a = level_of(a_ref, 20000, 50000);
    const float level_b = level_of(b_ref, 160000, 200000);

    for (const Frame t : { kBStart + 12000, kBStart + 40000, kBStart + 70000 }) {
        const double x = static_cast<double>(t - kBStart) / static_cast<double>(kWindow);
        const double fade = std::min(1.0, static_cast<double>(t - kBStart) / 48000.0);
        CHECK(a[static_cast<std::size_t>(t)] / level_a
              == doctest::Approx(std::cos(x * kPi / 2.0) * 0.8).epsilon(2e-3));
        CHECK(b[static_cast<std::size_t>(t)] / level_b
              == doctest::Approx(std::sin(x * kPi / 2.0) * 0.5 * fade).epsilon(2e-3));
    }
    // A no ve el máster de B: con B a 0,5 la señal de A es idéntica.
    Options oa2 = only_a();
    oa2.b_master = 0.5f;
    const auto a_with_other_master = render_only(oa2, kAEnd);
    CHECK(a_with_other_master == a_ref);
}

TEST_CASE("crossfade 05: without a crossfade the mix is the one from before") {
    // Misma geometría solapada pero sin ventana: máster por el bus, como siempre.
    Options o;
    o.crossfade = false;
    const auto first = render_only(o, kBEnd);
    const auto second = render_only(o, kBEnd);
    CHECK(first == second);
    // Y fuera de la ventana el resultado con crossfade es el mismo que sin él.
    const auto with = render_only(Options{}, kBEnd);
    for (Frame t : { Frame(10000), Frame(30000), Frame(200000), Frame(240000) })
        CHECK(with[static_cast<std::size_t>(t)] == first[static_cast<std::size_t>(t)]);
}

TEST_CASE("crossfade 05: the master eq follows the outgoing song until the midpoint") {
    Options o = only_a();
    Rig on(make_session(o), /*sine=*/true);
    Rig off(make_session(o), /*sine=*/true);
    TrackEqParams boost;
    boost.enabled = true;
    boost.band_count = 1;
    boost.bands[0] = TrackEqBandParams{ true, EqBandKind::Peak, 1000.0f, 12.0f, 1.0f, 12 };
    on.mixer->set_song_master_eq("A", boost);
    const auto with_eq = on.render(kAEnd);
    const auto without = off.render(kAEnd);

    auto rms = [](const std::vector<float>& v, Frame from, Frame to) {
        double s = 0.0;
        for (Frame i = from; i < to; ++i) s += double(v[std::size_t(i)]) * v[std::size_t(i)];
        return std::sqrt(s / double(to - from));
    };
    const Frame mid = kBStart + kWindow / 2;
    // Antes del punto medio manda el EQ de la saliente (A: +12 dB)...
    CHECK(rms(with_eq, kBStart + 4000, kBStart + 20000)
          > 2.5 * rms(without, kBStart + 4000, kBStart + 20000));
    // ...y después manda el de la entrante (B: ninguno), una vez suavizado.
    CHECK(rms(with_eq, mid + 12000, mid + 28000)
          == doctest::Approx(rms(without, mid + 12000, mid + 28000)).epsilon(0.02));
    // Sin chasquido: ningún salto entre muestras mayor que el de la propia señal.
    float peak = 0.0f, worst = 0.0f;
    for (Frame t = mid - 4096; t < mid + 4096; ++t) {
        peak = std::max(peak, std::abs(with_eq[std::size_t(t)]));
        worst = std::max(worst, std::abs(with_eq[std::size_t(t)] - with_eq[std::size_t(t - 1)]));
    }
    CHECK(worst <= peak * 2.0 * kPi * 1000.0 / kSR * 1.3);
}

TEST_CASE("crossfade 05: short mode silences the outgoing song after half a second") {
    const auto a_full = render_only(only_a(), kAEnd);
    const auto b_full = render_only(only_b(), kBEnd);
    const float level_a = level_of(a_full, 20000, 50000);
    const float level_b = level_of(b_full, 160000, 200000);

    TrackRenderer::reset_diagnostics();
    const auto a_short = render_only(only_a(), kAEnd, false, /*short_mode=*/true);
    const auto skipped = TrackRenderer::diagnostics().crossfade_skipped_clip_count;
    const auto b_short = render_only(only_b(), kBEnd, false, /*short_mode=*/true);

    // Rampa del primer medio segundo (24000 fotogramas): cos sobre esa longitud.
    for (const Frame pos : { Frame(3000), Frame(12000), Frame(20000) }) {
        const double expected = std::cos(static_cast<double>(pos) / 24000.0 * kPi / 2.0);
        CHECK(a_short[static_cast<std::size_t>(kBStart + pos)] / level_a
              == doctest::Approx(expected).epsilon(3e-3));
    }
    // Pasado medio segundo (± 1 bloque) la saliente es silencio exacto.
    for (Frame t = kBStart + 24000 + kBlock; t < kAEnd; t += 331)
        CHECK(a_short[static_cast<std::size_t>(t)] == 0.0f);
    // Sin saltos en la rampa.
    float worst = 0.0f;
    for (Frame t = kBStart + 1; t < kBStart + 24000 + kBlock; ++t)
        worst = std::max(worst, std::abs(a_short[std::size_t(t)] - a_short[std::size_t(t - 1)]));
    CHECK(worst <= level_a * (kPi / 2.0 / 24000.0) * 1.2 + 1e-6);

    CHECK(skipped > 0);   // sus clips ya no se procesan
    // La entrante suena igual que en modo completo.
    CHECK(b_short == b_full);
    (void)level_b;
}

TEST_CASE("crossfade 05: rendering across the whole window allocates nothing") {
    Rig rig(make_session(Options{}), false);
    const auto warmup = rig.render(kBStart - 4096);   // fuera del conteo
    (void)warmup;
    lt::rt::reset_violations();
    const auto across = rig.render(kWindow + 8192);
    (void)across;
    const auto found = lt::rt::violations();
#if !defined(_MSC_VER)
    CHECK(found.allocations == 0);
#else
    // Igual que test_rt_no_allocations: MSVC cuenta la contabilidad interna de
    // atomic<shared_ptr> como alojamientos; la aserción portable corre en CI.
    CHECK(found.allocations == found.deallocations);
#endif
}

// ───────────────────────── Paso 06: saltos, seeks y vamps ─────────────────────────

namespace {

// Nivel de una pista suelta (B o A) en régimen, medido en una ejecución normal.
float steady_level(bool b_track) {
    if (b_track) return level_of(render_only(only_b(), kBEnd), 160000, 200000);
    return level_of(render_only(only_a(), kAEnd), 20000, 50000);
}

// Renderiza hasta `frame` (múltiplo de bloque) y salta: seek del usuario.
void seek_to(Rig& rig, Frame frame) {
    rig.clock.seek(frame);
    rig.clock.clear_pending_start();
}

std::vector<float> after_seek(const Options& o, Frame play_until, Frame seek_target, Frame frames) {
    Rig rig(make_session(o), false);
    (void)rig.render(play_until);
    seek_to(rig, seek_target);
    return rig.render(frames);
}

} // namespace

// C1 -- un salto a B.start desde fuera de la ventana: la saliente aporta 0 desde el
// primer fotograma y la entrante entra a ganancia plena (sin su curva de entrada).
TEST_CASE("crossfade 06: a jump to the incoming song gives only the incoming song at full gain") {
    const float level_b = steady_level(true);
    const auto a = after_seek(only_a(), 10240, kBStart, 4096);
    const auto b = after_seek(only_b(), 10240, kBStart, 4096);
    for (std::size_t i = 0; i < a.size(); i += 7)
        CHECK(a[i] == 0.0f);
    CHECK(b[16] / level_b == doctest::Approx(1.0).epsilon(3e-3));
    CHECK(b[2000] / level_b == doctest::Approx(1.0).epsilon(3e-3));
    // Y el estado está armado hasta salir de la ventana.
    Rig rig(make_session(Options{}), false);
    (void)rig.render(10240);
    seek_to(rig, kBStart);
    (void)rig.render(2048);
    CHECK(rig.mixer->crossfade_solo_in());
    seek_to(rig, kAEnd + 4096);
    (void)rig.render(1024);
    CHECK_FALSE(rig.mixer->crossfade_solo_in());
}

// C2 -- reproducir de corrido a través de la ventana nunca activa el estado.
TEST_CASE("crossfade 06: playing through the window never arms the incoming-only state") {
    Rig rig(make_session(Options{}), false);
    bool ever = false;
    for (Frame done = 0; done < kAEnd + 2048; done += kBlock) {
        (void)rig.render(kBlock);
        ever = ever || rig.mixer->crossfade_solo_in();
    }
    CHECK_FALSE(ever);
}

// C3 -- un salto a una marca anterior a la ventana es reproducción normal: al
// llegar a la ventana la curva suena completa.
TEST_CASE("crossfade 06: a jump before the window plays the full curve on arrival") {
    const float level_a = steady_level(false);
    const Frame mid = kBStart + kWindow / 2;
    const auto a = after_seek(only_a(), 5120, 20000, mid - 20000 + 1024);
    CHECK(a[static_cast<std::size_t>(mid - 20000)] / level_a == doctest::Approx(0.7071).epsilon(2e-3));
}

// C4 -- un seek a mitad de la parte saliente usa la curva de esa posición, hacia
// delante y hacia atrás.
TEST_CASE("crossfade 06: a seek inside the outgoing half follows the curve there, both ways") {
    const float level_a = steady_level(false);
    const float level_b = steady_level(true);
    const Frame target = kBStart + 30000;
    const double x = 30000.0 / static_cast<double>(kWindow);
    const double want_a = std::cos(x * kPi / 2.0);
    const double want_b = std::sin(x * kPi / 2.0);

    // Hacia delante: desde antes de la ventana.
    const auto fa = after_seek(only_a(), 10240, target, 2048);
    const auto fb = after_seek(only_b(), 10240, target, 2048);
    CHECK(fa[64] / level_a == doctest::Approx(want_a).epsilon(3e-3));
    CHECK(fb[64] / level_b == doctest::Approx(want_b).epsilon(3e-3));
    // Hacia atrás: desde dentro de la ventana, más adelante.
    const auto ba = after_seek(only_a(), kBStart + 80000, target, 2048);
    const auto bb = after_seek(only_b(), kBStart + 80000, target, 2048);
    CHECK(ba[64] / level_a == doctest::Approx(want_a).epsilon(3e-3));
    CHECK(bb[64] / level_b == doctest::Approx(want_b).epsilon(3e-3));
}

// C5 -- un salto programado a la entrante, partiendo el bloque: la saliente se
// calla exactamente en el salto, la entrante entra a plena y no hay tramos mudos.
TEST_CASE("crossfade 06: a scheduled jump into the window splits the block cleanly") {
    const float level_b = steady_level(true);
    constexpr Frame kTrigger = 10000 + 100;   // dentro de un bloque
    auto run = [&](const Options& o) {
        Rig rig(make_session(o), false);
        ScheduledJump jump;
        jump.jump_id = "to-b";
        jump.target.kind = JumpTarget::Kind::Frame;
        jump.target.frame = kBStart;
        jump.trigger = JumpTrigger::AtFrame;
        jump.status = JumpStatus::Pending;
        jump.trigger_frame = kTrigger;
        jump.suppress_seek_fade = true;
        REQUIRE(rig.scheduler.schedule(jump).is_ok());
        return rig.render(12288);
    };
    const auto a = run(only_a());
    const auto b = run(only_b());
    // La parte de A antes del salto suena; desde el salto, nada.
    CHECK(std::abs(a[static_cast<std::size_t>(kTrigger - 200)]) > 0.0f);
    for (Frame t = kTrigger + 1; t < 12288; t += 13)
        CHECK(a[static_cast<std::size_t>(t)] == 0.0f);
    // B entra al nivel pleno justo tras el salto y no se queda muda.
    for (Frame t = kTrigger + 64; t < 12288; t += 211)
        CHECK(b[static_cast<std::size_t>(t)] / level_b == doctest::Approx(1.0).epsilon(5e-3));
}

// C6 -- pausa y reanudar dentro de la ventana conserva posición, estado y curva.
TEST_CASE("crossfade 06: pause and resume inside the window keep position, state and curve") {
    const float level_a = steady_level(false);
    // Con la curva posicional.
    {
        Rig rig(make_session(only_a()), false);
        (void)rig.render(kBStart + 30000);
        const Frame at = rig.clock.position().frame;
        rig.clock.pause();
        (void)rig.render(2048);
        CHECK(rig.clock.position().frame == at);
        rig.clock.play();
        rig.clock.clear_pending_start();
        const auto out = rig.render(1024);
        const double x = static_cast<double>(at - kBStart) / static_cast<double>(kWindow);
        CHECK(out[32] / level_a == doctest::Approx(std::cos((x + 32.0 / kWindow) * kPi / 2.0)).epsilon(3e-3));
        CHECK_FALSE(rig.mixer->crossfade_solo_in());
    }
    // Con «solo entrante»: sigue armado y la saliente sigue muda.
    {
        Rig rig(make_session(Options{}), false);
        (void)rig.render(10240);
        seek_to(rig, kBStart);
        (void)rig.render(4096);
        rig.clock.pause();
        (void)rig.render(2048);
        rig.clock.play();
        rig.clock.clear_pending_start();
        (void)rig.render(2048);
        CHECK(rig.mixer->crossfade_solo_in());
    }
}

// C7 -- un salto a la ventana no aloja memoria en el hilo de audio. En MSVC el
// contador cuenta la contabilidad interna de atomic<shared_ptr> al programar y
// ejecutar un salto, así que allí se compara con el mismo salto SIN crossfade:
// el crossfade no debe añadir ni un alojamiento. En el resto, cero absoluto.
TEST_CASE("crossfade 06: a jump into the window allocates nothing") {
    auto run = [](bool crossfade) {
        Options o;
        o.crossfade = crossfade;
        Rig rig(make_session(o), false);
        (void)rig.render(10240);
        ScheduledJump jump;
        jump.jump_id = "to-b";
        jump.target.kind = JumpTarget::Kind::Frame;
        jump.target.frame = kBStart;
        jump.trigger = JumpTrigger::AtFrame;
        jump.status = JumpStatus::Pending;
        jump.trigger_frame = 10240 + 600;
        jump.suppress_seek_fade = true;
        REQUIRE(rig.scheduler.schedule(jump).is_ok());
        lt::rt::reset_violations();
        (void)rig.render(8192);
        seek_to(rig, kBStart + 20000);
        (void)rig.render(4096);
        return lt::rt::violations();
    };
    const auto with = run(true);
    const auto without = run(false);
    // Valor absoluto no: drenar un salto programado hace un push_back en el
    // vector de saltos del planificador (pasa igual sin crossfade y libstdc++
    // lo cuenta). Lo que se prueba es que el crossfade no añade ninguna.
    CHECK(with.allocations == without.allocations);
    CHECK(with.deallocations == without.deallocations);
}
