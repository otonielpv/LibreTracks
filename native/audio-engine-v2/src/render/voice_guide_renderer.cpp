#include <lt_engine/core/problems.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/core/fs_path.h>
#include <lt_engine/session/tempo_ramp.h>
#include <lt_engine/devices/device_channel_layout.h>

#include <lt_engine/sources/audio_decoder.h>

#include <algorithm>
#include <cerrno>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>

namespace lt {

namespace {

void copy_text(std::array<char, 64>& dst, const std::string& text) noexcept {
    std::fill(dst.begin(), dst.end(), '\0');
    const std::size_t count = std::min(dst.size() - 1, text.size());
    std::memcpy(dst.data(), text.data(), count);
}

void copy_text(std::array<char, 32>& dst, const std::string& text) noexcept {
    std::fill(dst.begin(), dst.end(), '\0');
    const std::size_t count = std::min(dst.size() - 1, text.size());
    std::memcpy(dst.data(), text.data(), count);
}

std::string array_text(const std::array<char, 64>& src) {
    return std::string(src.data());
}
std::string array_text(const std::array<char, 32>& src) {
    return std::string(src.data());
}

std::string normalize_route(std::string route) {
    std::transform(route.begin(), route.end(), route.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    route.erase(route.begin(), std::find_if(route.begin(), route.end(), [](unsigned char c) {
        return std::isspace(c) == 0;
    }));
    route.erase(std::find_if(route.rbegin(), route.rend(), [](unsigned char c) {
        return std::isspace(c) == 0;
    }).base(), route.end());
    return route;
}

// ── Beat-grid helpers (kept identical in spirit to MetronomeRenderer so the
// two stay sample-aligned) ───────────────────────────────────────────────────

std::pair<int, int> signature_at(const Song* song, Frame frame) noexcept {
    if (!song) return {4, 4};
    int beats = std::max(1, song->beats_per_bar);
    int unit = std::max(1, song->beat_unit);
    for (const auto& marker : song->time_signature_markers) {
        if (marker.frame > frame) break;
        beats = std::max(1, marker.beats_per_bar);
        unit = std::max(1, marker.beat_unit);
    }
    return {beats, unit};
}

double bpm_at(const Song* song, Frame frame) noexcept {
    if (!song) return 120.0;
    return tempo_span_at(song, frame).bpm_at(static_cast<double>(frame));
}

Frame timing_segment_start(const Song* song, Frame frame) noexcept {
    if (!song) return 0;
    Frame start = song->start_frame;
    for (const auto& marker : song->tempo_markers) {
        if (marker.frame > frame) break;
        start = std::max(song->start_frame, marker.frame);
    }
    for (const auto& marker : song->time_signature_markers) {
        if (marker.frame > frame) break;
        start = std::max(start, marker.frame);
    }
    return start;
}

// The song whose marker map drives the guide. A song's end_frame comes from its
// audio content (clips/regions), but markers are free to sit past it — a "Next
// Song" marker announces the transition BETWEEN songs, so it lands after the
// last region by definition. Matching only a song strictly covering the playhead
// returned nullptr there, and the guide never even looked at the markers, so the
// announcement silently never fired.
//
// Fall back to the nearest song (the last one starting at or before the
// playhead, else the first). Mirrors the identical fix made for the metronome in
// 6f23974: the timing/marker map exists independently of whether there is audio
// under the playhead. Only a session with no songs at all leaves us without one.
const Song* active_song(const Session* session, Frame frame) noexcept {
    if (!session || session->songs.empty()) return nullptr;
    const Song* fallback = &session->songs.front();
    for (const auto& song : session->songs) {
        if (frame >= song.start_frame && frame < song.end_frame)
            return &song;
        if (song.start_frame <= frame && song.start_frame >= fallback->start_frame)
            fallback = &song;
    }
    return fallback;
}

// Plan crossfade: una marca que la region SALIENTE de un crossfade tiene dentro
// de la ventana de solape [in.start, in.start + N) no se anuncia (ni nombre ni
// cuenta atras): la voz guia solo dice las de la entrante, que son las que el
// musico debe seguir. El dueno lo fija Rust al expandir el crossfade; una marca
// sin dueno es posicional (de la entrante) y suena siempre. Fuera de la ventana
// nada cambia. Sin asignaciones: un recorrido corto de las regiones.
bool silenced_by_crossfade(const Song* song, const Marker& marker) noexcept {
    if (!song || marker.owner_region_id.empty()) return false;
    for (const auto& in : song->regions) {
        if (in.crossfade_in_frames <= 0) continue;
        if (marker.frame < in.start_frame
            || marker.frame >= in.start_frame + in.crossfade_in_frames)
            continue;
        if (in.id == marker.owner_region_id) continue;   // es de la entrante
        for (const auto& out : song->regions) {
            if (out.id == marker.owner_region_id && out.start_frame < in.start_frame)
                return true;
        }
    }
    return false;
}

std::string kind_token(MarkerKind kind) noexcept {
    switch (kind) {
        case MarkerKind::Intro: return "intro";
        case MarkerKind::Verse: return "verse";
        case MarkerKind::PreChorus: return "pre_chorus";
        case MarkerKind::Chorus: return "chorus";
        case MarkerKind::PostChorus: return "post_chorus";
        case MarkerKind::Bridge: return "bridge";
        case MarkerKind::Breakdown: return "breakdown";
        case MarkerKind::Drop: return "drop";
        case MarkerKind::Solo: return "solo";
        case MarkerKind::Outro: return "outro";
        case MarkerKind::Acapella: return "acapella";
        case MarkerKind::Instrumental: return "instrumental";
        case MarkerKind::Interlude: return "interlude";
        case MarkerKind::Refrain: return "refrain";
        case MarkerKind::Tag: return "tag";
        case MarkerKind::Vamp: return "vamp";
        case MarkerKind::Ending: return "ending";
        case MarkerKind::Exhortation: return "exhortation";
        case MarkerKind::Rap: return "rap";
        case MarkerKind::Turnaround: return "turnaround";
        case MarkerKind::AdLib: return "ad_lib";
        case MarkerKind::AllIn: return "all_in";
        case MarkerKind::Bass: return "bass";
        case MarkerKind::BigEnding: return "big_ending";
        case MarkerKind::Break: return "break";
        case MarkerKind::Build: return "build";
        case MarkerKind::DrumsIn: return "drums_in";
        case MarkerKind::Drums: return "drums";
        case MarkerKind::Guitar: return "guitar";
        case MarkerKind::Hits: return "hits";
        case MarkerKind::Hold: return "hold";
        case MarkerKind::KeyChangeDown: return "key_change_down";
        case MarkerKind::KeyChangeUp: return "key_change_up";
        case MarkerKind::Keys: return "keys";
        case MarkerKind::LastTime: return "last_time";
        case MarkerKind::SlowlyBuild: return "slowly_build";
        case MarkerKind::Softly: return "softly";
        case MarkerKind::Swell: return "swell";
        case MarkerKind::WorshipFreely: return "worship_freely";
        case MarkerKind::Count: return "count";
        case MarkerKind::Custom: default: return "custom";
    }
}

} // namespace

// ── Clip bank lookups ────────────────────────────────────────────────────────

const VoiceGuideClip* VoiceGuideClipBank::section_for(MarkerKind kind, int variant) const noexcept {
    const int idx = static_cast<int>(kind);
    if (idx < 0 || idx >= kKindCount) return nullptr;
    // A count dragged into the section row says its number, then counts in.
    if (kind == MarkerKind::Count) return count_for(variant);
    const VoiceGuideSection& section = sections[static_cast<std::size_t>(idx)];
    if (variant >= 1 && variant < VoiceGuideSection::kMaxVariant) {
        const VoiceGuideClip& v = section.variants[static_cast<std::size_t>(variant)];
        if (!v.samples.empty()) return &v;   // numbered variant present
        // else fall through to base
    }
    if (!section.base.samples.empty()) return &section.base;
    // Mirror of the fallback in cue_for: a *cue* kind reaching this lookup was
    // dragged into the section row and has nothing under sections/, so speak
    // its cue recording and let the count-in wrap around it. A section kind
    // with no recording (Custom, or an uncovered one) stays silent.
    if (marker_kind_is_cue(kind)) {
        const VoiceGuideClip& cue = cues[static_cast<std::size_t>(idx)];
        if (!cue.samples.empty()) return &cue;
    }
    return nullptr;
}

const VoiceGuideClip* VoiceGuideClipBank::count_for(int beat_number) const noexcept {
    if (beat_number < 0 || beat_number >= kMaxCount) return nullptr;
    const VoiceGuideClip& clip = counts[static_cast<std::size_t>(beat_number)];
    return clip.samples.empty() ? nullptr : &clip;
}

const VoiceGuideClip* VoiceGuideClipBank::custom_cue_for(const std::string& name) const noexcept {
    if (name.empty()) return nullptr;
    auto it = std::lower_bound(
        custom_cues.begin(), custom_cues.end(), name,
        [](const std::pair<std::string, VoiceGuideClip>& entry, const std::string& key) {
            return entry.first < key;
        });
    if (it == custom_cues.end() || it->first != name || it->second.samples.empty()) return nullptr;
    return &it->second;
}

const VoiceGuideClip* VoiceGuideClipBank::cue_for_marker(const Marker& marker) const noexcept {
    if (marker.kind == MarkerKind::CustomCue) return custom_cue_for(marker.custom_cue);
    return cue_for(marker.kind, marker.variant);
}

const VoiceGuideClip* VoiceGuideClipBank::section_for_marker(const Marker& marker) const noexcept {
    if (marker.kind == MarkerKind::CustomCue) return custom_cue_for(marker.custom_cue);
    return section_for(marker.kind, marker.variant);
}

const VoiceGuideClip* VoiceGuideClipBank::cue_for(MarkerKind kind, int variant) const noexcept {
    const int idx = static_cast<int>(kind);
    if (idx < 0 || idx >= kKindCount) return nullptr;
    // A count has no recording of its own: it speaks its number.
    if (kind == MarkerKind::Count) return count_for(variant);
    const VoiceGuideClip& clip = cues[static_cast<std::size_t>(idx)];
    if (!clip.samples.empty()) return &clip;
    // A *section* kind reaching this lookup can only be one dragged into the
    // cue row; the pack ships no cues/ recording for it, so speak its section
    // clip. The lane chose the delivery (one-shot, no count-in), the kind still
    // chooses the words — otherwise a dragged Chorus would announce as silence.
    //
    // Deliberately NOT a blanket fallback: a genuine cue kind with no recording
    // in the active language must stay silent rather than borrow a section clip.
    if (!marker_kind_is_cue(kind)) return section_for(kind, 0);
    return nullptr;
}

// ── Bank loading (off the audio thread) ──────────────────────────────────────

namespace {

// Trim leading and trailing near-silence so a clip occupies only the spoken
// part. The pack's WAVs are padded to a fixed length with silence tails; left
// untrimmed those tails keep a voice "playing" and force later beats to overlap.
// Keeps a small pad on each side so the consonants aren't clipped. Returns how
// many samples were removed from the start.
std::size_t trim_silence(std::vector<float>& mono, int sample_rate) {
    if (mono.empty()) return 0;
    float peak = 0.0f;
    for (float s : mono) peak = std::max(peak, std::abs(s));
    if (peak <= 1.0e-5f) { mono.clear(); return 0; }   // wholly silent
    const float thr = peak * 0.02f;                  // -34 dB relative gate
    std::size_t first = 0;
    while (first < mono.size() && std::abs(mono[first]) < thr) ++first;
    std::size_t last = mono.size();
    while (last > first && std::abs(mono[last - 1]) < thr) --last;
    const std::size_t pad = static_cast<std::size_t>(std::max(1, sample_rate / 100)); // 10 ms
    first = first > pad ? first - pad : 0;
    last = std::min(mono.size(), last + pad);
    if (first == 0 && last == mono.size()) return 0;
    mono.assign(mono.begin() + static_cast<std::ptrdiff_t>(first),
                mono.begin() + static_cast<std::ptrdiff_t>(last));
    return first;
}

// A missing recording is normal in a bank; one that is there and cannot be read
// is not.
void report_unreadable_clip(const std::string& path, const std::string& reason) {
    errno = 0;
    if (std::FILE* file = open_file(path, "rb")) std::fclose(file);
    else if (errno == ENOENT) return;
    report_problem("voice guide clip failed to load: " + path + ": " + reason);
}

// Decode one file to mono at the target rate, trimming silence. Returns empty on
// any failure (missing file, decode error) — a missing clip is a valid "silent
// slot".
std::vector<float> decode_mono(const std::string& path, int target_sample_rate,
                               std::size_t* trimmed_start = nullptr) {
    int channels = 0;
    Frame duration = 0;
    auto decoded = decode_file_to_float32(path, target_sample_rate, &channels, &duration);
    if (!decoded.is_ok() || channels <= 0) {
        report_unreadable_clip(path, decoded.is_ok() ? "no audio channels" : decoded.error());
        return {};
    }
    const std::vector<float>& interleaved = decoded.unwrap();
    std::vector<float> mono;
    if (channels == 1) {
        mono = interleaved;
    } else {
        // Downmix to mono by averaging channels.
        const std::size_t frames = interleaved.size() / static_cast<std::size_t>(channels);
        mono.assign(frames, 0.0f);
        for (std::size_t f = 0; f < frames; ++f) {
            float sum = 0.0f;
            for (int c = 0; c < channels; ++c)
                sum += interleaved[f * static_cast<std::size_t>(channels)
                                   + static_cast<std::size_t>(c)];
            mono[f] = sum / static_cast<float>(channels);
        }
    }
    const std::size_t trimmed = trim_silence(mono, target_sample_rate);
    if (trimmed_start) *trimmed_start = trimmed;
    return mono;
}

// Position in seconds of the first cue marker of a WAV file, or -1 when it has
// none. Any audio editor can place one, and it travels inside the recording.
double wav_cue_seconds(const std::string& path) {
    std::FILE* file = open_file(path, "rb");
    if (!file) return -1.0;
    auto u32 = [](const unsigned char* b) {
        return static_cast<std::uint32_t>(b[0]) | static_cast<std::uint32_t>(b[1]) << 8
             | static_cast<std::uint32_t>(b[2]) << 16 | static_cast<std::uint32_t>(b[3]) << 24;
    };
    std::uint32_t rate = 0;
    std::int64_t cue_frame = -1;
    unsigned char head[12];
    if (std::fread(head, 1, 12, file) == 12 && std::memcmp(head, "RIFF", 4) == 0
        && std::memcmp(head + 8, "WAVE", 4) == 0) {
        while (std::fread(head, 1, 8, file) == 8) {
            const std::uint32_t size = u32(head + 4);
            unsigned char body[28];
            std::size_t read = 0;
            if (std::memcmp(head, "fmt ", 4) == 0 && size >= 16) {
                read = std::fread(body, 1, 16, file);
                if (read == 16) rate = u32(body + 4);
            } else if (std::memcmp(head, "cue ", 4) == 0 && size >= 28) {
                // Count, then per marker: id, position, chunk, two offsets, frame.
                read = std::fread(body, 1, 28, file);
                if (read == 28 && u32(body) > 0) cue_frame = u32(body + 24);
            }
            // Chunks are padded to an even size.
            const long skip = static_cast<long>(size - read) + static_cast<long>(size & 1u);
            if (std::fseek(file, skip, SEEK_CUR) != 0) break;
        }
    }
    std::fclose(file);
    if (rate == 0 || cue_frame < 0) return -1.0;
    return static_cast<double>(cue_frame) / static_cast<double>(rate);
}

VoiceGuideClip decode_count(const std::string& path, int target_sample_rate) {
    VoiceGuideClip clip;
    std::size_t trimmed = 0;
    clip.samples = decode_mono(path, target_sample_rate, &trimmed);
    if (clip.samples.empty()) return clip;
    const double cue = wav_cue_seconds(path);
    if (cue < 0.0) return clip;
    const double offset = cue * target_sample_rate - static_cast<double>(trimmed);
    clip.beat_offset = static_cast<int>(std::llround(
        std::clamp(offset, 0.0, static_cast<double>(clip.samples.size() - 1))));
    return clip;
}

const char* section_filename(int kind_index) noexcept {
    switch (static_cast<MarkerKind>(kind_index)) {
        case MarkerKind::Intro: return "intro";
        case MarkerKind::Verse: return "verse";
        case MarkerKind::PreChorus: return "pre_chorus";
        case MarkerKind::Chorus: return "chorus";
        case MarkerKind::PostChorus: return "post_chorus";
        case MarkerKind::Bridge: return "bridge";
        case MarkerKind::Breakdown: return "breakdown";
        case MarkerKind::Drop: return "drop";
        case MarkerKind::Solo: return "solo";
        case MarkerKind::Outro: return "outro";
        case MarkerKind::Acapella: return "acapella";
        case MarkerKind::Instrumental: return "instrumental";
        case MarkerKind::Interlude: return "interlude";
        case MarkerKind::Refrain: return "refrain";
        case MarkerKind::Tag: return "tag";
        case MarkerKind::Vamp: return "vamp";
        case MarkerKind::Ending: return "ending";
        case MarkerKind::Exhortation: return "exhortation";
        case MarkerKind::Rap: return "rap";
        case MarkerKind::Turnaround: return "turnaround";
        case MarkerKind::NextSong: return "next_song";
        case MarkerKind::DrumSolo: return "drum_solo";
        case MarkerKind::BassSolo: return "bass_solo";
        case MarkerKind::GuitarSolo: return "guitar_solo";
        // Cue kinds and Custom have no entry in the sections tree.
        default: return nullptr;
    }
}

// Filename stem for a dynamic-cue kind under voices/<lang>/cues/. Returns
// nullptr for section kinds and Custom (no cue recording).
const char* cue_filename(int kind_index) noexcept {
    switch (static_cast<MarkerKind>(kind_index)) {
        case MarkerKind::AdLib: return "ad_lib";
        case MarkerKind::AllIn: return "all_in";
        case MarkerKind::Bass: return "bass";
        case MarkerKind::BigEnding: return "big_ending";
        case MarkerKind::Break: return "break";
        case MarkerKind::Build: return "build";
        case MarkerKind::DrumsIn: return "drums_in";
        case MarkerKind::Drums: return "drums";
        case MarkerKind::Guitar: return "guitar";
        case MarkerKind::Hits: return "hits";
        case MarkerKind::Hold: return "hold";
        case MarkerKind::KeyChangeDown: return "key_change_down";
        case MarkerKind::KeyChangeUp: return "key_change_up";
        case MarkerKind::Keys: return "keys";
        case MarkerKind::LastTime: return "last_time";
        case MarkerKind::SlowlyBuild: return "slowly_build";
        case MarkerKind::Softly: return "softly";
        case MarkerKind::Swell: return "swell";
        case MarkerKind::WorshipFreely: return "worship_freely";
        case MarkerKind::EaseDown: return "ease_down";
        case MarkerKind::GetReady: return "get_ready";
        case MarkerKind::TempoUp: return "tempo_up";
        case MarkerKind::TempoDown: return "tempo_down";
        case MarkerKind::CountIt: return "count_it";
        case MarkerKind::Silence: return "silence";
        case MarkerKind::Loud: return "loud";
        case MarkerKind::HereWeGo: return "here_we_go";
        case MarkerKind::Horns: return "horns";
        default: return nullptr;
    }
}

} // namespace

std::vector<float> load_voice_guide_clip(const std::string& path, int target_sample_rate) {
    if (path.empty() || target_sample_rate <= 0) return {};
    return decode_mono(path, target_sample_rate);
}

std::shared_ptr<VoiceGuideClipBank> load_voice_guide_bank(
    const std::string& voices_dir, const std::string& lang, int target_sample_rate,
    const std::vector<CustomCueSource>& custom_cues) {
    if (voices_dir.empty() || lang.empty() || target_sample_rate <= 0) return nullptr;

    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = static_cast<double>(target_sample_rate);

    const std::string base = voices_dir + "/" + lang;
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k) {
        const char* name = section_filename(k);
        if (!name) continue;  // Custom has no clip
        VoiceGuideSection& section = bank->sections[static_cast<std::size_t>(k)];
        const std::string dir = base + "/sections/";
        section.base.samples = decode_mono(dir + name + ".wav", target_sample_rate);
        for (int v = 1; v < VoiceGuideSection::kMaxVariant; ++v) {
            section.variants[static_cast<std::size_t>(v)].samples =
                decode_mono(dir + name + "_" + std::to_string(v) + ".wav", target_sample_rate);
        }
    }
    for (int n = 1; n < VoiceGuideClipBank::kMaxCount; ++n) {
        bank->counts[static_cast<std::size_t>(n)] =
            decode_count(base + "/counts/" + std::to_string(n) + ".wav", target_sample_rate);
    }
    // Dynamic cues: one file per cue kind under <lang>/cues/. No variants, no
    // count-in. A missing file (e.g. an English-only cue) leaves the slot empty.
    const std::string cues_dir = base + "/cues/";
    for (int k = 0; k < VoiceGuideClipBank::kKindCount; ++k) {
        const char* name = cue_filename(k);
        if (!name) continue;
        bank->cues[static_cast<std::size_t>(k)].samples =
            decode_mono(cues_dir + name + ".wav", target_sample_rate);
    }
    // Anuncios personalizados: cada uno de su archivo, ordenados por nombre
    // para buscarlos sin reservar memoria en el hilo de audio.
    bank->custom_cues.reserve(custom_cues.size());
    for (const auto& cue : custom_cues) {
        VoiceGuideClip clip;
        clip.samples = decode_mono(cue.path, target_sample_rate);
        if (!clip.samples.empty()) bank->custom_cues.emplace_back(cue.name, std::move(clip));
        // Recorded or picked by the user: here a missing file is a failure too.
        else report_problem("voice guide custom cue failed to load: " + cue.path
                            + ": no such file or no audio");
    }
    std::sort(bank->custom_cues.begin(), bank->custom_cues.end(),
              [](const auto& a, const auto& b) { return a.first < b.first; });
    const auto silent = [](const VoiceGuideClip& clip) { return clip.samples.empty(); };
    if (std::all_of(bank->counts.begin(), bank->counts.end(), silent)
        && std::all_of(bank->cues.begin(), bank->cues.end(), silent)
        && std::all_of(bank->sections.begin(), bank->sections.end(),
                       [&](const VoiceGuideSection& section) { return silent(section.base); }))
        report_problem("voice guide has no recordings: " + base + "/counts/1.wav: no such file");
    return bank;
}

// ── Count style ──────────────────────────────────────────────────────────────

VoiceGuideCountStyle voice_guide_count_style_from_int(int value) noexcept {
    switch (value) {
    case static_cast<int>(VoiceGuideCountStyle::HalfThenFull):
        return VoiceGuideCountStyle::HalfThenFull;
    case static_cast<int>(VoiceGuideCountStyle::HalfTime):
        return VoiceGuideCountStyle::HalfTime;
    default:
        return VoiceGuideCountStyle::Full;
    }
}

VoiceGuideCountStyle effective_count_style(VoiceGuideCountStyle style,
                                           int beats_per_bar, int beat_unit) noexcept {
    if (style == VoiceGuideCountStyle::Full) return style;
    // Halving needs an even number of simple beats: 2/4, 4/4, 2/2. 3/4 would
    // land the "2" on beat 3 and 6/8 is felt in dotted quarters, not pairs of
    // eighths — counting those in half notes misleads more than it helps.
    if (beats_per_bar < 2 || beats_per_bar % 2 != 0 || beat_unit > 4)
        return VoiceGuideCountStyle::Full;
    return style;
}

int voice_guide_count_span_bars(VoiceGuideCountStyle style, int lead_bars) noexcept {
    const int bars = std::max(1, lead_bars);
    switch (style) {
    case VoiceGuideCountStyle::HalfThenFull: return bars + 1;
    case VoiceGuideCountStyle::HalfTime:     return bars * 2;
    case VoiceGuideCountStyle::Full:
    default:                                 return bars;
    }
}

int voice_guide_count_number(VoiceGuideCountStyle style, int beats_per_bar,
                             int beat_index) noexcept {
    if (beats_per_bar <= 0 || beat_index < 0) return 0;
    switch (style) {
    case VoiceGuideCountStyle::HalfThenFull:
        // First bar in half notes ("1 . 2 ."), the rest one number per beat.
        if (beat_index < beats_per_bar)
            return (beat_index % 2 == 0) ? beat_index / 2 + 1 : 0;
        return ((beat_index - beats_per_bar) % beats_per_bar) + 1;
    case VoiceGuideCountStyle::HalfTime:
        // Every other beat, numbered 1..N: the full count at half speed.
        return (beat_index % 2 == 0) ? ((beat_index / 2) % beats_per_bar) + 1 : 0;
    case VoiceGuideCountStyle::Full:
    default:
        return (beat_index % beats_per_bar) + 1;
    }
}

// ── Config ───────────────────────────────────────────────────────────────────

void VoiceGuideRenderer::set_config(const VoiceGuideConfig& config) {
    set_enabled(config.enabled);
    set_volume(config.volume);
    lead_bars_.store(std::clamp(config.lead_bars, 1, 4), std::memory_order_release);
    count_in_enabled_.store(config.count_in_enabled, std::memory_order_release);
    count_style_.store(static_cast<int>(config.count_style), std::memory_order_release);
    jumps_only_.store(config.jumps_only, std::memory_order_release);

    std::string route = normalize_route(config.output_route.empty() ? "monitor"
                                                                     : config.output_route);
    copy_text(output_route_, route);
    if (route == "master") {
        route_mode_.store(static_cast<int>(RouteMode::Master), std::memory_order_release);
        route_start_.store(0, std::memory_order_release);
        route_end_.store(1, std::memory_order_release);
    } else if (route.rfind("ext:", 0) == 0) {
        route_mode_.store(static_cast<int>(RouteMode::Ext), std::memory_order_release);
        std::string spec = route.substr(4);
        auto dash = spec.find('-');
        int start = 0;
        int end = 0;
        try {
            if (dash == std::string::npos) {
                start = end = std::max(0, std::stoi(spec));
            } else {
                start = std::max(0, std::stoi(spec.substr(0, dash)));
                end = std::max(start, std::stoi(spec.substr(dash + 1)));
            }
        } catch (...) {
            start = 2;
            end = 3;
        }
        route_start_.store(start, std::memory_order_release);
        route_end_.store(end, std::memory_order_release);
    } else {
        route_mode_.store(static_cast<int>(RouteMode::Monitor), std::memory_order_release);
        route_start_.store(2, std::memory_order_release);
        route_end_.store(3, std::memory_order_release);
    }
}

void VoiceGuideRenderer::set_enabled(bool enabled) {
    enabled_.store(enabled, std::memory_order_release);
}

void VoiceGuideRenderer::set_volume(float volume) {
    volume_.store(std::clamp(volume, 0.0f, kMaxAuxGain), std::memory_order_release);
}

VoiceGuideConfig VoiceGuideRenderer::config() const {
    VoiceGuideConfig config;
    config.enabled = enabled_.load(std::memory_order_acquire);
    config.volume = volume_.load(std::memory_order_acquire);
    config.output_route = array_text(output_route_);
    config.lead_bars = lead_bars_.load(std::memory_order_acquire);
    config.count_in_enabled = count_in_enabled_.load(std::memory_order_acquire);
    config.count_style =
        voice_guide_count_style_from_int(count_style_.load(std::memory_order_acquire));
    config.jumps_only = jumps_only_.load(std::memory_order_acquire);
    return config;
}

bool VoiceGuideRenderer::ducks_guide_tracks(const Session* session,
                                            const VoiceGuideTarget& jump_target,
                                            Frame frame,
                                            double sample_rate) const noexcept {
    if (!jump_target.active || !session || sample_rate <= 0.0) return false;
    if (!enabled_.load(std::memory_order_acquire)
        || !jumps_only_.load(std::memory_order_acquire))
        return false;
    if (frame >= jump_target.at_frame) return false;
    const Song* song = active_song(session, jump_target.at_frame - 1);
    if (!song) return false;

    // Same span the announcement uses (count style of the destination's song,
    // lead bars, count on/off) plus one bar for the section name and chained
    // cues spoken before the count. The tempo is read just before the jump:
    // a ramp shifts it by a few frames at most, well inside that spare bar.
    const Frame probe = jump_target.at_frame - 1;
    const double bpm = bpm_at(song, probe);
    const auto [beats_per_bar, beat_unit] = signature_at(song, probe);
    const double beat_frames =
        sample_rate * 60.0 / bpm * (4.0 / static_cast<double>(beat_unit));
    if (!std::isfinite(beat_frames) || beat_frames < 1.0) return false;

    const Frame anchor = jump_target.destination_frame > 0 ? jump_target.destination_frame
                                                           : jump_target.at_frame;
    VoiceGuideCountStyle style =
        voice_guide_count_style_from_int(count_style_.load(std::memory_order_acquire));
    const Song* anchor_song = active_song(session, anchor);
    if (anchor_song) {
        for (const auto& region : anchor_song->regions) {
            if (anchor < region.start_frame || anchor >= region.end_frame) continue;
            if (region.voice_guide_count_style >= 0)
                style = voice_guide_count_style_from_int(region.voice_guide_count_style);
            break;
        }
    }
    style = effective_count_style(style, beats_per_bar, beat_unit);
    const int lead_bars = lead_bars_.load(std::memory_order_acquire);
    const int bars = count_in_enabled_.load(std::memory_order_acquire)
        ? voice_guide_count_span_bars(style, lead_bars)
        : lead_bars;
    const Frame span = static_cast<Frame>(
        std::llround(static_cast<double>(beats_per_bar * (bars + 1)) * beat_frames));
    return frame >= jump_target.at_frame - span;
}

void VoiceGuideRenderer::set_clip_bank(std::shared_ptr<const VoiceGuideClipBank> bank) noexcept {
    if (bank) {
        std::lock_guard<std::mutex> lock(kept_banks_mutex_);
        kept_banks_.push_back(bank);
    }
    bank_present_.store(bank != nullptr, std::memory_order_release);
#if !defined(_MSC_VER)
    std::atomic_store_explicit(&bank_, std::move(bank), std::memory_order_release);
#else
    bank_.store(std::move(bank), std::memory_order_release);
#endif
}

void VoiceGuideRenderer::collect_retired() {
    std::vector<std::shared_ptr<const VoiceGuideClipBank>> unused;
    {
        std::lock_guard<std::mutex> lock(kept_banks_mutex_);
        auto in_use = [](const auto& bank) { return bank.use_count() > 1; };
        const auto first = std::stable_partition(kept_banks_.begin(), kept_banks_.end(), in_use);
        std::move(first, kept_banks_.end(), std::back_inserter(unused));
        kept_banks_.erase(first, kept_banks_.end());
    }
    // A count of 1 is ours alone: nobody can take a new reference from it. The
    // fence pairs with the audio thread's release of its own.
    std::atomic_thread_fence(std::memory_order_acquire);
}

// ── Voice pool ───────────────────────────────────────────────────────────────

// Start a short fade-out on every voice that is still playing, so the next
// announcement replaces them cleanly instead of talking over them.
void VoiceGuideRenderer::choke_active_voices(double sample_rate) noexcept {
    const int fade = std::max(1, static_cast<int>(sample_rate * 0.020)); // ~20 ms
    for (auto& v : voices_) {
        if (!v.active() || v.fade_remaining >= 0) continue;
        v.fade_remaining = fade;
        v.fade_total = fade;
    }
}

void VoiceGuideRenderer::trigger_clip(
    const VoiceGuideClip* clip, float gain, double sample_rate,
    const std::shared_ptr<const VoiceGuideClipBank>& bank, int from_sample) noexcept {
    if (!clip || clip->samples.empty()) return;
    // Choke whatever is still playing so voices never overlap (Playback-style).
    choke_active_voices(sample_rate);
    // Pick a voice that is NOT mid-choke if possible, so we keep the fading tail.
    Voice* v = nullptr;
    for (std::size_t i = 0; i < voices_.size(); ++i) {
        if (!voices_[i].active()) { v = &voices_[i]; break; }
    }
    if (!v) {
        // All voices busy; steal the one with the fewest samples remaining.
        v = &voices_[0];
        for (std::size_t i = 0; i < voices_.size(); ++i) {
            if ((voices_[i].total - voices_[i].index) < (v->total - v->index))
                v = &voices_[i];
        }
    }
    v->samples = clip->samples.data();
    v->total = static_cast<int>(clip->samples.size());
    v->index = from_sample;
    v->gain = gain;
    v->fade_remaining = -1;
    v->fade_total = 0;
    // Pin the bank the sample pointer lives in, so a bank swap can't free it
    // mid-clip (see Voice::bank).
    v->bank = bank;
}

void VoiceGuideRenderer::reset_voices(double sample_rate) noexcept {
    // Release rather than truncate. Dropping `samples` on the spot cuts the
    // announcement mid-waveform, and the guide is mixed after the song's master
    // gain on a fader that goes above unity — that step is an audible pop on
    // every jump, and on a vamp it lands on every wrap because the guide is
    // announcing the destination exactly when the wrap fires. The choke ramp
    // already exists for overlapping announcements; use it here too.
    choke_active_voices(sample_rate);
    last_section_frame_ = -1;
    last_count_frame_ = -1;
    last_cue_frame_ = -1;
    last_chained_cue_frame_ = -1;
}

const Marker* VoiceGuideRenderer::upcoming_marker(const Song* song, Frame frame) noexcept {
    if (!song) return nullptr;
    const Marker* best = nullptr;
    for (const auto& marker : song->markers) {
        if (marker.kind == MarkerKind::Custom) continue;       // no recording
        if (marker.is_cue()) continue;                         // cues aren't downbeat targets
        if (marker.frame < frame) continue;
        if (silenced_by_crossfade(song, marker)) continue;     // de la saliente
        if (!best || marker.frame < best->frame) best = &marker;
    }
    return best;
}

const Marker* VoiceGuideRenderer::upcoming_cue(const Song* song, Frame frame) noexcept {
    if (!song) return nullptr;
    const Marker* best = nullptr;
    for (const auto& marker : song->markers) {
        if (!marker.is_cue()) continue;
        if (marker.frame < frame) continue;
        if (silenced_by_crossfade(song, marker)) continue;     // de la saliente
        if (!best || marker.frame < best->frame) best = &marker;
    }
    return best;
}

// ── Render ───────────────────────────────────────────────────────────────────

void VoiceGuideRenderer::render(float** output_channels,
                                int num_channels,
                                int num_frames,
                                double sample_rate,
                                Frame timeline_frame,
                                const Session* session,
                                const VoiceGuideTarget& jump_target,
                                const int* active_output_channels,
                                int active_output_channel_count) noexcept {
    if (num_channels <= 0 || num_frames <= 0 || sample_rate <= 0.0) return;

    // A discontinuity (seek/jump) invalidates in-flight voices and fire history.
    if (last_render_end_ >= 0 && timeline_frame != last_render_end_)
        reset_voices(sample_rate);
    last_render_end_ = timeline_frame + num_frames;

    const bool enabled = enabled_.load(std::memory_order_acquire);
    const float volume = volume_.load(std::memory_order_acquire);
    const float target_gain = enabled ? volume : 0.0f;

    if (!enabled && current_output_gain_ <= 0.000001f) {
        copy_text(muted_reason_, "disabled");
        return;
    }

#if !defined(_MSC_VER)
    std::shared_ptr<const VoiceGuideClipBank> bank =
        std::atomic_load_explicit(&bank_, std::memory_order_acquire);
#else
    std::shared_ptr<const VoiceGuideClipBank> bank = bank_.load(std::memory_order_acquire);
#endif
    if (!bank) {
        copy_text(muted_reason_, "no_bank");
        // Still ramp the gain down so a mid-clip disable fades cleanly.
        if (current_output_gain_ <= 0.000001f) return;
    }

    const Song* song = active_song(session, timeline_frame);
    if (!song) {
        copy_text(muted_reason_, "no_active_song");
        if (current_output_gain_ <= 0.000001f) return;
    }

    // Resolve the configured output route. The legacy monitor bus uses
    // channels 2-3 when available, else falls back to the main pair.
    int left = 0;
    int right = std::min(1, num_channels - 1);
    const int mode = route_mode_.load(std::memory_order_acquire);
    if (mode == static_cast<int>(RouteMode::Monitor)) {
        if (num_channels >= 4) {
            left = 2;
            right = 3;
            copy_text(route_resolved_, "monitor");
        } else {
            copy_text(route_resolved_, "monitor_fallback_master");
        }
    } else if (mode == static_cast<int>(RouteMode::Ext)) {
        const int mapped_left = device_layout::callback_channel_for_physical(
            route_start_.load(std::memory_order_acquire), active_output_channels,
            active_output_channel_count, num_channels);
        const int mapped_right = device_layout::callback_channel_for_physical(
            route_end_.load(std::memory_order_acquire), active_output_channels,
            active_output_channel_count, num_channels);
        if (mapped_left >= 0 && mapped_right >= 0) {
            left = mapped_left;
            right = mapped_right;
            copy_text(route_resolved_, "ext");
        } else {
            copy_text(route_resolved_, "ext_fallback_master");
        }
    } else {
        copy_text(route_resolved_, "master");
    }

    copy_text(muted_reason_, "");

    const int lead_bars = lead_bars_.load(std::memory_order_acquire);
    const bool count_in = count_in_enabled_.load(std::memory_order_acquire);
    const VoiceGuideCountStyle global_style =
        voice_guide_count_style_from_int(count_style_.load(std::memory_order_acquire));
    // Solo en saltos: las marcas y los avisos sueltos los dice la guia grabada
    // de la secuencia; aqui solo se anuncia el destino de un salto programado.
    const bool jumps_only = jumps_only_.load(std::memory_order_acquire);

    for (int f = 0; f < num_frames; ++f) {
        const float ramp_frames = static_cast<float>(std::max(1.0, sample_rate * 0.010));
        current_output_gain_ += (target_gain - current_output_gain_) / ramp_frames;
        if (std::abs(current_output_gain_ - target_gain) < 1.0e-6f)
            current_output_gain_ = target_gain;

        const Frame abs_frame = timeline_frame + f;

        if (song && bank) {
            const double bpm = bpm_at(song, abs_frame);
            const auto [beats_per_bar, beat_unit] = signature_at(song, abs_frame);
            const double quarter_note_frames = sample_rate * 60.0 / bpm;
            const double beat_frames = quarter_note_frames * (4.0 / static_cast<double>(beat_unit));

            if (std::isfinite(beat_frames) && beat_frames >= 1.0) {
                // Count style of the song a downbeat belongs to: that song's
                // own override (its region), else the global setting, then
                // degraded to Full if this meter can't be counted in halves.
                auto style_for = [&](Frame anchor) {
                    VoiceGuideCountStyle style = global_style;
                    const Region* owner = nullptr;
                    for (const auto& region : song->regions) {
                        if (anchor < region.start_frame || anchor >= region.end_frame)
                            continue;
                        // En una ventana de crossfade, la entrante.
                        if (!owner || region.start_frame > owner->start_frame)
                            owner = &region;
                    }
                    if (owner && owner->voice_guide_count_style >= 0)
                        style = voice_guide_count_style_from_int(
                            owner->voice_guide_count_style);
                    return effective_count_style(style, beats_per_bar, beat_unit);
                };
                // The frame `beats` beats before a target downbeat. Inside a
                // tempo ramp the beats before it are not evenly spaced: they
                // are laid back along the ramp from the target itself, so the
                // count lands on the same frames whatever frame we are on.
                auto frame_before = [&](Frame target, double beats) {
                    const TempoSpan ramp = tempo_span_at(song, target - 1);
                    if (!ramp.is_ramp())
                        return target - static_cast<Frame>(std::llround(beats * beat_frames));
                    const double quarters = beats * 4.0 / static_cast<double>(beat_unit);
                    return static_cast<Frame>(std::llround(
                        ramp.frame_after(static_cast<double>(target), -quarters, sample_rate)));
                };
                // Frames between the start of the count and the downbeat. With
                // the count off only the name plays, at the plain lead distance.
                auto lead_span_for = [&](VoiceGuideCountStyle style, Frame target) {
                    const int bars = count_in
                        ? voice_guide_count_span_bars(style, lead_bars)
                        : lead_bars;
                    return target - frame_before(target, beats_per_bar * bars);
                };
                // Two independent announce targets, evaluated separately so one
                // never silences the other (a pending automation jump further
                // down the timeline must not stop the markers in between from
                // being announced):
                //   1. the next typed marker ahead of the playhead, and
                //   2. the scheduled-jump destination, if one is pending
                //      (announce where you're jumping TO, before it fires). Its
                //      trigger frame may be behind us in linear time — you can
                //      jump backwards — so we key off the trigger frame, not the
                //      playhead. When the jump lands on exactly the same frame as
                //      the upcoming marker they are the same downbeat: dedupe so
                //      it only fires once.
                const Marker* marker = upcoming_marker(song, abs_frame);
                const Frame marker_frame = marker ? marker->frame : -1;
                const Frame jump_frame =
                    (jump_target.active && jump_target.at_frame > abs_frame)
                        ? jump_target.at_frame
                        : -1;
                // Playback never proceeds past a pending jump's trigger frame —
                // the jump fires there and takes the playhead elsewhere. Markers
                // beyond that horizon are unreachable and must not be announced
                // or reported. Unlike `jump_frame`, this stays valid on the
                // trigger frame itself, so the last block before the jump does
                // not briefly "see" the section after the loop. This is the vamp
                // bug: vamping on "Bridge" spoke the "Verse" that follows it.
                const Frame reachable_horizon =
                    jump_target.active ? jump_target.at_frame : -1;
                // A marker just before the jump (an automation cue dropped a
                // beat after the section it means to replace, or a wait before
                // its jump) is the same moment for the listener: announcing it
                // too spoke two sections over each other. Inside the jump's
                // lead span the jump wins; a section that plays for longer
                // than that is still announced on its own.
                const bool marker_superseded_by_jump =
                    jump_frame > abs_frame && marker_frame >= 0
                    && marker_frame < jump_frame
                    && marker_frame > jump_frame
                        - lead_span_for(style_for(jump_frame), jump_frame);
                const bool marker_unreachable =
                    (reachable_horizon >= 0 && marker_frame > reachable_horizon)
                    || marker_superseded_by_jump;

                // Fire (section + count) for one target downbeat. Each beat-frame
                // guard keys off the absolute frame, so distinct targets that
                // happen to share this block fire on their own frames.
                auto announce_target =
                    [&](Frame target_frame, const VoiceGuideClip* section,
                        Frame cue_anchor_frame, bool is_jump) {
                        if (target_frame <= abs_frame) return;

                        // Layout (no overlap — Playback-style):
                        //   count bar  = the `lead_bars` bars immediately before
                        //               the target downbeat; full count "1..N".
                        //   cues       = dynamic-cue markers attached to the
                        //               destination (within a lead-window-sized
                        //               span ending at `cue_anchor_frame`) are
                        //               chained right before the count, stacked
                        //               backward so they END at count_bar_start.
                        //   section    = spoken name placed to END where the first
                        //               chained cue begins (or at count_bar_start
                        //               when there are no cues).
                        // For a linear marker, cue_anchor_frame == target_frame. For
                        // a jump, target_frame is the TRIGGER (where the count lands)
                        // while cue_anchor_frame is the DESTINATION marker, so cues
                        // attached to the jump's destination still get announced.
                        // The count style follows the DESTINATION's song (for a
                        // jump, where you land, not where the trigger sits).
                        const VoiceGuideCountStyle style = style_for(cue_anchor_frame);
                        const Frame lead_span = lead_span_for(style, target_frame);
                        const Frame count_bar_start = target_frame - lead_span;
                        const Frame cue_window_start = cue_anchor_frame - lead_span;

                        // Gather cues attached to the destination, in timeline
                        // order, and compute where the chained block of cue audio
                        // begins. The cues speak back-to-back ending at
                        // count_bar_start, so the earliest cue's start is the
                        // section name's end point. (kMaxChainedCues caps the stack
                        // so a pile of cues on one downbeat can't run unbounded.)
                        constexpr int kMaxChainedCues = 3;
                        const VoiceGuideClip* chained[kMaxChainedCues] = {};
                        Frame chained_marker_frame[kMaxChainedCues] = {};
                        int chained_count = 0;
                        for (const auto& cue : song->markers) {
                            if (!cue.is_cue()) continue;
                            // A count sits on its own beat: it is never moved
                            // into a lead-in (see the loose-cue pass).
                            if (cue.kind == MarkerKind::Count) continue;
                            if (cue.frame < cue_window_start || cue.frame > cue_anchor_frame)
                                continue;
                            if (silenced_by_crossfade(song, cue)) continue;
                            const VoiceGuideClip* clip = bank->cue_for_marker(cue);
                            if (!clip) continue;            // no recording in this lang
                            if (chained_count >= kMaxChainedCues) break;
                            // Insertion sort by marker frame (small N).
                            int pos = chained_count;
                            while (pos > 0
                                   && chained_marker_frame[pos - 1] > cue.frame) {
                                chained[pos] = chained[pos - 1];
                                chained_marker_frame[pos] = chained_marker_frame[pos - 1];
                                --pos;
                            }
                            chained[pos] = clip;
                            chained_marker_frame[pos] = cue.frame;
                            ++chained_count;
                        }

                        // Walk the chained cues from last to first, assigning each
                        // an end frame (the previous block's start) and firing it
                        // when its start lands on this frame. block_start ends up
                        // as the earliest cue's start = the section name's end.
                        // Firing keys off `cue_start == abs_frame`, which each
                        // absolute frame hits exactly once across contiguous blocks
                        // (abs_frame is monotonic), so no scalar guard is needed to
                        // fire-once. We still record the latest chained marker frame
                        // for the loose-cue path's belt-and-suspenders dedup.
                        Frame announcement_frames = section
                            ? static_cast<Frame>(section->samples.size()) : 0;
                        for (int index = 0; index < chained_count; ++index)
                            announcement_frames += static_cast<Frame>(chained[index]->samples.size());
                        Frame available_start = song->start_frame;
                        if (!is_jump) {
                            for (const auto& previous : song->markers) {
                                if (previous.is_cue() || previous.frame >= target_frame) continue;
                                if (previous.kind == MarkerKind::Custom) continue;
                                // Una marca muda de la saliente no limita el hueco.
                                if (silenced_by_crossfade(song, previous)) continue;
                                available_start = std::max(available_start, previous.frame + 1);
                            }
                            // Nor before the song the marker belongs to: an intro
                            // a bar into a song must not borrow the previous
                            // song's tail, which is never played when the song
                            // is started on its own. The name then opens the
                            // song and the count keeps only the beats that fit.
                            // Dentro de una ventana de crossfade dos canciones
                            // contienen el destino: manda la ENTRANTE (la que
                            // empieza más tarde). Con la saliente, el nombre se
                            // colocaba antes de que empezase la entrante y su
                            // fotograma dependía de un tempo que aún no regía.
                            const Region* owner = nullptr;
                            for (const auto& region : song->regions) {
                                if (target_frame <= region.start_frame
                                    || target_frame > region.end_frame)
                                    continue;
                                if (!owner || region.start_frame > owner->start_frame)
                                    owner = &region;
                            }
                            if (owner)
                                available_start = std::max(available_start, owner->start_frame);
                        }
                        // How far ahead of its beat a number starts talking.
                        auto pickup_of = [&](int number) {
                            const VoiceGuideClip* clip = bank->count_for(number);
                            return clip ? static_cast<Frame>(clip->beat_offset) : Frame{0};
                        };
                        const Frame count_start = count_in
                            ? count_bar_start
                                - pickup_of(voice_guide_count_number(style, beats_per_bar, 0))
                            : count_bar_start;
                        const Frame announcement_end = std::max(
                            count_start, available_start + announcement_frames);
                        Frame block_start = announcement_end;
                        for (int i = chained_count - 1; i >= 0; --i) {
                            const Frame cue_start =
                                block_start - static_cast<Frame>(chained[i]->samples.size());
                            if (cue_start == abs_frame && cue_start >= timeline_frame) {
                                trigger_clip(chained[i], kClipGain, sample_rate, bank);
                                last_chained_cue_frame_ = chained_marker_frame[i];
                                // For a jump, remember the destination cue's REAL
                                // frame so the later linear pass over it doesn't
                                // re-announce what we just spoke in the lead-in.
                                // (Survives the post-jump reset_voices.)
                                if (is_jump)
                                    jump_chained_cue_frame_ = chained_marker_frame[i];
                                announcements_fired_.fetch_add(1, std::memory_order_relaxed);
                            }
                            block_start = cue_start;
                        }

                        // Section announcement: fire so its (trimmed) length ends
                        // at block_start (= count_bar_start when no cues chained).
                        if (section) {
                            const Frame section_start =
                                block_start - static_cast<Frame>(section->samples.size());
                            if (section_start == abs_frame
                                && section_start >= timeline_frame
                                && section_start != last_section_frame_) {
                                trigger_clip(section, kClipGain, sample_rate, bank);
                                last_section_frame_ = section_start;
                                announcements_fired_.fetch_add(1, std::memory_order_relaxed);
                            }
                        }

                        // Count over the lead span, laid out by the style: every
                        // beat "1..N" (Full), a half-note bar first ("1 . 2 . |
                        // 1 2 3 4") or the whole count at half speed. Always
                        // plays only after the section and chained cues finish.
                        if (count_in) {
                            const int lead_beats =
                                beats_per_bar * voice_guide_count_span_bars(style, lead_bars);
                            const bool in_ramp = tempo_span_at(song, target_frame - 1).is_ramp();
                            for (int b = 0; b < lead_beats; ++b) {
                                const Frame beat_frame = in_ramp
                                    ? frame_before(target_frame, lead_beats - b)
                                    : count_bar_start
                                        + static_cast<Frame>(std::llround(b * beat_frames));
                                if (beat_frame < abs_frame) continue;
                                const int beat_number =
                                    voice_guide_count_number(style, beats_per_bar, b);
                                if (beat_number <= 0) continue;   // silent half beat
                                const Frame pickup = pickup_of(beat_number);
                                const Frame start = beat_frame - pickup;
                                // On the beat itself only when playback began
                                // too late for the start: say the rest of it.
                                if (abs_frame != start && abs_frame != beat_frame) continue;
                                if (start < announcement_end) continue;
                                if (beat_frame != last_count_frame_) {
                                    trigger_clip(bank->count_for(beat_number), kClipGain,
                                                 sample_rate, bank,
                                                 static_cast<int>(abs_frame - start));
                                    last_count_frame_ = beat_frame;
                                    counts_fired_.fetch_add(1, std::memory_order_relaxed);
                                }
                            }
                        }
                    };

                // Diagnostics report the soonest pending downbeat of either kind.
                Frame soonest = -1;
                MarkerKind soonest_kind = MarkerKind::Custom;
                if (jump_frame > abs_frame) {
                    soonest = jump_frame;
                    soonest_kind = jump_target.kind;
                }
                if (marker_frame > abs_frame && !marker_unreachable
                    && (soonest < 0 || marker_frame < soonest)) {
                    soonest = marker_frame;
                    soonest_kind = marker->kind;
                }
                if (soonest > abs_frame) {
                    next_marker_frame_.store(soonest, std::memory_order_release);
                    copy_text(next_marker_kind_, kind_token(soonest_kind));
                } else {
                    next_marker_frame_.store(-1, std::memory_order_release);
                    copy_text(next_marker_kind_, "");
                }

                // The jump destination's section wins on its own downbeat; the
                // marker is announced independently unless it lands on that exact
                // frame (same downbeat — fire once). For the jump the cue anchor is
                // the DESTINATION marker (where attached cues live), distinct from
                // the trigger frame; for a linear marker the anchor is itself.
                if (jump_frame > abs_frame) {
                    const Frame jump_dest = jump_target.destination_frame > 0
                        ? jump_target.destination_frame
                        : jump_frame;
                    const VoiceGuideClip* section =
                        bank->section_for(jump_target.kind, jump_target.variant);
                    // A custom announcement is found by the marker's file
                    // name, which the jump does not carry.
                    if (jump_target.kind == MarkerKind::CustomCue) {
                        for (const auto& dest : song->markers) {
                            if (dest.frame != jump_dest || dest.is_cue()
                                || dest.kind != MarkerKind::CustomCue)
                                continue;
                            section = bank->section_for_marker(dest);
                            break;
                        }
                    }
                    announce_target(jump_frame, section, jump_dest, /*is_jump=*/true);
                }
                // `marker_unreachable` (above) gates out the section that sits
                // past the jump — announcing it is the vamp bug.
                if (!jumps_only && marker && marker_frame > abs_frame
                    && marker_frame != jump_frame && !marker_unreachable) {
                    announce_target(marker_frame, bank->section_for_marker(*marker),
                                    marker_frame, /*is_jump=*/false);
                }

                // Loose dynamic cues: a cue that is NOT inside the lead window of
                // the upcoming section/jump downbeat fires as a one-shot, spoken
                // right at its own frame (no count-in). Cues inside a lead window
                // were already chained above; skip them here so they aren't
                // doubled (the chained one keyed off last_chained_cue_frame_).
                const Marker* cue = upcoming_cue(song, abs_frame);
                // A count marker starts early enough for its stress to land on it.
                const VoiceGuideClip* count_clip = cue && cue->kind == MarkerKind::Count
                    ? bank->count_for(cue->variant) : nullptr;
                const Frame cue_start =
                    cue ? cue->frame - (count_clip ? count_clip->beat_offset : 0) : -1;
                const bool cue_reachable =
                    cue && (reachable_horizon < 0 || cue->frame < reachable_horizon);
                const bool cue_due = cue
                    && (abs_frame == cue->frame || (abs_frame == cue_start && cue_reachable));
                // A cue spoken in a jump destination's lead-in must not be repeated
                // when the playhead later passes its real position. Suppress that
                // one occurrence, then forget it so a subsequent loop announces it
                // normally.
                if (cue_due && cue->frame == jump_chained_cue_frame_) {
                    last_cue_frame_ = cue->frame;
                    jump_chained_cue_frame_ = -1;
                } else if (!jumps_only && cue_due
                    && cue->frame != last_cue_frame_
                    && cue->frame != last_chained_cue_frame_) {
                    // Is this cue chained into a nearby downbeat's lead-in? If so,
                    // it has already been (or will be) spoken earlier; don't also
                    // one-shot it. A cue is "chained" when it sits within the lead
                    // window before a section or jump downbeat.
                    auto in_lead_window = [&](Frame downbeat, Frame anchor) {
                        if (downbeat <= abs_frame) return false;
                        const Frame win_start = downbeat - lead_span_for(style_for(anchor), downbeat);
                        return cue->frame >= win_start && cue->frame <= downbeat;
                    };
                    const Frame jump_anchor = jump_target.destination_frame > 0
                        ? jump_target.destination_frame
                        : jump_frame;
                    const bool in_lead =
                        (marker_frame > abs_frame && in_lead_window(marker_frame, marker_frame))
                        || (jump_frame > abs_frame && in_lead_window(jump_frame, jump_anchor));
                    // A count is never chained, it plays on its own beat; but
                    // inside a lead-in that already counts it would be said
                    // twice, so the section's count-in wins there.
                    const bool chained = cue->kind == MarkerKind::Count
                        ? (in_lead && count_in)
                        : in_lead;
                    if (!chained) {
                        // Only count an announcement when there is actually a clip
                        // for this cue in the loaded language (an absent recording
                        // is a silent slot, not a fired announcement).
                        if (const VoiceGuideClip* clip = bank->cue_for_marker(*cue)) {
                            trigger_clip(clip, kClipGain, sample_rate, bank,
                                         static_cast<int>(abs_frame - cue_start));
                            announcements_fired_.fetch_add(1, std::memory_order_relaxed);
                        }
                        last_cue_frame_ = cue->frame;
                    }
                }
            }
        }

        // Mix all active voices into the output pair, applying any choke fade.
        for (auto& v : voices_) {
            if (!v.active()) continue;
            float fade_gain = 1.0f;
            if (v.fade_remaining >= 0) {
                fade_gain = v.fade_total > 0
                    ? static_cast<float>(v.fade_remaining) / static_cast<float>(v.fade_total)
                    : 0.0f;
                if (--v.fade_remaining < 0) {
                    // Fade complete: stop this voice and release its bank pin.
                    v.samples = nullptr;
                    v.index = 0;
                    v.total = 0;
                    v.bank.reset();
                    continue;
                }
            }
            const float sample =
                v.samples[v.index] * v.gain * fade_gain * current_output_gain_;
            output_channels[left][f] += sample;
            if (right != left)
                output_channels[right][f] += sample;
            ++v.index;
            // Natural completion: release the bank pin promptly so a swapped-out
            // bank is freed once its last voice finishes (not held until the
            // slot is reused).
            if (v.index >= v.total) {
                v.samples = nullptr;
                v.bank.reset();
            }
        }
    }
}

VoiceGuideDiagnostics VoiceGuideRenderer::diagnostics() const {
    VoiceGuideDiagnostics d;
    d.enabled = enabled_.load(std::memory_order_acquire);
    d.volume = volume_.load(std::memory_order_acquire);
    d.route_resolved = array_text(route_resolved_);
    d.lead_bars = lead_bars_.load(std::memory_order_acquire);
    d.next_marker_frame = next_marker_frame_.load(std::memory_order_acquire);
    d.next_marker_kind = array_text(next_marker_kind_);
    d.announcements_fired = announcements_fired_.load(std::memory_order_acquire);
    d.counts_fired = counts_fired_.load(std::memory_order_acquire);
    d.muted_reason = array_text(muted_reason_);
    d.current_gain = current_output_gain_;
    d.bank_loaded = bank_present_.load(std::memory_order_acquire);
    return d;
}

} // namespace lt
