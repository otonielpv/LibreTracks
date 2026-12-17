#include <doctest/doctest.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/session/session.h>

#include <algorithm>
#include <cmath>
#include <memory>
#include <string>
#include <vector>

using namespace lt;

namespace {

constexpr int kSampleRate = 48000;

// A song [0, 16s) at the given tempo/signature with one section marker.
Session make_session(MarkerKind kind, double marker_seconds, double bpm = 120.0,
                     int beats_per_bar = 4, int beat_unit = 4, int variant = 0) {
    Session session;
    session.sample_rate = kSampleRate;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = static_cast<Frame>(kSampleRate) * 16;
    song.bpm = bpm;
    song.beats_per_bar = beats_per_bar;
    song.beat_unit = beat_unit;
    Marker marker;
    marker.id = "m1";
    marker.name = "Section";
    marker.kind = kind;
    marker.variant = variant;
    marker.frame = static_cast<Frame>(std::llround(marker_seconds * kSampleRate));
    song.markers.push_back(marker);
    session.songs.push_back(song);
    return session;
}

// Clip bank where every clip is a short DC pulse whose amplitude encodes the
// slot, so a test can tell *which* clip fired from the output samples.
//   section[kind] -> amplitude 0.50
//   count[n]      -> amplitude 0.10 * n  (n = 2..)
std::shared_ptr<VoiceGuideClipBank> make_marked_bank() {
    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = kSampleRate;
    const int len = 240; // 5 ms clip
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k)
        bank->sections[static_cast<std::size_t>(k)].base.samples.assign(len, 0.50f);
    for (int n = 2; n < VoiceGuideClipBank::kMaxCount; ++n)
        bank->counts[static_cast<std::size_t>(n)].samples.assign(len, 0.10f * static_cast<float>(n));
    return bank;
}

float peak(const std::vector<float>& s) {
    float p = 0.0f;
    for (float v : s) p = std::max(p, std::abs(v));
    return p;
}

// Count distinct onsets (rising edges out of silence) with a refractory gap.
int onsets(const std::vector<float>& s, float threshold = 0.02f) {
    int count = 0;
    int silence = 10000;
    for (float v : s) {
        if (std::abs(v) > threshold) {
            if (silence > 64) ++count;
            silence = 0;
        } else {
            ++silence;
        }
    }
    return count;
}

// Render the whole [0, total_frames) range in fixed blocks into 4 channels
// (so the monitor bus, channels 2-3, exists). Returns the 4 channel buffers.
std::array<std::vector<float>, 4> render_all(VoiceGuideRenderer& r, const Session& session,
                                             Frame total_frames, int block = 1024,
                                             VoiceGuideTarget jump = {}) {
    std::array<std::vector<float>, 4> ch;
    for (auto& c : ch) c.assign(static_cast<std::size_t>(total_frames), 0.0f);
    for (Frame start = 0; start < total_frames; start += block) {
        const int frames = static_cast<int>(std::min<Frame>(block, total_frames - start));
        float* out[4] = {
            ch[0].data() + start, ch[1].data() + start,
            ch[2].data() + start, ch[3].data() + start,
        };
        r.render(out, 4, frames, static_cast<double>(kSampleRate), start, &session, jump);
    }
    return ch;
}

// A bare song [0, 16s) with no markers (the jump target lives in the jump arg).
Session make_song_no_markers(double bpm = 120.0, int beats_per_bar = 4, int beat_unit = 4) {
    Session session;
    session.sample_rate = kSampleRate;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = static_cast<Frame>(kSampleRate) * 16;
    song.bpm = bpm;
    song.beats_per_bar = beats_per_bar;
    song.beat_unit = beat_unit;
    session.songs.push_back(song);
    return session;
}

} // namespace

TEST_CASE("voice guide disabled produces silence") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(peak(ch[2]) == doctest::Approx(0.0f));
    CHECK(peak(ch[3]) == doctest::Approx(0.0f));
}

TEST_CASE("voice guide routes to the monitor bus, not master") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    // Audio appears on channels 2-3 (monitor) and nothing leaks to 0-1 (master).
    CHECK(peak(ch[2]) > 0.05f);
    CHECK(peak(ch[3]) > 0.05f);
    CHECK(peak(ch[0]) == doctest::Approx(0.0f));
    CHECK(peak(ch[1]) == doctest::Approx(0.0f));
}

TEST_CASE("voice guide can route to a specific external mono output") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "ext:1", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(peak(ch[1]) > 0.05f);
    CHECK(peak(ch[0]) == doctest::Approx(0.0f));
    CHECK(peak(ch[2]) == doctest::Approx(0.0f));
    CHECK(peak(ch[3]) == doctest::Approx(0.0f));
}

TEST_CASE("voice guide fires section announcement + full count in a 4/4 lead bar") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Marker at 4s, 120 BPM, 4/4: count bar is [2s, 4s) with a full count
    // "1,2,3,4" on beats 2.0,2.5,3.0,3.5s. The section name is placed to END at
    // 2.0s (the "1"), so it fires just before it — never overlapping the count.
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);

    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 4); // full count includes beat 1
}

TEST_CASE("a marker past the song end is still announced") {
    // Companion to the validator fix: a "Next Song" marker sits AFTER the last
    // region, i.e. past the song's end_frame (which the host derives from clips
    // and regions only). Letting the session load is not enough — the guide
    // must actually announce it, or the marker is accepted and then silently
    // ignored.
    //
    // active_song() only matched a song strictly covering the playhead, so past
    // end_frame it returned nullptr and the renderer never even looked at the
    // markers. Same shape as the empty-song bug already fixed for the metronome
    // in 6f23974: the marker map exists independently of whether there is audio
    // under the playhead.
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});

    // Song ends at 8 s; the marker sits at 12 s, four seconds past the end.
    auto session = make_session(MarkerKind::NextSong, 12.0);
    session.songs[0].end_frame = static_cast<Frame>(kSampleRate) * 8;

    render_all(r, session, static_cast<Frame>(kSampleRate) * 14);

    CHECK(r.diagnostics().announcements_fired == 1);
}

TEST_CASE("diagnostics report the upcoming marker kind while it is still ahead") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    // Render only up to 3.5s so the 4s marker is still upcoming at the last block.
    render_all(r, session, static_cast<Frame>(kSampleRate * 3.5));
    CHECK(r.diagnostics().next_marker_kind == "chorus");
}

TEST_CASE("count-in disabled fires only the section clip") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, false}); // count_in_enabled = false
    auto session = make_session(MarkerKind::Verse, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(onsets(ch[2]) == 1);
    CHECK(r.diagnostics().counts_fired == 0);
}

TEST_CASE("count adapts to a 3/4 time signature") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // 3/4: count bar has 3 beats -> full count "1,2,3" = 3 counts.
    auto session = make_session(MarkerKind::Bridge, 4.0, 120.0, 3, 4);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(r.diagnostics().counts_fired == 3);
}

TEST_CASE("a Custom marker has no recording and stays silent") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Custom, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(peak(ch[2]) == doctest::Approx(0.0f));
    CHECK(r.diagnostics().announcements_fired == 0);
}

TEST_CASE("no clip bank means silence even when enabled") {
    VoiceGuideRenderer r;
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(peak(ch[2]) == doctest::Approx(0.0f));
    CHECK(r.diagnostics().bank_loaded == false);
}

TEST_CASE("two lead bars count both bars fully") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 2, true}); // lead_bars = 2
    // Marker at 6s, 120 BPM 4/4. Two lead bars = [2s, 6s): 8 beats counted
    // "1,2,3,4,1,2,3,4". Section ends at 2s (the first count), so it fires once
    // just before. (Marker at 6s leaves room for the section before 2s.)
    auto session = make_session(MarkerKind::Drop, 6.0);
    auto ch = render_all(r, session, kSampleRate * 7);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 8); // full count across both lead bars
}

// Find the amplitude of the section onset (beat 1 of the lead bar). The marked
// bank uses base=0.50 and we set a distinct variant amplitude to tell them apart.
float section_onset_amplitude(const std::vector<float>& s) {
    for (float v : s)
        if (std::abs(v) > 0.02f) return std::abs(v);
    return 0.0f;
}

