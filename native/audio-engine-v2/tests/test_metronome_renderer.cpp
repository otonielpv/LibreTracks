#include <doctest/doctest.h>
#include <lt_engine/render/metronome_renderer.h>

#include <algorithm>
#include <cmath>
#include <vector>

using namespace lt;

namespace {

Session make_session(double bpm = 120.0, int beats_per_bar = 4, int beat_unit = 4) {
    Session session;
    session.sample_rate = 48000;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = 48000 * 16;
    song.bpm = bpm;
    song.beats_per_bar = beats_per_bar;
    song.beat_unit = beat_unit;
    session.songs.push_back(song);
    return session;
}

float peak(const std::vector<float>& samples) {
    float p = 0.0f;
    for (float sample : samples)
        p = std::max(p, std::abs(sample));
    return p;
}

// Count distinct click onsets: rising edges from below to above a threshold,
// with a small refractory gap so the body of one click isn't counted twice.
int count_clicks(const std::vector<float>& samples, float threshold = 0.02f) {
    int count = 0;
    int silence = 1000;
    for (float sample : samples) {
        if (std::abs(sample) > threshold) {
            if (silence > 64) ++count;
            silence = 0;
        } else {
            ++silence;
        }
    }
    return count;
}

// Zero-crossing count over the audible part of the buffer. A rough brightness /
// noisiness proxy: bright noisy clicks cross zero far more often than a clean
// low-pitched tone. Used to assert presets are spectrally distinct.
int zero_crossings(const std::vector<float>& samples) {
    // Relative to the click's own peak: the presets are level-matched, so an
    // absolute floor would favour whichever happens to ring longest above it.
    float p = 0.0f;
    for (float sample : samples) p = std::max(p, std::abs(sample));
    const float threshold = 0.02f * p;
    int crossings = 0;
    float prev = 0.0f;
    for (float sample : samples) {
        if (std::abs(sample) < threshold) continue;
        if (prev != 0.0f && ((prev < 0.0f) != (sample < 0.0f))) ++crossings;
        prev = sample;
    }
    return crossings;
}

int render_preset_zero_crossings(int preset) {
    Session session;
    session.sample_rate = 48000;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = 48000 * 16;
    song.bpm = 120.0;
    song.beats_per_bar = 4;
    song.beat_unit = 4;
    session.songs.push_back(song);

    MetronomeRenderer renderer;
    MetronomeConfig config;
    config.enabled = true;
    config.volume = 1.0f;
    config.accent_enabled = false; // measure the plain beat timbre
    config.beat_preset = preset;
    renderer.set_config(config);
    std::vector<float> left(4096, 0.0f), right(4096, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, 4096, 48000.0, 0, &session);
    return zero_crossings(left);
}

} // namespace

TEST_CASE("metronome disabled produces silence") {
    MetronomeRenderer renderer;
    auto session = make_session();
    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 512, 48000.0, 0, &session);
    CHECK(peak(left) == doctest::Approx(0.0f));
    CHECK(peak(right) == doctest::Approx(0.0f));
}

TEST_CASE("metronome enabled renders clicks on beats and respects volume zero") {
    MetronomeRenderer renderer;
    auto session = make_session();
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(2048, 0.0f), right(2048, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 2048, 48000.0, 0, &session);
    CHECK(peak(left) > 0.01f);
    CHECK(peak(right) > 0.01f);

    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    renderer.set_config({true, 0.0f, "master", true});
    for (int i = 0; i < 40; ++i) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        renderer.render(out, 2, 2048, 48000.0, 24000 + i * 2048, &session);
    }
    CHECK(peak(left) == doctest::Approx(0.0f));
}

TEST_CASE("metronome volume above unity boosts click output") {
    MetronomeRenderer normal;
    MetronomeRenderer loud;
    auto session = make_session();
    normal.set_config({true, 1.0f, "master", true});
    loud.set_config({true, 2.5f, "master", true});
    std::vector<float> normal_left(2048, 0.0f), normal_right(2048, 0.0f);
    std::vector<float> loud_left(2048, 0.0f), loud_right(2048, 0.0f);
    float* normal_out[] = { normal_left.data(), normal_right.data() };
    float* loud_out[] = { loud_left.data(), loud_right.data() };

    normal.render(normal_out, 2, 2048, 48000.0, 0, &session);
    loud.render(loud_out, 2, 2048, 48000.0, 0, &session);

    CHECK(loud.diagnostics().volume == doctest::Approx(2.5f));
    CHECK(peak(loud_left) > peak(normal_left) * 2.0f);
}