TEST_CASE("a numbered variant plays its own clip when present") {
    auto bank = make_marked_bank();
    // Give Chorus variant 2 a distinct amplitude (0.70 vs base 0.50).
    bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)]
        .variants[2].samples.assign(240, 0.70f);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, false}); // section only, no count noise
    auto session = make_session(MarkerKind::Chorus, 4.0, 120.0, 4, 4, /*variant=*/2);
    auto ch = render_all(r, session, kSampleRate * 6);
    // Section onset amplitude should be the variant's 0.70, not the base 0.50.
    CHECK(section_onset_amplitude(ch[2]) == doctest::Approx(0.70f * VoiceGuideRenderer::kClipGain).epsilon(0.05));
}

TEST_CASE("a numbered variant falls back to the base clip when absent") {
    // Bank has only base clips (no variant 3 for Verse).
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, false});
    auto session = make_session(MarkerKind::Verse, 4.0, 120.0, 4, 4, /*variant=*/3);
    auto ch = render_all(r, session, kSampleRate * 6);
    // Falls back to base amplitude 0.50.
    CHECK(section_onset_amplitude(ch[2]) == doctest::Approx(0.50f * VoiceGuideRenderer::kClipGain).epsilon(0.05));
}

TEST_CASE("section announcement ends right before the count bar, no overlap") {
    // Long section clip (0.4 s) + a marked bank. At 120 BPM 4/4, marker at 4s,
    // the count bar starts at 2s. The section must be placed to end at ~2s, so
    // its audio sits entirely BEFORE the first count and they never overlap.
    auto bank = make_marked_bank();
    const int section_len = static_cast<int>(kSampleRate * 0.4); // 0.4 s
    bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)]
        .base.samples.assign(section_len, 0.5f);

    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);

    // The section is amplitude 0.5; the counts are 0.10*n (n>=1 -> 0.1..). Find
    // the last sample of the loud section audio (above every count); it must land before the
    // count bar start (2 s).
    int last_section = -1;
    const int count_bar_start = static_cast<int>(kSampleRate * 2.0);
    for (int i = 0; i < static_cast<int>(ch[2].size()); ++i)
        if (std::abs(ch[2][static_cast<std::size_t>(i)]) > 0.45f * VoiceGuideRenderer::kClipGain) last_section = i;
    REQUIRE(last_section >= 0);
    // Section audio ends at or just before the count bar start (allow the choke
    // fade + a few ms of slack).
    CHECK(last_section <= count_bar_start + static_cast<int>(kSampleRate * 0.03));
}

TEST_CASE("choke prevents overlapping voices from summing") {
    // A bank whose clips are LONG (1 s) so, without choke, the section clip
    // would still be playing when the count clips fire and they would sum to
    // ~2x amplitude. With choke the new clip silences the previous one, so the
    // peak stays near a single voice (0.5 * kClipGain), never twice that.
    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = kSampleRate;
    const int len = kSampleRate; // 1 s clips
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k)
        bank->sections[static_cast<std::size_t>(k)].base.samples.assign(len, 0.5f);
    for (int n = 2; n < VoiceGuideClipBank::kMaxCount; ++n)
        bank->counts[static_cast<std::size_t>(n)].samples.assign(len, 0.5f);

    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Fast tempo so beats are 0.25 s apart but clips are 1 s — heavy overlap
    // territory without choke.
    auto session = make_session(MarkerKind::Chorus, 4.0, 240.0, 4, 4);
    auto ch = render_all(r, session, kSampleRate * 6);
    // A single voice is 0.5 * kClipGain; two summed voices twice that. With the
    // ~20 ms choke crossfade, samples above the single-voice level should only
    // appear in those brief fade windows — never sustained for whole beats as
    // they would without choke. Assert the overlap fraction is tiny.
    int overlapping = 0;
    int audible = 0;
    for (float v : ch[2]) {
        if (std::abs(v) > 0.02f) ++audible;
        if (std::abs(v) > 0.61f * VoiceGuideRenderer::kClipGain) ++overlapping;
    }
    REQUIRE(audible > 0);
    const double overlap_fraction =
        static_cast<double>(overlapping) / static_cast<double>(audible);
    // 20 ms fades across a handful of beats vs ~1 s of audible voice → well
    // under 10% overlap. Without choke this would be the majority of the buffer.
    CHECK(overlap_fraction < 0.1);
}

// ── Scheduled-jump announcements ─────────────────────────────────────────────

TEST_CASE("a scheduled jump announces its destination before the trigger frame") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // No markers in the song; the jump destination is supplied separately. The
    // jump fires at 4s and lands on a Chorus, so the count bar [2s,4s) names
    // "Chorus" + counts 1-4, and the jump executes on the downbeat.
    auto session = make_song_no_markers();
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;
    jump.kind = MarkerKind::Chorus;
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 4);
}

TEST_CASE("a short jump prioritizes its section over the count") {
    auto bank = make_marked_bank();
    bank->sections[static_cast<std::size_t>(MarkerKind::Verse)]
        .base.samples.assign(static_cast<int>(kSampleRate * 1.5), 0.5f);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_song_no_markers();
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 2; // count bar is [0s, 2s)
    jump.kind = MarkerKind::Verse;
    auto ch = render_all(r, session, kSampleRate * 4, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.counts_fired == 1);
    CHECK(diag.announcements_fired == 1);
}

TEST_CASE("nearby sections prioritize the section and cue over the count") {
    const double section_seconds = 0.6;
    const struct {
        double gap_seconds;
        double bpm;
        double cue_seconds;
        int expected_counts;
    } cases[] = {{2.0, 120.0, 0.2, 6}, {2.0, 120.0, 0.7, 5},
                 {1.4, 120.0, 0.7, 4}, {240.0 / 63.0, 63.0, 1.0, 6}};
    for (const auto& test_case : cases) {
        CAPTURE(test_case.gap_seconds);
        CAPTURE(test_case.bpm);
        auto bank = make_marked_bank();
        bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)]
            .base.samples.assign(static_cast<int>(kSampleRate * section_seconds), 0.6f);
        bank->cues[static_cast<std::size_t>(MarkerKind::AllIn)]
            .samples.assign(static_cast<int>(kSampleRate * test_case.cue_seconds), 0.7f);
        auto session = make_session(MarkerKind::Vamp, 4.0, test_case.bpm);
        Marker chorus;
        chorus.id = "chorus";
        chorus.kind = MarkerKind::Chorus;
        chorus.frame = static_cast<Frame>(std::llround((4.0 + test_case.gap_seconds) * kSampleRate));
        session.songs[0].markers.push_back(chorus);
        Marker cue = chorus;
        cue.id = "all-in";
        cue.kind = MarkerKind::AllIn;
        session.songs[0].markers.push_back(cue);
        VoiceGuideRenderer renderer;
        renderer.set_clip_bank(bank);
        renderer.set_config({true, 1.0f, "monitor", 1, true});
        const auto channels = render_all(renderer, session, kSampleRate * 8);
        CHECK(renderer.diagnostics().announcements_fired == 3);
        CHECK(renderer.diagnostics().counts_fired == test_case.expected_counts);
        CHECK(channels[2][4 * kSampleRate + kSampleRate / 4] == doctest::Approx(0.6f * VoiceGuideRenderer::kClipGain));
        CHECK(channels[2][4 * kSampleRate + 3 * kSampleRate / 4] == doctest::Approx(0.7f * VoiceGuideRenderer::kClipGain));
    }
}

TEST_CASE("an intro a bar into a song is announced from the song start") {
    // Two songs: [0, 4s) ending with a marker at 1s, then [4s, 16s) whose intro
    // sits one bar (2s at 120 BPM) after its start. Playback starts at the
    // second song. The name may not borrow the first song's tail (never played
    // here): it opens the song at 4s and the count keeps the beats that fit.
    auto bank = make_marked_bank();
    bank->sections[static_cast<std::size_t>(MarkerKind::Intro)]
        .base.samples.assign(static_cast<int>(kSampleRate * 0.6), 0.6f);
    auto session = make_session(MarkerKind::Ending, 1.0);
    Region first;
    first.id = "a";
    first.start_frame = 0;
    first.end_frame = 4 * kSampleRate;
    Region second;
    second.id = "b";
    second.start_frame = 4 * kSampleRate;
    second.end_frame = 16 * kSampleRate;
    session.songs[0].regions = {first, second};
    Marker intro;
    intro.id = "intro";
    intro.kind = MarkerKind::Intro;
    intro.frame = 6 * kSampleRate;
    session.songs[0].markers.push_back(intro);

    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    std::array<std::vector<float>, 4> ch;
    for (auto& c : ch) c.assign(static_cast<std::size_t>(8 * kSampleRate), 0.0f);
    constexpr int block = 1024;
    for (Frame start = 4 * kSampleRate; start < 8 * kSampleRate; start += block) {
        const int frames = static_cast<int>(std::min<Frame>(block, 8 * kSampleRate - start));
        float* out[4] = {ch[0].data() + start, ch[1].data() + start,
                         ch[2].data() + start, ch[3].data() + start};
        r.render(out, 4, frames, static_cast<double>(kSampleRate), start, &session, {});
    }
    CHECK(r.diagnostics().announcements_fired == 1);
    CHECK(ch[2][4 * kSampleRate + kSampleRate / 4] == doctest::Approx(0.6f * VoiceGuideRenderer::kClipGain));
    // Beats at 4.0 and 4.5s fall under the name: only "3, 4" remain.
    CHECK(r.diagnostics().counts_fired == 2);
}