TEST_CASE("metronome volume clamps to boosted maximum") {
    MetronomeRenderer renderer;
    renderer.set_config({true, kMaxAuxGain + 5.0f, "master", true});

    CHECK(renderer.diagnostics().volume == doctest::Approx(kMaxAuxGain));
}

// The ceiling must reach the top of the UI fader, or the upper part of the
// travel is silently inert. This is the +20 dB aux fader (AUX_FADER_SCALE in
// packages/shared/src/faderScale.ts): a 2.5f ceiling here used to flatten
// everything above ~+8 dB, so 0 dB and +20 dB sounded identical.
TEST_CASE("metronome volume honours the whole +20 dB fader range") {
    MetronomeRenderer unity;
    MetronomeRenderer boosted;
    auto session = make_session();
    unity.set_config({true, 1.0f, "master", true});
    boosted.set_config({true, kMaxAuxGain, "master", true});

    // The full fader top (+20 dB) must survive the clamp untouched...
    CHECK(boosted.diagnostics().volume == doctest::Approx(kMaxAuxGain));

    std::vector<float> unity_left(2048, 0.0f), unity_right(2048, 0.0f);
    std::vector<float> boosted_left(2048, 0.0f), boosted_right(2048, 0.0f);
    float* unity_out[] = { unity_left.data(), unity_right.data() };
    float* boosted_out[] = { boosted_left.data(), boosted_right.data() };

    unity.render(unity_out, 2, 2048, 48000.0, 0, &session);
    boosted.render(boosted_out, 2, 2048, 48000.0, 0, &session);

    // ...and actually reach the output, well past the old 2.5f ceiling.
    CHECK(peak(boosted_left) > peak(unity_left) * 5.0f);
}

TEST_CASE("accent click is louder than normal beat") {
    MetronomeRenderer renderer;
    auto session = make_session();
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> warmup(4096, 0.0f), warmup_r(4096, 0.0f);
    float* warmup_out[] = { warmup.data(), warmup_r.data() };
    renderer.render(warmup_out, 2, 4096, 48000.0, 48000, &session);

    std::vector<float> accent(4096, 0.0f), normal(4096, 0.0f), scratch(4096, 0.0f);
    float* out1[] = { accent.data(), scratch.data() };
    renderer.render(out1, 2, 4096, 48000.0, 96000, &session);

    std::fill(scratch.begin(), scratch.end(), 0.0f);
    float* out2[] = { normal.data(), scratch.data() };
    renderer.render(out2, 2, 4096, 48000.0, 120000, &session);

    CHECK(peak(accent) > peak(normal));
}

TEST_CASE("BPM and time signature change beat diagnostics") {
    MetronomeRenderer renderer;
    auto session = make_session(120.0, 3, 4);
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 512, 48000.0, 0, &session);
    auto d = renderer.diagnostics();
    CHECK(d.next_beat_frame == 24000);

    renderer.render(out, 2, 512, 48000.0, 72000, &session);
    d = renderer.diagnostics();
    CHECK(d.current_bar == 2);
    CHECK(d.current_beat == 1);
}

TEST_CASE("tempo marker changes metronome beat spacing at marker frame") {
    MetronomeRenderer renderer;
    auto session = make_session(120.0, 4, 4);
    session.songs[0].tempo_markers.push_back(TempoMarker{"tempo-142", 48000, 142.0});
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 512, 48000.0, 48000, &session);
    auto d = renderer.diagnostics();
    CHECK(d.last_beat_frame == 48000);
    CHECK(d.next_beat_frame == 68282);
}