TEST_CASE("a jump to a Custom destination plays only the count") {
    auto bank = make_marked_bank();
    // Custom has no recording in a real bank.
    bank->sections[static_cast<std::size_t>(MarkerKind::Custom)].base.samples.clear();
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_song_no_markers();
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;
    jump.kind = MarkerKind::Custom; // no recording
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 0);
    CHECK(diag.counts_fired == 4);
}

TEST_CASE("a scheduled jump's count adapts to the time signature") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // 3/4 song: the count bar before the jump has 3 beats, so the jump is
    // counted "1,2,3" — same adaptation as the linear path, proving both routes
    // share signature_at().
    auto session = make_song_no_markers(120.0, 3, 4);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;
    jump.kind = MarkerKind::Chorus;
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    CHECK(r.diagnostics().counts_fired == 3);
}

// ── Markers and a pending jump coexist (regression) ──────────────────────────
// Bug: a pending automation jump anywhere ahead silenced every typed marker
// between the playhead and the jump — the marker announcement was an `else if`
// to the jump branch, so any active jump suppressed it. A jump further down the
// timeline must NOT stop the markers in between from being announced.

TEST_CASE("a marker is still announced when a jump is pending further ahead") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Marker at 4s; a pending jump lands far later at 12s. Both downbeats fall in
    // the rendered range, so both should announce + count (1 + 1 = 2 each).
    auto session = make_session(MarkerKind::Chorus, 4.0);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 12;
    jump.kind = MarkerKind::Bridge;
    auto ch = render_all(r, session, kSampleRate * 14, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 2); // the marker AND the jump destination
    CHECK(diag.counts_fired == 8);        // 4 + 4
}

TEST_CASE("a jump to a region (Custom kind) leaves earlier markers announced") {
    // Real-world case: an automation cue that jumps to a region/frame carries a
    // Custom kind (no spoken name). It must not gag the section marker ahead.
    auto bank = make_marked_bank();
    bank->sections[static_cast<std::size_t>(MarkerKind::Custom)].base.samples.clear();
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Verse, 4.0);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 12;
    jump.kind = MarkerKind::Custom; // region/frame destination → no name
    auto ch = render_all(r, session, kSampleRate * 14, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1); // the Verse marker still speaks
    CHECK(diag.counts_fired == 8);        // marker count (4) + jump count (4)
}

TEST_CASE("vamp: the marker after the loop is not announced during the vamp") {
    // Reported bug: vamping on "Bridge" made the guide speak "Verse" — the
    // section that follows the loop — because the linear next-marker path
    // announced it even though the vamp jump fires first and never lets the
    // playhead reach it.
    //
    // Layout: Bridge marker at 4s, Verse marker at 12s. The vamp loops
    // [4s, 10s), so its jump triggers at 10s and lands back on the Bridge.
    // The Verse at 12s is unreachable and must stay silent.
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Bridge, 4.0);
    Marker verse;
    verse.id = "m2";
    verse.name = "Verse";
    verse.kind = MarkerKind::Verse;
    verse.frame = static_cast<Frame>(kSampleRate) * 12;
    session.songs[0].markers.push_back(verse);

    VoiceGuideTarget vamp;
    vamp.active = true;
    vamp.at_frame = static_cast<Frame>(kSampleRate) * 10;         // loop end (trigger)
    vamp.destination_frame = static_cast<Frame>(kSampleRate) * 4; // loop start (Bridge)
    vamp.kind = MarkerKind::Bridge;
    auto ch = render_all(r, session, kSampleRate * 11, 1024, vamp);
    auto diag = r.diagnostics();
    // Two announcements only: the Bridge at 4s (linear, before the trigger) and
    // the Bridge again for the vamp wrap at 10s. The Verse never speaks.
    CHECK(diag.announcements_fired == 2);
    CHECK(diag.counts_fired == 8); // 4 for the linear Bridge + 4 for the wrap

    // And the "upcoming marker" readout, sampled mid-vamp (at 8s, while the loop
    // jump is still pending), must name the vamped section rather than the Verse
    // sitting past the loop.
    VoiceGuideRenderer r2;
    r2.set_clip_bank(make_marked_bank());
    r2.set_config({true, 1.0f, "monitor", 1, true});
    render_all(r2, session, kSampleRate * 8, 1024, vamp);
    CHECK(r2.diagnostics().next_marker_kind == std::string("bridge"));
}

TEST_CASE("a marker before the jump trigger is still announced during a vamp") {
    // Guard the other side of the unreachable-marker rule: a marker the playhead
    // DOES cross before the jump fires keeps its announcement.
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Chorus, 4.0);
    VoiceGuideTarget vamp;
    vamp.active = true;
    vamp.at_frame = static_cast<Frame>(kSampleRate) * 10;
    vamp.destination_frame = static_cast<Frame>(kSampleRate) * 2;
    vamp.kind = MarkerKind::Bridge;
    auto ch = render_all(r, session, kSampleRate * 11, 1024, vamp);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 2); // the Chorus at 4s + the vamp wrap
}

TEST_CASE("a jump landing on the same frame as a marker fires once, not twice") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Jump trigger coincides exactly with the marker frame (4s): same downbeat,
    // so it must announce + count once, not double-trigger.
    auto session = make_session(MarkerKind::Chorus, 4.0);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;
    jump.kind = MarkerKind::Chorus;
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 4);
}

TEST_CASE("a jump a beat after a marker replaces it instead of announcing both") {
    // Field report: an automation cue meant to jump away from the Verse sat a
    // beat after the Verse marker, and the guide spoke both sections.
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Verse, 4.0);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate * 4.5); // one beat at 120 BPM
    jump.kind = MarkerKind::Chorus;
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 4);
}

TEST_CASE("a section that plays longer than the lead span keeps its announcement") {
    // Verse at 4s, jump a full lead bar later at 6s: the Verse really plays,
    // so it is announced before the jump destination.
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto session = make_session(MarkerKind::Verse, 4.0);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 6;
    jump.kind = MarkerKind::Chorus;
    auto ch = render_all(r, session, kSampleRate * 8, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.announcements_fired == 2);
    CHECK(diag.counts_fired == 8);
}

// ── Dynamic cues ─────────────────────────────────────────────────────────────
// Cues (Build, All In, ...) are one-shot spoken instructions. A loose cue (away
// from any section downbeat) fires at its own frame with NO count-in. A cue that
// falls inside a section's lead window is chained before the count (name → cue →
// "1,2,3,4"), the count still landing intact on the downbeat.

// Give every cue slot a distinct amplitude (0.30) so a test can pick cue audio
// apart from sections (0.50) and counts (0.10*n).
void add_cue_clips(VoiceGuideClipBank& bank, int len = 240) {
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k)
        if (marker_kind_is_cue(static_cast<MarkerKind>(k)))
            bank.cues[static_cast<std::size_t>(k)].samples.assign(len, 0.30f);
}

// A song with one section marker and one cue marker at the given times.
Session make_session_section_and_cue(MarkerKind section_kind, double section_seconds,
                                     MarkerKind cue_kind, double cue_seconds,
                                     double bpm = 120.0) {
    auto session = make_session(section_kind, section_seconds, bpm);
    Marker cue;
    cue.id = "cue1";
    cue.name = "Cue";
    cue.kind = cue_kind;
    cue.frame = static_cast<Frame>(std::llround(cue_seconds * kSampleRate));
    session.songs[0].markers.push_back(cue);
    return session;
}

TEST_CASE("a loose dynamic cue fires once as a one-shot with no count-in") {
    auto bank = make_marked_bank();
    add_cue_clips(*bank);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Only a cue at 4s, far from any section. It should speak once at 4s and not
    // trigger any count (counts are a section-only behaviour).
    Session session = make_song_no_markers();
    Marker cue;
    cue.id = "cue1";
    cue.name = "Build";
    cue.kind = MarkerKind::Build;
    cue.frame = static_cast<Frame>(kSampleRate) * 4;
    session.songs[0].markers.push_back(cue);

    auto ch = render_all(r, session, kSampleRate * 6);
    auto diag = r.diagnostics();
    CHECK(onsets(ch[2]) == 1);          // exactly one spoken clip
    CHECK(diag.counts_fired == 0);      // no count-in for a cue
    CHECK(diag.announcements_fired == 1);
}

// A guide's bare count-in ("1 . 2 . | 1 2 3 4") arrives as one Count marker per
// number, each on its beat: every one speaks its own number, on its frame.
TEST_CASE("count markers speak their number on their own beat") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    Session session = make_song_no_markers();
    // 120 BPM: beats every 0.5 s. Counts 2, 3, 4 at 1.0, 1.5 and 2.0 s.
    for (int n = 2; n <= 4; ++n) {
        Marker count;
        count.id = "count" + std::to_string(n);
        count.kind = MarkerKind::Count;
        count.variant = n;
        count.frame = static_cast<Frame>(kSampleRate) * n / 2;
        session.songs[0].markers.push_back(count);
    }
    auto ch = render_all(r, session, kSampleRate * 4);
    CHECK(onsets(ch[2]) == 3);
    CHECK(r.diagnostics().announcements_fired == 3);
    for (int n = 2; n <= 4; ++n) {
        CAPTURE(n);
        const auto at = static_cast<std::size_t>(kSampleRate * n / 2 + 10);
        // count[n] is a pulse of 0.10 * n, played at 0.9.
        CHECK(std::abs(ch[2][at]) == doctest::Approx(0.1f * VoiceGuideRenderer::kClipGain * static_cast<float>(n)).epsilon(0.05));
        CHECK(std::abs(ch[2][at - 20]) == doctest::Approx(0.0f));
    }
}

TEST_CASE("a count inside a section's counted lead-in is not said twice") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Chorus at 4 s counts in over [2 s, 4 s); a Count 3 sits on its beat 3.
    auto session = make_session(MarkerKind::Chorus, 4.0);
    Marker count;
    count.id = "count3";
    count.kind = MarkerKind::Count;
    count.variant = 3;
    count.frame = static_cast<Frame>(kSampleRate) * 3;
    session.songs[0].markers.push_back(count);
    render_all(r, session, kSampleRate * 6);
    auto diag = r.diagnostics();
    CHECK(diag.counts_fired == 4);              // the section's own count, intact
    CHECK(diag.announcements_fired == 1);       // the name only: no extra "3"

    // Without the section's count-in, the count marker is what says it.
    VoiceGuideRenderer quiet;
    quiet.set_clip_bank(make_marked_bank());
    quiet.set_config({true, 1.0f, "monitor", 1, false});
    render_all(quiet, session, kSampleRate * 6);
    CHECK(quiet.diagnostics().announcements_fired == 2);
}

TEST_CASE("a cue kind with no recording in this bank stays silent") {
    // No cue clips loaded (English-only cue absent in this language, say).
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());   // sections+counts only, no cues
    r.set_config({true, 1.0f, "monitor", 1, true});
    Session session = make_song_no_markers();
    Marker cue;
    cue.id = "cue1";
    cue.kind = MarkerKind::WorshipFreely;
    cue.frame = static_cast<Frame>(kSampleRate) * 4;
    session.songs[0].markers.push_back(cue);
    auto ch = render_all(r, session, kSampleRate * 6);
    CHECK(peak(ch[2]) == doctest::Approx(0.0f));
    CHECK(r.diagnostics().announcements_fired == 0);
}

TEST_CASE("a cue in a section's lead window is chained before the intact count") {
    auto bank = make_marked_bank();
    add_cue_clips(*bank);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Section (Chorus) at 4s; cue (Build) at the same downbeat (4s). 120 BPM 4/4:
    // count bar [2s,4s). The cue is chained into the lead-in, so the count must
    // STILL be a full "1,2,3,4" landing on the 4s downbeat — unchanged by the cue.
    auto session =
        make_session_section_and_cue(MarkerKind::Chorus, 4.0, MarkerKind::Build, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    auto diag = r.diagnostics();
    CHECK(diag.counts_fired == 4);                 // count unchanged by the cue
    // Section name + chained cue both spoke (2 announcements). The cue must NOT
    // also fire as a loose one-shot (that would be a 3rd).
    CHECK(diag.announcements_fired == 2);
    // Cue audio (0.30) is present somewhere before the count bar.
    bool cue_audio = false;
    for (int i = 0; i < static_cast<int>(kSampleRate * 2.0); ++i)
        if (std::abs(ch[2][static_cast<std::size_t>(i)]) > 0.28f * VoiceGuideRenderer::kClipGain
            && std::abs(ch[2][static_cast<std::size_t>(i)]) < 0.39f * VoiceGuideRenderer::kClipGain)
            cue_audio = true;
    CHECK(cue_audio);
}

TEST_CASE("the chained cue does not displace the count off the downbeat") {
    auto bank = make_marked_bank();
    add_cue_clips(*bank);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, false}); // section+cue only, no count noise
    auto session =
        make_session_section_and_cue(MarkerKind::Verse, 4.0, MarkerKind::AllIn, 4.0);
    auto ch = render_all(r, session, kSampleRate * 6);
    // Both the section (amplitude ~0.50) and the cue (~0.30) speak. They play
    // back-to-back (Playback-style, no gap), so rather than counting onsets we
    // assert both distinct amplitudes appear in the output, and that all audio
    // lands before the 4s downbeat (count-in off → nothing after it).
    bool saw_section = false;
    bool saw_cue = false;
    int last_audible = -1;
    for (int i = 0; i < static_cast<int>(ch[2].size()); ++i) {
        const float a = std::abs(ch[2][static_cast<std::size_t>(i)]);
        if (a > 0.02f) last_audible = i;
        if (a > 0.44f * VoiceGuideRenderer::kClipGain) saw_section = true;  // section 0.50 * gain
        if (a > 0.22f * VoiceGuideRenderer::kClipGain && a < 0.39f * VoiceGuideRenderer::kClipGain) saw_cue = true;  // cue 0.30 * gain
    }
    CHECK(saw_section);
    CHECK(saw_cue);
    CHECK(last_audible <= static_cast<int>(kSampleRate * 4.0));
}

TEST_CASE("a scheduled jump chains a cue attached to its destination marker") {
    auto bank = make_marked_bank();
    add_cue_clips(*bank);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    // The jump TRIGGERS at 4s (count bar [2s,4s)) and lands on a Solo whose
    // marker sits at 10s with a Guitar cue on the same downbeat. The cue lives
    // near the DESTINATION (10s), far from the trigger, yet it must still be
    // chained into the announcement — this is the "jump to Solo+Guitar only
    // said Solo" bug. The count still lands intact at the 4s trigger.
    Session session = make_song_no_markers();
    Marker cue;
    cue.id = "cue1";
    cue.kind = MarkerKind::Guitar;
    cue.frame = static_cast<Frame>(kSampleRate) * 10;
    session.songs[0].markers.push_back(cue);

    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;        // trigger
    jump.destination_frame = static_cast<Frame>(kSampleRate) * 10; // lands here
    jump.kind = MarkerKind::Solo;
    auto ch = render_all(r, session, kSampleRate * 6, 1024, jump);
    auto diag = r.diagnostics();
    CHECK(diag.counts_fired == 4);          // count unchanged by the cue
    // Section name (Solo) AND the chained Guitar cue both speak (2 announcements).
    CHECK(diag.announcements_fired == 2);
    bool saw_cue = false;
    for (int i = 0; i < static_cast<int>(kSampleRate * 2.0); ++i) {
        const float a = std::abs(ch[2][static_cast<std::size_t>(i)]);
        if (a > 0.20f && a < 0.35f) saw_cue = true; // cue amplitude 0.30 * 0.9
    }
    CHECK(saw_cue);
}