TEST_CASE("a tempo ramp speeds the clicks up along the ramp") {
    // 60 -> 120 BPM over 10 s: beat k lands where 60 t + 3 t^2 = 60 k.
    MetronomeRenderer renderer;
    auto session = make_session(60.0, 4, 4);
    TempoMarker ramp{"ramp", 0, 60.0};
    ramp.ramp = true;
    session.songs[0].tempo_markers.push_back(ramp);
    session.songs[0].tempo_markers.push_back(TempoMarker{"fast", 480000, 120.0});
    renderer.set_config({true, 1.0f, "master", false});
    const auto beat_frame = [](int k) {
        const double t = (-60.0 + std::sqrt(3600.0 + 720.0 * k)) / 6.0;
        return static_cast<Frame>(std::llround(t * 48000.0));
    };

    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, 512, 48000.0, 0, &session);
    CHECK(renderer.diagnostics().next_beat_frame == beat_frame(1));

    // The whole ramp, block by block: 15 beats (the 16th is the 120 BPM
    // marker's own downbeat at 10 s), the last at its ramp position.
    MetronomeRenderer fresh;
    fresh.set_config({true, 1.0f, "master", false});
    std::vector<float> all;
    for (Frame at = 0; at < 480000; at += 512) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        const int frames = static_cast<int>(std::min<Frame>(512, 480000 - at));
        fresh.render(out, 2, frames, 48000.0, at, &session);
        all.insert(all.end(), left.begin(), left.begin() + frames);
    }
    CHECK(count_clicks(all) == 15);
    CHECK(fresh.diagnostics().last_beat_frame == beat_frame(14));
    CHECK(fresh.diagnostics().rendered_clicks_count == 15);
}

TEST_CASE("time signature marker changes accent spacing at marker frame") {
    MetronomeRenderer renderer;
    auto session = make_session(120.0, 4, 4);
    session.songs[0].time_signature_markers.push_back(TimeSignatureMarker{"sig-3-4", 48000, 3, 4});
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 512, 48000.0, 48000, &session);
    auto d = renderer.diagnostics();
    CHECK(d.current_bar == 1);
    CHECK(d.current_beat == 1);

    renderer.render(out, 2, 512, 48000.0, 120000, &session);
    d = renderer.diagnostics();
    CHECK(d.current_bar == 2);
    CHECK(d.current_beat == 1);
}

// Peak of each beat of one bar, measured on the second bar (the first rides
// the enable ramp).
static std::vector<float> beat_peaks(int beats, int unit, const MetronomeConfig& config) {
    MetronomeRenderer renderer;
    renderer.set_config(config);
    auto session = make_session(120.0, beats, unit);
    const int beat_frames = 24000 * 4 / unit;
    const int total = beat_frames * beats * 2;
    std::vector<float> left(total, 0.0f), right(total, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, total, 48000.0, 0, &session);
    std::vector<float> peaks;
    for (int beat = beats; beat < beats * 2; ++beat) {
        float value = 0.0f;
        for (int f = beat * beat_frames; f < (beat + 1) * beat_frames; ++f)
            value = std::max(value, std::abs(left[f]));
        peaks.push_back(value);
    }
    return peaks;
}

static std::vector<bool> accented(const std::vector<float>& peaks) {
    // Halfway between the plain beat (-15 dBFS) and the softest accent (-14).
    const float threshold =
        0.5f * (MetronomeRenderer::kBeatPeak + MetronomeRenderer::kCompoundAccentPeak);
    std::vector<bool> out;
    for (const float value : peaks) out.push_back(value > threshold);
    return out;
}

TEST_CASE("compound accents fall on every main beat, softer than beat 1") {
    MetronomeConfig config{true, 1.0f, "master", true};
    CHECK(accented(beat_peaks(6, 8, config))
          == std::vector<bool>{true, false, false, false, false, false});

    config.compound_accents = true;
    const auto six = beat_peaks(6, 8, config);
    CHECK(accented(six) == std::vector<bool>{true, false, false, true, false, false});
    CHECK(six[0] > six[3] * 1.1f);
    CHECK(accented(beat_peaks(12, 8, config))
          == std::vector<bool>{true, false, false, true, false, false,
                               true, false, false, true, false, false});
}

TEST_CASE("compound accents leave simple and odd meters alone") {
    MetronomeConfig config{true, 1.0f, "master", true};
    config.compound_accents = true;
    CHECK(accented(beat_peaks(4, 4, config)) == std::vector<bool>{true, false, false, false});
    CHECK(accented(beat_peaks(6, 4, config))
          == std::vector<bool>{true, false, false, false, false, false});
    CHECK(accented(beat_peaks(7, 8, config))
          == std::vector<bool>{true, false, false, false, false, false, false});
}