TEST_CASE("a jump-chained cue is NOT re-announced when the playhead reaches it") {
    auto bank = make_marked_bank();
    add_cue_clips(*bank);
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    // Sequence: announce a jump to Solo@10s (with a Guitar cue@10s) during the
    // lead-in before the 4s trigger; the cue is spoken chained. Then the jump
    // fires — the playhead jumps to 10s — and plays linearly THROUGH the cue's
    // real position. The Guitar cue must not be spoken a second time.
    Session session = make_song_no_markers();
    Marker cue;
    cue.id = "cue1";
    cue.kind = MarkerKind::Guitar;
    cue.frame = static_cast<Frame>(kSampleRate) * 10;
    session.songs[0].markers.push_back(cue);
    // Make the song long enough to contain frame 10s + a bit.
    session.songs[0].end_frame = static_cast<Frame>(kSampleRate) * 20;

    const int block = 1024;
    const double sr = static_cast<double>(kSampleRate);
    auto render_window = [&](Frame start, Frame count, const VoiceGuideTarget& jt) {
        std::array<std::vector<float>, 4> ch;
        for (auto& c : ch) c.assign(static_cast<std::size_t>(count), 0.0f);
        for (Frame off = 0; off < count; off += block) {
            const int frames =
                static_cast<int>(std::min<Frame>(block, count - off));
            float* out[4] = {ch[0].data() + off, ch[1].data() + off,
                             ch[2].data() + off, ch[3].data() + off};
            r.render(out, 4, frames, sr, start + off, &session, jt);
        }
        return ch;
    };

    // 1) Lead-in + trigger: render [0, 4.1s) with the jump active. The cue is
    //    chained here.
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = static_cast<Frame>(kSampleRate) * 4;
    jump.destination_frame = static_cast<Frame>(kSampleRate) * 10;
    jump.kind = MarkerKind::Solo;
    render_window(0, static_cast<Frame>(kSampleRate * 4.1), jump);
    const uint64_t after_leadin = r.diagnostics().announcements_fired;
    CHECK(after_leadin >= 2); // Solo + Guitar chained

    // 2) Jump executes: playhead lands at 10s (discontinuity → reset_voices).
    //    Render [10s, 11s) linearly with NO active jump. The cue at 10s must be
    //    suppressed exactly once, so announcements_fired does NOT grow.
    VoiceGuideTarget none;
    auto ch2 =
        render_window(static_cast<Frame>(kSampleRate) * 10, kSampleRate, none);
    CHECK(r.diagnostics().announcements_fired == after_leadin); // no repeat
    CHECK(peak(ch2[2]) == doctest::Approx(0.0f));               // silence
}

TEST_CASE("swapping the clip bank mid-clip does not use freed samples") {
    // Regression: toggling the voice guide / changing language / sample rate
    // calls set_clip_bank() from the control thread while a voice may be mid
    // clip on the audio thread. If the voice held a raw pointer into the old
    // bank without pinning it alive, dropping the caller's shared_ptr would free
    // the sample buffer → use-after-free (STATUS_ACCESS_VIOLATION). The Voice
    // now holds a shared_ptr to keep the buffer alive until it finishes.
    auto bank = make_marked_bank();
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});

    // A marker at 2s so the count-in (and section) start firing well before it.
    Session session = make_session(MarkerKind::Chorus, 2.0);

    const int block = 256;
    const double sr = static_cast<double>(kSampleRate);
    std::array<std::vector<float>, 4> ch;
    const Frame total = static_cast<Frame>(kSampleRate * 3);
    for (auto& c : ch) c.assign(static_cast<std::size_t>(total), 0.0f);

    bool swapped = false;
    for (Frame start = 0; start < total; start += block) {
        const int frames = static_cast<int>(std::min<Frame>(block, total - start));
        float* out[4] = {ch[0].data() + start, ch[1].data() + start,
                         ch[2].data() + start, ch[3].data() + start};
        r.render(out, 4, frames, sr, start, &session, {});

        // Once the guide has started speaking, swap in a fresh bank and DROP
        // every other reference to the old one. With the fix, the mid-clip voice
        // keeps the old bank alive; without it this frees the buffer the audio
        // thread is still reading.
        if (!swapped && r.diagnostics().announcements_fired + r.diagnostics().counts_fired > 0) {
            auto fresh = make_marked_bank();
            r.set_clip_bank(fresh);
            bank.reset();   // release the test's own reference to the old bank
            swapped = true;
        }
    }

    CHECK(swapped);                 // the scenario actually exercised the swap
    CHECK(peak(ch[2]) > 0.0f);      // audio kept flowing (no crash, valid reads)
}

// Every test above builds a synthetic bank, so none of them notices a kind that
// is wired up in code but has no recording on disk (or a file whose name does
// not match the kind's token). This one loads the *shipped* pack and checks the
// kinds are actually playable, which is the failure a user would hear as a
// silent marker.
TEST_CASE("shipped voice pack covers every announced kind") {
    const std::string dir = std::string(LT_VOICES_DIR);

    struct Expect { MarkerKind kind; const char* label; bool cue; };
    // Kinds expected in BOTH bundled languages. ad_lib and slowly_build are
    // deliberately absent from the Spanish pack (see CUE_KINDS_WITHOUT_RECORDING
    // on the frontend), so they are not listed here.
    const std::vector<Expect> expects = {
        {MarkerKind::Intro,         "intro",          false},
        {MarkerKind::Verse,         "verse",          false},
        {MarkerKind::Chorus,        "chorus",         false},
        {MarkerKind::Turnaround,    "turnaround",     false},
        {MarkerKind::NextSong,      "next_song",      false},
        {MarkerKind::DrumSolo,      "drum_solo",      false},
        {MarkerKind::BassSolo,      "bass_solo",      false},
        {MarkerKind::GuitarSolo,    "guitar_solo",    false},
        {MarkerKind::TempoUp,       "tempo_up",       true},
        {MarkerKind::TempoDown,     "tempo_down",     true},
        {MarkerKind::Build,         "build",          true},
        {MarkerKind::EaseDown,      "ease_down",      true},
        {MarkerKind::GetReady,      "get_ready",      true},
        {MarkerKind::WorshipFreely, "worship_freely", true},
        {MarkerKind::CountIt,       "count_it",       true},
        {MarkerKind::Silence,       "silence",        true},
        {MarkerKind::Loud,          "loud",           true},
        {MarkerKind::HereWeGo,      "here_we_go",     true},
        {MarkerKind::Horns,         "horns",          true},
    };

    for (const char* lang_cstr : {"es", "en"}) {
        const std::string lang = lang_cstr;
        CAPTURE(lang);
        auto bank = load_voice_guide_bank(dir, lang, kSampleRate);
        // Compare as bool: doctest would otherwise try to stream the shared_ptr.
        REQUIRE(static_cast<bool>(bank));
        for (const auto& e : expects) {
            const std::string label = e.label;
            CAPTURE(label);
            const VoiceGuideClip* clip =
                e.cue ? bank->cue_for(e.kind) : bank->section_for(e.kind, 0);
            REQUIRE(static_cast<bool>(clip));
            CHECK(!clip->samples.empty());
        }
        // A count marker speaks the counts/<n> clip its variant names.
        for (int n = 1; n <= 7; ++n) {
            CAPTURE(n);
            const VoiceGuideClip* clip = bank->cue_for(MarkerKind::Count, n);
            REQUIRE(static_cast<bool>(clip));
            CHECK(!clip->samples.empty());
        }
    }
}

// A cue announced with a count-in (or a section fired as a one-shot) is a wiring
// mistake that the clip bank cannot catch, since both resolve to real audio.
TEST_CASE("new marker kinds report the right category") {
    CHECK(marker_kind_is_cue(MarkerKind::EaseDown));
    CHECK(marker_kind_is_cue(MarkerKind::GetReady));
    CHECK_FALSE(marker_kind_is_cue(MarkerKind::NextSong));

    // Tokens arrive as strings from Rust/TS; an unmapped one silently degrades
    // to Custom, which renders as silence.
    CHECK(marker_kind_from_string("ease_down") == MarkerKind::EaseDown);
    CHECK(marker_kind_from_string("get_ready") == MarkerKind::GetReady);
    CHECK(marker_kind_from_string("next_song") == MarkerKind::NextSong);

    // Instrument solos are sections: name + count-in, never one-shots.
    CHECK_FALSE(marker_kind_is_cue(MarkerKind::DrumSolo));
    CHECK_FALSE(marker_kind_is_cue(MarkerKind::BassSolo));
    CHECK_FALSE(marker_kind_is_cue(MarkerKind::GuitarSolo));
    CHECK(marker_kind_from_string("drum_solo") == MarkerKind::DrumSolo);
    CHECK(marker_kind_from_string("bass_solo") == MarkerKind::BassSolo);
    CHECK(marker_kind_from_string("guitar_solo") == MarkerKind::GuitarSolo);

    // Tempo cues are one-shot warnings, not sections with a count-in.
    CHECK(marker_kind_is_cue(MarkerKind::TempoUp));
    CHECK(marker_kind_is_cue(MarkerKind::TempoDown));
    CHECK(marker_kind_from_string("tempo_up") == MarkerKind::TempoUp);
    CHECK(marker_kind_from_string("tempo_down") == MarkerKind::TempoDown);

    // A count is a one-shot on its own beat.
    CHECK(marker_kind_is_cue(MarkerKind::Count));
    CHECK(marker_kind_from_string("count") == MarkerKind::Count);

    // Count it, Silence, Loud and Here we go are one-shot cues.
    CHECK(marker_kind_is_cue(MarkerKind::CountIt));
    CHECK(marker_kind_is_cue(MarkerKind::Silence));
    CHECK(marker_kind_is_cue(MarkerKind::Loud));
    CHECK(marker_kind_is_cue(MarkerKind::HereWeGo));
    CHECK_FALSE(marker_kind_is_cue(MarkerKind::Custom));
    CHECK(marker_kind_from_string("count_it") == MarkerKind::CountIt);
    CHECK(marker_kind_from_string("silence") == MarkerKind::Silence);
    CHECK(marker_kind_from_string("loud") == MarkerKind::Loud);
    CHECK(marker_kind_from_string("here_we_go") == MarkerKind::HereWeGo);

    // Horns is an instrument cue, a one-shot like Drums or Keys.
    CHECK(marker_kind_is_cue(MarkerKind::Horns));
    CHECK(marker_kind_from_string("horns") == MarkerKind::Horns);
}

// Dragging a marker between the two ruler rows stores a category override. The
// kind (and so the word spoken) is untouched; only the delivery flips, so a
// Chorus parked in the cue row must stop being a count-in target.
TEST_CASE("a category override decides whether a marker is a cue") {
    Marker marker;
    marker.kind = MarkerKind::Chorus;

    // Untouched markers follow their kind, exactly as before the feature.
    CHECK_FALSE(marker.is_cue());

    marker.category_override = MarkerCategoryOverride::Cue;
    CHECK(marker.is_cue());

    // ...and the mirror case: a cue kind announced as a section.
    Marker build;
    build.kind = MarkerKind::Build;
    CHECK(build.is_cue());
    build.category_override = MarkerCategoryOverride::Section;
    CHECK_FALSE(build.is_cue());

    // Inherit is the wire default, so older callers keep the old behaviour.
    build.category_override = MarkerCategoryOverride::Inherit;
    CHECK(build.is_cue());
}

TEST_CASE("category override tokens map from the wire format") {
    CHECK(marker_category_override_from_string("section")
          == MarkerCategoryOverride::Section);
    CHECK(marker_category_override_from_string("cue")
          == MarkerCategoryOverride::Cue);
    // Absent (older callers) and unknown tokens both defer to the kind rather
    // than silently picking a lane.
    CHECK(marker_category_override_from_string("") == MarkerCategoryOverride::Inherit);
    CHECK(marker_category_override_from_string("bogus") == MarkerCategoryOverride::Inherit);
}

// A section kind has no recording under cues/ and vice versa. Without the
// cross-fallback in the clip bank a dragged marker would announce as silence,
// which reads as the drag having broken the marker.
TEST_CASE("dragged markers still resolve a voice clip") {
    VoiceGuideClipBank bank;
    add_cue_clips(bank);
    bank.sections[static_cast<std::size_t>(MarkerKind::Chorus)]
        .base.samples.assign(240, 0.5f);

    // Chorus dragged into the cue row: cue_for must fall back to its section clip.
    const VoiceGuideClip* chorus_as_cue = bank.cue_for(MarkerKind::Chorus);
    REQUIRE(static_cast<bool>(chorus_as_cue));
    CHECK(!chorus_as_cue->samples.empty());

    // Build dragged into the section row: section_for falls back to its cue clip.
    const VoiceGuideClip* build_as_section = bank.section_for(MarkerKind::Build, 0);
    REQUIRE(static_cast<bool>(build_as_section));
    CHECK(!build_as_section->samples.empty());
}

// Arreglos de canción (docs/plans/completed/song-arrangement, paso 08): un arreglo se
// escribe en el timeline como marcas reales, una por bloque, y un verso
// repetido es otra marca con el mismo tipo ("verso" y "verso~2"). La voz guía
// tiene que anunciarlas todas, en orden y con su cuenta, como cualquier marca.
TEST_CASE("an arrangement with a repeated verse announces Verse, Verse, Chorus in order") {
    // Cada tipo con su propia amplitud para saber QUÉ clip sonó.
    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = kSampleRate;
    const int len = 240;
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k)
        bank->sections[static_cast<std::size_t>(k)].base.samples.assign(len, 0.10f);
    bank->sections[static_cast<std::size_t>(MarkerKind::Verse)].base.samples.assign(len, 0.40f);
    bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)].base.samples.assign(len, 0.80f);
    for (int n = 2; n < VoiceGuideClipBank::kMaxCount; ++n)
        bank->counts[static_cast<std::size_t>(n)].samples.assign(len, 0.05f);

    // 120 BPM 4/4 (un compás = 2 s): Verso en 4 s, el verso repetido en 8 s y
    // el coro en 12 s, cada uno con su compás de cuenta delante.
    Session session = make_song_no_markers();
    const auto add = [&](const char* id, MarkerKind kind, double seconds) {
        Marker marker;
        marker.id = id;
        marker.name = id;
        marker.kind = kind;
        marker.frame = static_cast<Frame>(std::llround(seconds * kSampleRate));
        session.songs[0].markers.push_back(marker);
    };
    add("verso", MarkerKind::Verse, 4.0);
    add("verso~2", MarkerKind::Verse, 8.0);
    add("coro", MarkerKind::Chorus, 12.0);

    SUBCASE("with count-in: three announcements and three full counts") {
        VoiceGuideRenderer r;
        r.set_clip_bank(bank);
        r.set_config({true, 1.0f, "monitor", 1, true});
        render_all(r, session, kSampleRate * 14);
        CHECK(r.diagnostics().announcements_fired == 3);
        CHECK(r.diagnostics().counts_fired == 12);
    }

    SUBCASE("the section names come out in the arrangement's order") {
        VoiceGuideRenderer r;
        r.set_clip_bank(bank);
        r.set_config({true, 1.0f, "monitor", 1, false}); // sólo los nombres
        auto ch = render_all(r, session, kSampleRate * 14);
        // Amplitud de cada arranque, en orden.
        std::vector<float> levels;
        int silence = 10000;
        for (float v : ch[2]) {
            const float a = std::abs(v);
            if (a > 0.02f) {
                if (silence > 64) levels.push_back(0.0f);
                levels.back() = std::max(levels.back(), a);
                silence = 0;
            } else {
                ++silence;
            }
        }
        REQUIRE(levels.size() == 3);
        // Verso, verso, coro: los dos primeros iguales, el tercero el doble.
        CHECK(levels[0] == doctest::Approx(levels[1]));
        CHECK(levels[2] == doctest::Approx(levels[0] * 2.0f).epsilon(0.05));
    }
}

// ── Count styles ────────────────────────────────────────────────────────────
// At fast tempos bands count "1 . 2 . | 1 2 3 4" (a half-note bar first) or the
// whole count in half time, instead of a rushed "1 2 3 4". These pin where each
// number lands. The bank marks count n with amplitude 0.10 * n, so the sample a
// few frames after each beat says which number (if any) was spoken there.

namespace {

std::shared_ptr<VoiceGuideClipBank> make_count_bank() {
    auto bank = make_marked_bank();
    bank->counts[1].samples.assign(240, 0.10f);   // make "1" audible too
    return bank;
}

// The number spoken at `seconds` (0 = silence, -1 = the section name), read
// off the marked amplitudes.
int spoken_at(const std::vector<float>& ch, double seconds) {
    const auto frame = static_cast<std::size_t>(std::llround(seconds * kSampleRate)) + 20;
    const float v = std::abs(ch[frame]) / VoiceGuideRenderer::kClipGain;
    if (v < 0.02f) return 0;
    if (std::abs(v - 0.50f) < 0.01f) return -1;
    return static_cast<int>(std::lround(v / 0.10f));
}

// Numbers spoken on each half-second beat in [from, to) at 120 BPM.
std::vector<int> spoken_beats(const std::vector<float>& ch, double from, double to) {
    std::vector<int> out;
    for (double t = from; t < to - 1e-9; t += 0.5) out.push_back(spoken_at(ch, t));
    return out;
}

VoiceGuideConfig style_config(VoiceGuideCountStyle style, int lead_bars = 1) {
    VoiceGuideConfig config{true, 1.0f, "monitor", lead_bars, true};
    config.count_style = style;
    return config;
}

// A region covering the whole song, optionally overriding the count style.
void add_region(Session& session, int count_style) {
    Region region;
    region.id = "r1";
    region.name = "Song";
    region.start_frame = 0;
    region.end_frame = session.songs[0].end_frame;
    region.voice_guide_count_style = count_style;
    session.songs[0].regions.push_back(region);
}

} // namespace