TEST_CASE("compound accents need the accent on") {
    MetronomeConfig config{true, 1.0f, "master", false};
    config.compound_accents = true;
    CHECK(accented(beat_peaks(6, 8, config)) == std::vector<bool>(6, false));
}

TEST_CASE("seek realigns and does not duplicate previous click") {
    MetronomeRenderer renderer;
    auto session = make_session();
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(2048, 0.0f), right(2048, 0.0f);
    float* out[] = { left.data(), right.data() };

    renderer.render(out, 2, 2048, 48000.0, 0, &session);
    auto first_count = renderer.diagnostics().rendered_clicks_count;
    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    renderer.render(out, 2, 2048, 48000.0, 24000, &session);
    auto second_count = renderer.diagnostics().rendered_clicks_count;

    CHECK(second_count == first_count + 1);
    CHECK(peak(left) > 0.01f);
}

TEST_CASE("default config preserves the legacy click sound") {
    // The legacy default click was sine 1100/1800 Hz; with all new fields at
    // their defaults the renderer must still produce audible clicks.
    MetronomeRenderer renderer;
    auto session = make_session();
    MetronomeConfig config; // all defaults
    config.enabled = true;
    config.volume = 1.0f;
    renderer.set_config(config);

    std::vector<float> left(2048, 0.0f), right(2048, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, 2048, 48000.0, 0, &session);
    CHECK(peak(left) > 0.01f);
}

TEST_CASE("subdivision adds clicks between beats") {
    auto session = make_session(120.0, 4, 4); // beat = 24000 frames @120bpm
    const int frames = 24000; // exactly one beat

    MetronomeRenderer plain;
    MetronomeConfig pc; pc.enabled = true; pc.volume = 1.0f;
    plain.set_config(pc);
    std::vector<float> pl(frames, 0.0f), pr(frames, 0.0f);
    float* pout[] = { pl.data(), pr.data() };
    plain.render(pout, 2, frames, 48000.0, 0, &session);

    MetronomeRenderer subdiv;
    MetronomeConfig sc; sc.enabled = true; sc.volume = 1.0f; sc.subdivision = 2;
    subdiv.set_config(sc);
    std::vector<float> sl(frames, 0.0f), sr(frames, 0.0f);
    float* sout[] = { sl.data(), sr.data() };
    subdiv.render(sout, 2, frames, 48000.0, 0, &session);

    // Eighth-note subdivision adds one extra click in the middle of the beat.
    CHECK(count_clicks(sl) == count_clicks(pl) + 1);
}

TEST_CASE("different presets produce audible output") {
    auto session = make_session();
    for (int preset = 0; preset < static_cast<int>(SoundPreset::Count); ++preset) {
        MetronomeRenderer renderer;
        MetronomeConfig config;
        config.enabled = true;
        config.volume = 1.0f;
        config.beat_preset = preset;
        config.accent_preset = preset;
        renderer.set_config(config);
        std::vector<float> left(2048, 0.0f), right(2048, 0.0f);
        float* out[] = { left.data(), right.data() };
        renderer.render(out, 2, 2048, 48000.0, 0, &session);
        // Every preset must be clearly audible, not just non-zero — guards
        // against a preset that technically renders but is too quiet to hear.
        // The first click rides the enable ramp; its calibrated level is checked
        // in "every preset peaks at the calibrated level at 0 dB".
        CHECK_MESSAGE(peak(left) > 0.1f * MetronomeRenderer::kBeatPeak, "preset ", preset,
                      " too quiet to hear");
    }
}

// Field report 2026-12-06: at 0 dB the click reached the desk near (and with
// some presets past) 0 dBFS, lighting the clip LED of an X32 channel at its
// default trim. Every preset must now peak at the calibrated level, whatever
// the timbre: the plain beat at kBeatPeak and the accent at kAccentPeak.
TEST_CASE("every preset peaks at the calibrated level at 0 dB") {
    auto session = make_session();  // 120 bpm, 4/4: beats every 24000 frames
    const auto db = [](float linear) { return 20.0f * std::log10(linear); };
    for (int preset = 0; preset < static_cast<int>(SoundPreset::Count); ++preset) {
        MetronomeRenderer renderer;
        MetronomeConfig config;
        config.enabled = true;
        config.volume = 1.0f;
        config.accent_enabled = true;
        config.beat_preset = preset;
        config.accent_preset = preset;
        renderer.set_config(config);

        // Bar 1 and the next downbeat, in device-sized blocks. The first click
        // rides the enable ramp, so measure beat 2 and the bar-2 accent.
        std::vector<float> left(120000, 0.0f), right(120000, 0.0f);
        for (int start = 0; start < 120000; start += 512) {
            const int n = std::min(512, 120000 - start);
            float* out[] = { left.data() + start, right.data() + start };
            renderer.render(out, 2, n, 48000.0, start, &session);
        }
        const auto window_peak = [&](int from) {
            return peak(std::vector<float>(left.begin() + from, left.begin() + from + 6000));
        };
        const float beat = window_peak(24000);
        const float accent = window_peak(96000);
        // +-2 dB: the noisy presets wander ~1.5 dB with the noise seed.
        CHECK_MESSAGE(std::abs(db(beat) - db(MetronomeRenderer::kBeatPeak)) < 2.0f,
                      "preset ", preset, " beat at ", db(beat), " dBFS");
        CHECK_MESSAGE(std::abs(db(accent) - db(MetronomeRenderer::kAccentPeak)) < 2.0f,
                      "preset ", preset, " accent at ", db(accent), " dBFS");
    }
}

TEST_CASE("click, rimshot and clave are spectrally distinct") {
    // Regression guard: these three percussive presets used to sound nearly
    // identical. Click is the brightest/noisiest, clave the most tonal, so
    // their zero-crossing rates must differ clearly.
    const int click = render_preset_zero_crossings(static_cast<int>(SoundPreset::Click));
    const int rimshot = render_preset_zero_crossings(static_cast<int>(SoundPreset::Rimshot));
    const int clave = render_preset_zero_crossings(static_cast<int>(SoundPreset::Clave));

    // Each pair must differ by a clear margin — distinct timbres, not just
    // distinct levels.
    CHECK(std::abs(click - rimshot) > 20);
    CHECK(std::abs(rimshot - clave) > 20);
    CHECK(std::abs(click - clave) > 20);
}

TEST_CASE("set_config round-trips the new sound fields") {
    MetronomeRenderer renderer;
    MetronomeConfig config;
    config.enabled = true;
    config.accent_preset = 4;
    config.compound_accents = true;
    config.beat_preset = 2;
    config.accent_pitch = 5.0f;
    config.beat_pitch = -3.0f;
    config.subdivision = 3;
    config.subdivision_preset = 1;
    config.subdivision_pitch = 2.0f;
    config.subdivision_gain = 0.4f;
    renderer.set_config(config);

    auto rt = renderer.config();
    CHECK(rt.accent_preset == 4);
    CHECK(rt.compound_accents);
    CHECK(rt.beat_preset == 2);
    CHECK(rt.accent_pitch == doctest::Approx(5.0f));
    CHECK(rt.beat_pitch == doctest::Approx(-3.0f));
    CHECK(rt.subdivision == 3);
    CHECK(rt.subdivision_preset == 1);
    CHECK(rt.subdivision_pitch == doctest::Approx(2.0f));
    CHECK(rt.subdivision_gain == doctest::Approx(0.4f));
}

TEST_CASE("metronome routes to ext zero-based output channel") {
    MetronomeRenderer renderer;
    auto session = make_session();
    renderer.set_config({true, 1.0f, "ext:2", true});
    std::vector<float> ch0(1024, 0.0f), ch1(1024, 0.0f), ch2(1024, 0.0f), ch3(1024, 0.0f);
    float* out[] = { ch0.data(), ch1.data(), ch2.data(), ch3.data() };

    renderer.render(out, 4, 1024, 48000.0, 0, &session);
    CHECK(peak(ch0) == doctest::Approx(0.0f));
    CHECK(peak(ch1) == doctest::Approx(0.0f));
    CHECK(peak(ch2) > 0.01f);
    CHECK(peak(ch3) == doctest::Approx(0.0f));
}