TEST_CASE("count style numbers per beat") {
    using S = VoiceGuideCountStyle;
    std::vector<int> full, half_then_full, half_time;
    for (int b = 0; b < 4; ++b) full.push_back(voice_guide_count_number(S::Full, 4, b));
    for (int b = 0; b < 8; ++b)
        half_then_full.push_back(voice_guide_count_number(S::HalfThenFull, 4, b));
    for (int b = 0; b < 8; ++b) half_time.push_back(voice_guide_count_number(S::HalfTime, 4, b));
    CHECK(full == std::vector<int>{1, 2, 3, 4});
    CHECK(half_then_full == std::vector<int>{1, 0, 2, 0, 1, 2, 3, 4});
    CHECK(half_time == std::vector<int>{1, 0, 2, 0, 3, 0, 4, 0});

    CHECK(voice_guide_count_span_bars(S::Full, 1) == 1);
    CHECK(voice_guide_count_span_bars(S::HalfThenFull, 1) == 2);
    CHECK(voice_guide_count_span_bars(S::HalfTime, 1) == 2);
    CHECK(voice_guide_count_span_bars(S::HalfThenFull, 2) == 3);
    CHECK(voice_guide_count_span_bars(S::HalfTime, 2) == 4);

    // Meters that can't be halved fall back to the plain count.
    CHECK(effective_count_style(S::HalfTime, 3, 4) == S::Full);
    CHECK(effective_count_style(S::HalfThenFull, 6, 8) == S::Full);
    CHECK(effective_count_style(S::HalfThenFull, 4, 4) == S::HalfThenFull);
    CHECK(effective_count_style(S::HalfTime, 2, 4) == S::HalfTime);
    CHECK(voice_guide_count_style_from_int(7) == S::Full);
}

TEST_CASE("full count style keeps the original single-bar 1 2 3 4") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_count_bank());
    r.set_config(style_config(VoiceGuideCountStyle::Full));
    auto session = make_session(MarkerKind::Chorus, 8.0);   // 120 BPM, 4/4
    auto ch = render_all(r, session, kSampleRate * 9);
    CHECK(spoken_beats(ch[2], 6.0, 8.0) == std::vector<int>{1, 2, 3, 4});
    CHECK(spoken_beats(ch[2], 4.0, 5.5) == std::vector<int>{0, 0, 0});
    CHECK(r.diagnostics().counts_fired == 4);
}

TEST_CASE("half-then-full count style speaks 1 . 2 . | 1 2 3 4 over two bars") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_count_bank());
    r.set_config(style_config(VoiceGuideCountStyle::HalfThenFull));
    auto session = make_session(MarkerKind::Chorus, 8.0);
    auto ch = render_all(r, session, kSampleRate * 9);
    CHECK(spoken_beats(ch[2], 4.0, 8.0) == std::vector<int>{1, 0, 2, 0, 1, 2, 3, 4});
    CHECK(r.diagnostics().counts_fired == 6);
    CHECK(r.diagnostics().announcements_fired == 1);
    // The name moves back with the count: it ends right where the "1" of the
    // slow bar starts (4 s), not before the fast bar.
    CHECK(spoken_at(ch[2], 4.0 - 0.003) == -1);
    CHECK(spoken_at(ch[2], 6.0 - 0.003) == 0);
}

TEST_CASE("half-time count style spreads 1 2 3 4 over two bars of half notes") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_count_bank());
    r.set_config(style_config(VoiceGuideCountStyle::HalfTime));
    auto session = make_session(MarkerKind::Chorus, 8.0);
    auto ch = render_all(r, session, kSampleRate * 9);
    CHECK(spoken_beats(ch[2], 4.0, 8.0) == std::vector<int>{1, 0, 2, 0, 3, 0, 4, 0});
    CHECK(r.diagnostics().counts_fired == 4);
}

TEST_CASE("a song's own count style overrides the global one") {
    SUBCASE("region asks for half time, global is full") {
        VoiceGuideRenderer r;
        r.set_clip_bank(make_count_bank());
        r.set_config(style_config(VoiceGuideCountStyle::Full));
        auto session = make_session(MarkerKind::Chorus, 8.0);
        add_region(session, static_cast<int>(VoiceGuideCountStyle::HalfTime));
        auto ch = render_all(r, session, kSampleRate * 9);
        CHECK(spoken_beats(ch[2], 4.0, 8.0) == std::vector<int>{1, 0, 2, 0, 3, 0, 4, 0});
    }
    SUBCASE("region follows the global setting (-1)") {
        VoiceGuideRenderer r;
        r.set_clip_bank(make_count_bank());
        r.set_config(style_config(VoiceGuideCountStyle::HalfThenFull));
        auto session = make_session(MarkerKind::Chorus, 8.0);
        add_region(session, -1);
        auto ch = render_all(r, session, kSampleRate * 9);
        CHECK(spoken_beats(ch[2], 4.0, 8.0) == std::vector<int>{1, 0, 2, 0, 1, 2, 3, 4});
    }
    SUBCASE("region forces the plain count while the global is half time") {
        VoiceGuideRenderer r;
        r.set_clip_bank(make_count_bank());
        r.set_config(style_config(VoiceGuideCountStyle::HalfTime));
        auto session = make_session(MarkerKind::Chorus, 8.0);
        add_region(session, static_cast<int>(VoiceGuideCountStyle::Full));
        auto ch = render_all(r, session, kSampleRate * 9);
        CHECK(spoken_beats(ch[2], 6.0, 8.0) == std::vector<int>{1, 2, 3, 4});
        CHECK(spoken_beats(ch[2], 4.0, 5.5) == std::vector<int>{0, 0, 0});
    }
}

TEST_CASE("half count styles fall back to the plain count in 3/4") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_count_bank());
    r.set_config(style_config(VoiceGuideCountStyle::HalfTime));
    // 120 BPM 3/4: one bar = 1.5 s, so the plain count is 6.5, 7.0, 7.5.
    auto session = make_session(MarkerKind::Chorus, 8.0, 120.0, 3, 4);
    auto ch = render_all(r, session, kSampleRate * 9);
    CHECK(spoken_beats(ch[2], 6.5, 8.0) == std::vector<int>{1, 2, 3});
    CHECK(r.diagnostics().counts_fired == 3);
}

TEST_CASE("with the count off a count style does not move the section name") {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_count_bank());
    VoiceGuideConfig config = style_config(VoiceGuideCountStyle::HalfThenFull);
    config.count_in_enabled = false;
    r.set_config(config);
    auto session = make_session(MarkerKind::Chorus, 8.0);
    auto ch = render_all(r, session, kSampleRate * 9);
    CHECK(r.diagnostics().counts_fired == 0);
    CHECK(spoken_at(ch[2], 6.0 - 0.003) == -1);   // ends one bar before, as before
}

// Plan crossfade, paso 08 (D9): con las regiones solapadas (A [0, 10 s), B
// [6 s, 16 s), ventana [6, 10)) cada marca se anuncia UNA vez, la de B desde
// su inicio, y la saliente no anuncia nada propio tras B.start.
TEST_CASE("crossfade: with overlapping songs every section is announced once") {
    auto bank = make_marked_bank();
    auto session = make_session(MarkerKind::Verse, 1.0);   // A: un verso en 1 s
    Region a;
    a.id = "A";
    a.start_frame = 0;
    a.end_frame = 10 * kSampleRate;
    Region b;
    b.id = "B";
    b.start_frame = 6 * kSampleRate;       // B.start = inicio de la ventana
    b.end_frame = 16 * kSampleRate;
    b.crossfade_in_frames = 4 * kSampleRate;
    session.songs[0].regions = {a, b};
    Marker b_intro;                        // la primera sección de B, en B.start
    b_intro.id = "b-intro";
    b_intro.kind = MarkerKind::Chorus;
    b_intro.frame = 6 * kSampleRate;
    Marker b_later;                        // y otra dentro de B, fuera de la ventana
    b_later.id = "b-later";
    b_later.kind = MarkerKind::Bridge;
    b_later.frame = 12 * kSampleRate;
    session.songs[0].markers.push_back(b_intro);
    session.songs[0].markers.push_back(b_later);

    auto announcements = [&](const Session& s) {
        VoiceGuideRenderer r;
        r.set_clip_bank(bank);
        r.set_config({true, 1.0f, "monitor", 1, true});
        (void)render_all(r, s, 14 * kSampleRate);
        return r.diagnostics().announcements_fired;
    };
    const auto with_crossfade = announcements(session);
    // Sin la ventana (mismas marcas, regiones seguidas) se anuncia lo mismo:
    // la voz guía no sabe de crossfade y no duplica ni pierde nada.
    auto plain = session;
    plain.songs[0].regions[0].end_frame = 6 * kSampleRate;
    plain.songs[0].regions[1].crossfade_in_frames = 0;
    CHECK(with_crossfade == announcements(plain));
    CHECK(with_crossfade == 3);
}

TEST_CASE("an intro a bar into a crossfaded song is announced from the incoming song's start") {
    // Prev song [0, 10s) at 60 BPM with a marker at 3s; the incoming song starts
    // at 6s (a 4 s crossfade window, so the regions overlap) at 100 BPM, with its
    // intro one bar (2.4 s) in. Both regions contain the intro's frame; the
    // incoming one rules: the name opens the song at 6s and the count keeps the
    // beats that fit. Taking the outgoing one put the name before the tempo
    // change and it never fired (only "2 3 4" was heard).
    auto bank = make_marked_bank();
    bank->sections[static_cast<std::size_t>(MarkerKind::Intro)]
        .base.samples.assign(static_cast<int>(kSampleRate * 0.6), 0.6f);
    auto session = make_session(MarkerKind::Ending, 3.0, 60.0);
    session.songs[0].end_frame = 30 * kSampleRate;
    Region outgoing;
    outgoing.id = "a";
    outgoing.start_frame = 0;
    outgoing.end_frame = 10 * kSampleRate;
    Region incoming;
    incoming.id = "b";
    incoming.start_frame = 6 * kSampleRate;
    incoming.end_frame = 30 * kSampleRate;
    incoming.crossfade_in_frames = 4 * kSampleRate;
    session.songs[0].regions = {outgoing, incoming};
    TempoMarker tempo;
    tempo.id = "t";
    tempo.frame = 6 * kSampleRate;
    tempo.bpm = 100.0;
    session.songs[0].tempo_markers.push_back(tempo);
    Marker intro;
    intro.id = "intro";
    intro.kind = MarkerKind::Intro;
    intro.frame = static_cast<Frame>(std::llround(8.4 * kSampleRate));
    session.songs[0].markers.push_back(intro);

    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    auto ch = render_all(r, session, 10 * kSampleRate);
    bool name_at_incoming_start = false;
    for (Frame f = 6 * kSampleRate; f < 6 * kSampleRate + 2000; ++f)
        if (std::abs(ch[2][static_cast<std::size_t>(f)] - 0.6f * VoiceGuideRenderer::kClipGain) < 1e-4f) {
            name_at_incoming_start = true;
            break;
        }
    CHECK(name_at_incoming_start);
}

// Crossfade de medley: la saliente calla dentro de la ventana de solape

namespace {

// Cancion A [0, 16s) y B [12s, 28s) con crossfade de 4 s: ventana [12s, 16s).
// 120 BPM 4/4 (compas = 2 s). Las marcas las pone cada test.
Session make_crossfade_session() {
    Session session;
    session.sample_rate = kSampleRate;
    Song song;
    song.id = "medley";
    song.start_frame = 0;
    song.end_frame = static_cast<Frame>(kSampleRate) * 28;
    song.bpm = 120.0;
    Region a;
    a.id = "A";
    a.start_frame = 0;
    a.end_frame = static_cast<Frame>(kSampleRate) * 16;
    a.flows_into_next = true;
    Region b;
    b.id = "B";
    b.start_frame = static_cast<Frame>(kSampleRate) * 12;
    b.end_frame = static_cast<Frame>(kSampleRate) * 28;
    b.crossfade_in_frames = static_cast<Frame>(kSampleRate) * 4;
    song.regions = {a, b};
    session.songs.push_back(song);
    return session;
}

void add_marker(Session& session, const char* id, MarkerKind kind, double seconds,
                const char* owner) {
    Marker m;
    m.id = id;
    m.name = id;
    m.kind = kind;
    m.frame = static_cast<Frame>(std::llround(seconds * kSampleRate));
    m.owner_region_id = owner;
    session.songs[0].markers.push_back(m);
}

VoiceGuideDiagnostics run_guide(const Session& session, double seconds) {
    VoiceGuideRenderer r;
    r.set_clip_bank(make_marked_bank());
    r.set_config({true, 1.0f, "monitor", 1, true});
    render_all(r, session, static_cast<Frame>(seconds * kSampleRate));
    return r.diagnostics();
}

} // namespace

TEST_CASE("crossfade: an outgoing marker inside the window is not announced") {
    auto session = make_crossfade_session();
    add_marker(session, "out", MarkerKind::Chorus, 14.0, "A");   // dentro de la ventana
    auto diag = run_guide(session, 17.0);
    CHECK(diag.announcements_fired == 0);
    CHECK(diag.counts_fired == 0);
}

TEST_CASE("crossfade: only the incoming markers sound when both overlap") {
    auto session = make_crossfade_session();
    add_marker(session, "out", MarkerKind::Chorus, 14.0, "A");
    add_marker(session, "in", MarkerKind::Bridge, 16.0, "B");    // cuenta 14-16 s, en la ventana
    auto both = run_guide(session, 17.0);

    auto only_incoming = make_crossfade_session();
    add_marker(only_incoming, "in", MarkerKind::Bridge, 16.0, "B");
    auto expected = run_guide(only_incoming, 17.0);

    CHECK(expected.announcements_fired == 1);
    CHECK(expected.counts_fired == 4);
    CHECK(both.announcements_fired == expected.announcements_fired);
    CHECK(both.counts_fired == expected.counts_fired);
}

TEST_CASE("crossfade: a marker without owner is positional and still sounds") {
    auto session = make_crossfade_session();
    add_marker(session, "m", MarkerKind::Chorus, 15.0, "");
    auto diag = run_guide(session, 16.0);
    CHECK(diag.announcements_fired == 1);
    CHECK(diag.counts_fired == 4);
}

TEST_CASE("crossfade: outside the window the outgoing owner changes nothing") {
    auto session = make_crossfade_session();
    add_marker(session, "early", MarkerKind::Chorus, 8.0, "A");   // antes de la ventana
    add_marker(session, "late", MarkerKind::Bridge, 20.0, "A");   // despues de la ventana
    auto with_owner = run_guide(session, 21.0);

    auto plain = make_crossfade_session();
    add_marker(plain, "early", MarkerKind::Chorus, 8.0, "");
    add_marker(plain, "late", MarkerKind::Bridge, 20.0, "");
    auto expected = run_guide(plain, 21.0);

    CHECK(expected.announcements_fired == 2);
    CHECK(with_owner.announcements_fired == expected.announcements_fired);
    CHECK(with_owner.counts_fired == expected.counts_fired);
}

TEST_CASE("crossfade: an outgoing cue inside the window is silent too") {
    auto session = make_crossfade_session();
    auto bank = make_marked_bank();
    bank->cues[static_cast<std::size_t>(MarkerKind::Hits)].samples.assign(240, 0.4f);
    add_marker(session, "cue", MarkerKind::Hits, 13.0, "A");
    VoiceGuideRenderer r;
    r.set_clip_bank(bank);
    r.set_config({true, 1.0f, "monitor", 1, true});
    render_all(r, session, static_cast<Frame>(14 * kSampleRate));
    CHECK(r.diagnostics().announcements_fired == 0);

    auto audible = make_crossfade_session();
    add_marker(audible, "cue", MarkerKind::Hits, 13.0, "B");
    VoiceGuideRenderer r2;
    r2.set_clip_bank(bank);
    r2.set_config({true, 1.0f, "monitor", 1, true});
    render_all(r2, audible, static_cast<Frame>(14 * kSampleRate));
    CHECK(r2.diagnostics().announcements_fired == 1);
}