TEST_CASE("metronome toggle is declicked") {
    MetronomeRenderer renderer;
    auto session = make_session();
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(2048, 0.0f), right(2048, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, 2048, 48000.0, 0, &session);

    renderer.set_config({false, 1.0f, "master", true});
    float last = left.back();
    float max_jump = 0.0f;
    for (int block = 1; block < 12; ++block) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        renderer.render(out, 2, 2048, 48000.0, block * 2048, &session);
        for (float sample : left) {
            max_jump = std::max(max_jump, std::abs(sample - last));
            last = sample;
        }
    }
    CHECK(max_jump < 0.75f);
    CHECK(renderer.diagnostics().toggle_count == 2);
}

// Repro: an empty song (no clips) collapses to end_frame == start_frame, so
// active_song() finds nothing under the playhead and the click goes silent.
// The metronome must keep ticking like the ambient pad does — its timing comes
// from the song's bpm/signature, which exist regardless of audio content.
TEST_CASE("metronome ticks with an empty song (no clips)") {
    Session session;
    session.sample_rate = 48000;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = 0;   // empty song: no clips => zero-length window
    song.bpm = 120.0;
    song.beats_per_bar = 4;
    song.beat_unit = 4;
    session.songs.push_back(song);

    MetronomeRenderer renderer;
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(48000, 0.0f), right(48000, 0.0f);
    float* out[] = { left.data(), right.data() };
    renderer.render(out, 2, 48000, 48000.0, 0, &session);

    CHECK(count_clicks(left) == 2);   // 120bpm over 1s => 2 beats
    CHECK(peak(left) > 0.01f);
}

// Repro (vamp wrap, LT session "nueva-cancion-optimizada", Puente 2 -> Repeticion):
// a scheduled jump makes the mixer render one callback as two spans, and the
// second span starts at a timeline frame that is not the continuation of the
// first. The metronome used to drop every sounding click on that discontinuity
// (`v.remaining = 0`), truncating the waveform mid-cycle. The click is mixed
// AFTER the song's master gain and the fader goes well above unity (the
// reported session ran at 3.3), so that truncation is a full-scale step.
//
// Fading the click out instead of cutting it removes the step but is still
// wrong, and was rejected on listening: a click that stops before its envelope
// finishes reads as "the last click didn't sound properly". The click owes
// nothing to the timeline — its envelope, phase and index are its own — so it
// must ring out across the seam untouched.
TEST_CASE("a timeline jump lets the sounding click ring out") {
    MetronomeRenderer renderer;
    auto session = make_session();          // 120 bpm, 4/4, 48 kHz
    MetronomeConfig config;
    config.enabled = true;
    config.volume = 3.3f;                   // above unity, as a real session runs
    config.accent_enabled = true;
    renderer.set_config(config);

    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    // The downbeat accent fires at frame 0 and lasts ~30 ms (1440 frames), so
    // 512 frames in it is still sounding at full amplitude.
    renderer.render(out, 2, 512, 48000.0, 0, &session);
    const float before_jump = left.back();
    REQUIRE(std::abs(before_jump) > 0.03f);  // the click really is mid-cycle

    // The wrap. Target is deliberately off the beat grid (beats land every
    // 24000 frames; 100000 is not one) so no new click fires and we measure the
    // surviving click on its own.
    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    renderer.render(out, 2, 512, 48000.0, 100000, &session);

    // No step across the seam: the waveform simply continues.
    CHECK(std::abs(left.front() - before_jump) < 0.05f);

    // And it is still going at the end of this block — the click is 1440 frames
    // long and only 1024 have been rendered, so silence here means it was cut
    // short (hard or faded), which is the defect this test exists for.
    CHECK(std::abs(left.back()) > 0.002f);

    // It does finish on its own schedule: by ~1440 frames the envelope is spent.
    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    renderer.render(out, 2, 512, 48000.0, 100512, &session);
    CHECK(peak(left) < std::abs(before_jump));   // decayed, not sustained
    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    renderer.render(out, 2, 512, 48000.0, 101024, &session);
    CHECK(peak(left) < 0.001f);                  // fully done, no bleed onward
}

namespace {

// Clicks rendered over [from, to), in blocks as the audio thread would.
int clicks_between(MetronomeRenderer& renderer, const Session& session, Frame from, Frame to) {
    std::vector<float> all;
    std::vector<float> left(256), right(256);
    for (Frame frame = from; frame < to; frame += 256) {
        const int frames = static_cast<int>(std::min<Frame>(256, to - frame));
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        float* out[] = { left.data(), right.data() };
        renderer.render(out, 2, frames, 48000.0, frame, &session);
        all.insert(all.end(), left.begin(), left.begin() + frames);
    }
    return count_clicks(all);
}

} // namespace

TEST_CASE("a beat a hair before a new grid is not a double click") {
    // Real ("Digno de adorar" at 71 after 65): the change lands 3.5 ms after
    // a beat of the old grid, which then clicked right before the new
    // downbeat.
    MetronomeRenderer renderer;
    auto session = make_session(120.0, 4, 4);
    session.songs[0].tempo_markers.push_back(TempoMarker{"tempo-71", 48168, 71.0});
    session.songs[0].time_signature_markers.push_back(
        TimeSignatureMarker{"sig", 48168, 4, 4});
    renderer.set_config({true, 1.0f, "master", true});
    // The 120 grid's beat at 24 000 plays; its beat at 48 000 does not, and
    // the new downbeat does.
    CHECK(clicks_between(renderer, session, 23000, 48100) == 1);
    CHECK(renderer.diagnostics().last_beat_frame == 24000);
    CHECK(clicks_between(renderer, session, 48100, 50000) == 1);
    CHECK(renderer.diagnostics().last_beat_frame == 48168);
}

TEST_CASE("a beat a hair before the next song is not a double click") {
    MetronomeRenderer renderer;
    auto session = make_session(120.0, 4, 4);
    session.songs[0].end_frame = 47000;
    Song next = session.songs[0];
    next.id = "next";
    next.start_frame = 48168;
    next.end_frame = 48000 * 16;
    next.bpm = 71.0;
    session.songs.push_back(next);
    renderer.set_config({true, 1.0f, "master", true});
    CHECK(clicks_between(renderer, session, 23000, 48100) == 1);
    CHECK(renderer.diagnostics().last_beat_frame == 24000);
    // The block straddles the next song's start: its downbeat plays on time.
    CHECK(clicks_between(renderer, session, 48100, 50000) == 1);
    CHECK(renderer.diagnostics().last_beat_frame == 48168);
}

// Plan crossfade, paso 08 (D9): el click sigue el mapa de tempo global. Con
// crossfade la entrante (120 bpm) empieza en 54000 mientras la saliente
// (100 bpm) aún suena hasta 150000: desde 54000 mandan los pulsos de la
// entrante, anclados a su marcador, y el click no sabe nada de ventanas (es
// idéntico con o sin crossfade; no hay lógica nueva).
TEST_CASE("crossfade: the click of the incoming song rules from its start, inside the window") {
    MetronomeRenderer renderer;
    auto session = make_session(100.0, 4, 4);
    session.songs[0].tempo_markers.push_back(TempoMarker{"tempo-b", 54000, 120.0});
    renderer.set_config({true, 1.0f, "master", true});
    std::vector<float> left(512, 0.0f), right(512, 0.0f);
    float* out[] = { left.data(), right.data() };

    // Reproduciendo de corrido hasta B.start: pulso a 100 bpm en 28800 y, al
    // llegar al marcador de B, el pulso de B en 54000 (se vuelve a anclar).
    for (Frame at = 28800; at < 54000 + 1024; at += 512) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        renderer.render(out, 2, 512, 48000.0, at, &session);
    }
    CHECK(renderer.diagnostics().last_beat_frame == 54000);
    CHECK(renderer.diagnostics().next_beat_frame == 54000 + 24000);

    // En B.start empieza su rejilla: pulso en 54000 y el siguiente a 120 bpm.
    MetronomeRenderer in_window;
    in_window.set_config({true, 1.0f, "master", true});
    in_window.render(out, 2, 512, 48000.0, 54000, &session);
    CHECK(in_window.diagnostics().last_beat_frame == 54000);
    CHECK(in_window.diagnostics().next_beat_frame == 54000 + 24000);

    // Dentro de la ventana, lejos de B.start: sigue la rejilla de B (24000).
    MetronomeRenderer later;
    later.set_config({true, 1.0f, "master", true});
    later.render(out, 2, 512, 48000.0, 54000 + 24000 * 2, &session);
    CHECK(later.diagnostics().last_beat_frame == 54000 + 24000 * 2);
    CHECK(later.diagnostics().next_beat_frame == 54000 + 24000 * 3);
}
