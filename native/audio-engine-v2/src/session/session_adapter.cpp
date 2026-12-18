#include <lt_engine/session/session_adapter.h>
#include <nlohmann/json.hpp>

#include "session/track_eq_json.h"

#include <algorithm>
#include <cmath>
#include <stdexcept>
#include <unordered_set>

namespace lt {

using json = nlohmann::json;

static TransposeBehavior parse_transpose_behavior(const std::string& s) {
    if (s == "NeverTranspose" || s == "never_transpose") return TransposeBehavior::NeverTranspose;
    return TransposeBehavior::FollowsSongOrRegion;
}

TrackRole parse_track_role(const std::string& s) {
    if (s == "Click" || s == "click")     return TrackRole::Click;
    if (s == "Guide" || s == "guide")     return TrackRole::Guide;
    if (s == "Cue" || s == "cue")         return TrackRole::Cue;
    if (s == "Backing" || s == "backing") return TrackRole::Backing;
    if (s == "Other" || s == "other")     return TrackRole::Other;
    return TrackRole::Normal;
}

static std::pair<int, int> parse_time_signature(const std::string& signature) {
    auto slash = signature.find('/');
    if (slash == std::string::npos) return {4, 4};
    try {
        int beats = std::stoi(signature.substr(0, slash));
        int unit = std::stoi(signature.substr(slash + 1));
        if (beats > 0 && unit > 0) return {beats, unit};
    } catch (...) {
    }
    return {4, 4};
}

static Frame seconds_to_frames(double seconds, int sample_rate) {
    return static_cast<Frame>(std::llround(seconds * static_cast<double>(sample_rate)));
}

template <typename T>
static T value_any(const json& j, const char* snake, const char* camel, T fallback) {
    if (j.contains(snake) && !j[snake].is_null()) return j[snake].get<T>();
    if (j.contains(camel) && !j[camel].is_null()) return j[camel].get<T>();
    return fallback;
}

// A fade curve control point, {"x":..,"y":..}; absent or null = straight.
// A plain number is the older single bend (-1..1): read it as the point on
// the matching diagonal, like the Rust model does, so that format can never
// stop a session from loading. Anything else is ignored (straight fade).
static void read_fade_curve(const json& j, const char* snake, const char* camel,
                            float& x, float& y) {
    const json* curve = nullptr;
    if (j.contains(snake) && !j[snake].is_null()) curve = &j[snake];
    else if (j.contains(camel) && !j[camel].is_null()) curve = &j[camel];
    if (!curve) return;
    if (curve->is_object()) {
        const auto coord = [&](const char* key) {
            const auto it = curve->find(key);
            return it != curve->end() && it->is_number() ? it->get<float>() : 0.5f;
        };
        x = coord("x");
        y = coord("y");
    } else if (curve->is_number()) {
        const float bend = std::clamp(curve->get<float>(), -1.0f, 1.0f);
        x = 0.5f - bend / 2.0f;
        y = 0.5f + bend / 2.0f;
    }
}

static const json* array_any(const json& j, const char* snake, const char* camel) {
    if (j.contains(snake) && j[snake].is_array()) return &j[snake];
    if (j.contains(camel) && j[camel].is_array()) return &j[camel];
    return nullptr;
}

static void ensure_source(Session& session, const Id& id, const std::string& file_path) {
    if (id.empty() || file_path.empty()) return;
    for (const auto& source : session.sources) {
        if (source.id == id) return;
    }

    Source src;
    src.id = id;
    src.file_path = file_path;
    src.decode_status = DecodeStatus::Unknown;
    src.cache_status = CacheStatus::Uncached;
    session.sources.push_back(std::move(src));
}

static std::vector<json> collect_song_json(const json& root) {
    if (root.contains("songs") && root["songs"].is_array()) {
        return root["songs"].get<std::vector<json>>();
    }
    if (root.contains("tracks") || root.contains("clips") || root.contains("sectionMarkers")) {
        return { root };
    }
    return {};
}

// SongRegion.voiceGuideCountStyle token -> VoiceGuideCountStyle value
// (render/voice_guide_renderer.h). Unknown or empty = -1, follow the global.
static int voice_guide_count_style_token(const std::string& token) {
    if (token == "full") return 0;
    if (token == "halfThenFull" || token == "half_then_full") return 1;
    if (token == "halfTime" || token == "half_time") return 2;
    return -1;
}

Result<Session> session_from_project_json(const std::string& project_json,
                                           int engine_sample_rate) {
    try {
        json root = json::parse(project_json);

        Session session;
        session.id = root.value("id", "session");
        session.name = root.value("name", root.value("title", "Untitled"));
        session.sample_rate = engine_sample_rate;

        if (root.contains("library") && root["library"].contains("assets")) {
            for (const auto& asset : root["library"]["assets"]) {
                Source src;
                src.id = asset.value("id", "");
                src.file_path = value_any<std::string>(asset, "file_path", "filePath", "");
                if (src.id.empty()) src.id = src.file_path;
                src.original_sample_rate = value_any<int>(asset, "original_sample_rate", "originalSampleRate", 0);
                src.channel_count = asset.value("channels", asset.value("channelCount", 2));
                src.duration_frames = value_any<Frame>(asset, "duration_frames", "durationFrames", 0LL);
                src.decode_status = DecodeStatus::Unknown;
                src.cache_status = CacheStatus::Uncached;
                if (!src.id.empty()) session.sources.push_back(std::move(src));
            }
        }

        for (const auto& jsong : collect_song_json(root)) {
            Song song;
            song.id = jsong.value("id", "");
            song.name = jsong.value("name", jsong.value("title", ""));
            song.start_frame = value_any<Frame>(jsong, "start_frame", "startFrame", 0LL);
            song.end_frame = value_any<Frame>(jsong, "end_frame", "endFrame", 0LL);
            if (song.end_frame <= song.start_frame) {
                song.end_frame = seconds_to_frames(
                    value_any<double>(jsong, "duration_seconds", "durationSeconds", 0.0),
                    engine_sample_rate);
            }
            song.bpm = value_any<double>(jsong, "bpm", "bpm", 120.0);
            auto [beats_per_bar, beat_unit] = parse_time_signature(
                value_any<std::string>(jsong, "time_signature", "timeSignature", "4/4"));
            song.beats_per_bar = beats_per_bar;
            song.beat_unit = beat_unit;
            song.transpose_semitones = value_any<Semitones>(jsong, "transpose_semitones", "transposeSemitones", 0);

            std::vector<json> top_level_clips;
            if (auto* clips = array_any(jsong, "clips", "clips")) {
                top_level_clips = clips->get<std::vector<json>>();
            }

            if (auto* tracks = array_any(jsong, "tracks", "tracks")) {
                for (const auto& jtrack : *tracks) {
                    Track track;
                    track.id = jtrack.value("id", "");
                    track.name = jtrack.value("name", "");
                    track.gain = static_cast<Gain>(jtrack.value("gain", jtrack.value("volume", 1.0)));
                    track.pan = static_cast<float>(jtrack.value("pan", 0.0));
                    track.audio_to = jtrack.value("audioTo", jtrack.value("audio_to", std::string("master")));
                    // Espejo de commands.cpp: channelMode manda; si falta, el
                    // viejo monoDownmix=true es Mono (sesiones anteriores).
                    {
                        const bool legacy_mono =
                            jtrack.value("monoDownmix", jtrack.value("mono_downmix", false));
                        track.channel_mode = parse_track_channel_mode(
                            jtrack.value("channelMode", jtrack.value("channel_mode", std::string{})),
                            legacy_mono ? TrackChannelMode::Mono : TrackChannelMode::Stereo);
                    }
                    track.mute = jtrack.value("mute", jtrack.value("muted", false));
                    track.solo = jtrack.value("solo", false);
                    track.role = parse_track_role(jtrack.value("role", "Normal"));
                    if (jtrack.contains("transposeEnabled")) {
                        track.transpose_behavior = jtrack["transposeEnabled"].get<bool>()
                            ? TransposeBehavior::FollowsSongOrRegion
                            : TransposeBehavior::NeverTranspose;
                    } else {
                        track.transpose_behavior = parse_transpose_behavior(
                            value_any<std::string>(jtrack, "transpose_behavior", "transposeBehavior", "FollowsSongOrRegion"));
                    }

                    // Folder/group hierarchy
                    {
                        std::string kind_str = value_any<std::string>(jtrack, "kind", "kind", "audio");
                        std::transform(kind_str.begin(), kind_str.end(), kind_str.begin(),
                            [](unsigned char c){ return static_cast<char>(std::tolower(c)); });
                        track.kind = (kind_str == "folder") ? TrackKind::Folder : TrackKind::Audio;
                        // EQ en pistas de audio de verdad (D3) y en carpetas
                        // (plan track-eq-2, E9): una MIDI o de vídeo también
                        // llega aquí como Audio y no lo lleva.
                        if (kind_str == "audio" || kind_str == "folder") {
                            if (auto eq_it = jtrack.find("eq"); eq_it != jtrack.end())
                                track.eq = parse_track_eq_json(*eq_it);
                        }
                    }
                    track.parent_track_id = value_any<std::string>(jtrack, "parent_track_id", "parentTrackId", "");

                    auto add_clip = [&](const json& jclip) {
                        Clip clip;
                        clip.id = jclip.value("id", "");
                        clip.source_id = value_any<std::string>(jclip, "source_id", "sourceId", "");
                        std::string file_path = value_any<std::string>(jclip, "file_path", "filePath", "");
                        if (clip.source_id.empty()) clip.source_id = file_path;

                        clip.timeline_start_frame = value_any<Frame>(jclip, "timeline_start_frame", "timelineStartFrame", 0LL);
                        clip.source_start_frame = value_any<Frame>(jclip, "source_start_frame", "sourceStartFrame", 0LL);
                        clip.length_frames = value_any<Frame>(jclip, "length_frames", "lengthFrames", 0LL);
                        if (clip.timeline_start_frame == 0) {
                            clip.timeline_start_frame = seconds_to_frames(
                                value_any<double>(jclip, "timeline_start_seconds", "timelineStartSeconds", 0.0),
                                engine_sample_rate);
                        }
                        if (clip.source_start_frame == 0) {
                            clip.source_start_frame = seconds_to_frames(
                                value_any<double>(jclip, "source_start_seconds", "sourceStartSeconds", 0.0),
                                engine_sample_rate);
                        }
                        if (clip.length_frames == 0) {
                            clip.length_frames = seconds_to_frames(
                                value_any<double>(jclip, "duration_seconds", "durationSeconds", 0.0),
                                engine_sample_rate);
                        }

                        clip.gain = jclip.value("gain", 1.0f);
                        clip.fade_in_frames = value_any<Frame>(jclip, "fade_in_frames", "fadeInFrames", 0LL);
                        clip.fade_out_frames = value_any<Frame>(jclip, "fade_out_frames", "fadeOutFrames", 0LL);
                        if (clip.fade_in_frames == 0) {
                            clip.fade_in_frames = seconds_to_frames(
                                value_any<double>(jclip, "fade_in_seconds", "fadeInSeconds", 0.0),
                                engine_sample_rate);
                        }
                        if (clip.fade_out_frames == 0) {
                            clip.fade_out_frames = seconds_to_frames(
                                value_any<double>(jclip, "fade_out_seconds", "fadeOutSeconds", 0.0),
                                engine_sample_rate);
                        }
                        read_fade_curve(jclip, "fade_in_curve", "fadeInCurve", clip.fade_in_curve_x, clip.fade_in_curve_y);
                        read_fade_curve(jclip, "fade_out_curve", "fadeOutCurve", clip.fade_out_curve_x, clip.fade_out_curve_y);
                        clip.semitones = value_any<Semitones>(jclip, "semitones", "transposeSemitones", 0);
                        clip.prerendered = value_any<bool>(jclip, "prerendered", "prerendered", false);
                        clip.owner_region_id = value_any<std::string>(jclip, "owner_region_id", "ownerRegionId", std::string{});

                        if (!clip.id.empty() && !clip.source_id.empty()) {
                            ensure_source(session, clip.source_id, file_path.empty() ? clip.source_id : file_path);
                            track.clips.push_back(std::move(clip));
                        }
                    };

                    if (auto* nested = array_any(jtrack, "clips", "clips")) {
                        for (const auto& jclip : *nested) add_clip(jclip);
                    }
                    for (const auto& jclip : top_level_clips) {
                        if (value_any<std::string>(jclip, "track_id", "trackId", "") == track.id) {
                            add_clip(jclip);
                        }
                    }

                    song.tracks.push_back(std::move(track));
                }
            }

            if (auto* markers = array_any(jsong, "markers", "sectionMarkers")) {
                for (const auto& jm : *markers) {
                    Marker marker;
                    marker.id = jm.value("id", "");
                    marker.name = jm.value("name", "");
                    marker.kind = marker_kind_from_string(jm.value("kind", ""));
                    marker.variant = jm.value("variant", 0);
                    marker.custom_cue = value_any<std::string>(jm, "custom_cue", "cueName", std::string{});
                    marker.owner_region_id = value_any<std::string>(
                        jm, "owner_region_id", "ownerRegionId", std::string{});
                    // Lane the user dragged the marker into. This path loads a
                    // whole session (LoadSession), so the JSON is the session
                    // document's camelCase — not the snake_case the realtime
                    // commands use. Missing it here meant a dragged marker came
                    // back as its kind's category every time the session was
                    // opened, however well it had been saved.
                    marker.category_override = marker_category_override_from_string(
                        value_any<std::string>(jm, "category_override", "categoryOverride",
                                               std::string{}));
                    // Lane the user dragged the marker into. This path loads a
                    // whole session (LoadSession), so the JSON is the session
                    // document's camelCase — not the snake_case the realtime
                    // commands use. Missing it here meant a dragged marker came
                    // back as its kind's category every time the session was
                    // opened, however well it had been saved.

                    marker.frame = value_any<Frame>(jm, "frame", "frame", 0LL);
                    if (marker.frame == 0) {
                        marker.frame = seconds_to_frames(
                            value_any<double>(jm, "start_seconds", "startSeconds", 0.0),
                            engine_sample_rate);
                    }
                    song.markers.push_back(std::move(marker));
                }
            }

            if (auto* tempo_markers = array_any(jsong, "tempo_markers", "tempoMarkers")) {
                for (const auto& jt : *tempo_markers) {
                    TempoMarker marker;
                    marker.id = jt.value("id", "");
                    marker.frame = value_any<Frame>(jt, "frame", "frame", 0LL);
                    if (marker.frame == 0) {
                        marker.frame = seconds_to_frames(
                            value_any<double>(jt, "start_seconds", "startSeconds", 0.0),
                            engine_sample_rate);
                    }
                    marker.bpm = value_any<double>(jt, "bpm", "bpm", song.bpm);
                    marker.ramp = jt.value("ramp", false);
                    if (marker.bpm > 0.0)
                        song.tempo_markers.push_back(std::move(marker));
                }
                std::sort(song.tempo_markers.begin(), song.tempo_markers.end(),
                          [](const TempoMarker& a, const TempoMarker& b) {
                              return a.frame < b.frame;
                          });
            }

            if (auto* ts_markers = array_any(jsong, "time_signature_markers", "timeSignatureMarkers")) {
                for (const auto& jt : *ts_markers) {
                    TimeSignatureMarker marker;
                    marker.id = jt.value("id", "");
                    marker.frame = value_any<Frame>(jt, "frame", "frame", 0LL);
                    if (marker.frame == 0) {
                        marker.frame = seconds_to_frames(
                            value_any<double>(jt, "start_seconds", "startSeconds", 0.0),
                            engine_sample_rate);
                    }
                    auto [beats, unit] = parse_time_signature(
                        value_any<std::string>(jt, "signature", "signature", "4/4"));
                    marker.beats_per_bar = beats;
                    marker.beat_unit = unit;
                    song.time_signature_markers.push_back(std::move(marker));
                }
                std::sort(song.time_signature_markers.begin(), song.time_signature_markers.end(),
                          [](const TimeSignatureMarker& a, const TimeSignatureMarker& b) {
                              return a.frame < b.frame;
                          });
            }

            // Medley de cada región (SongRegion.medley), para decidir abajo
            // cuáles siguen de corrido en la siguiente.
            std::vector<std::pair<Frame, std::string>> medleys;
            if (auto* regions = array_any(jsong, "regions", "regions")) {
                for (const auto& jr : *regions) {
                    Region region;
                    region.id = jr.value("id", "");
                    region.name = jr.value("name", "");
                    region.start_frame = value_any<Frame>(jr, "start_frame", "startFrame", 0LL);
                    region.end_frame = value_any<Frame>(jr, "end_frame", "endFrame", 0LL);
                    if (region.start_frame == 0) {
                        region.start_frame = seconds_to_frames(
                            value_any<double>(jr, "start_seconds", "startSeconds", 0.0),
                            engine_sample_rate);
                    }
                    if (region.end_frame == 0) {
                        region.end_frame = seconds_to_frames(
                            value_any<double>(jr, "end_seconds", "endSeconds", 0.0),
                            engine_sample_rate);
                    }
                    // Fallback: derive end_frame from length if still unset.
                    if (region.end_frame == 0) {
                        const Frame length = value_any<Frame>(jr, "length_frames", "lengthFrames", 0LL);
                        if (length > 0) {
                            region.end_frame = region.start_frame + length;
                        } else {
                            const double length_s = value_any<double>(jr, "length_seconds", "lengthSeconds", 0.0);
                            if (length_s > 0.0)
                                region.end_frame = region.start_frame
                                    + seconds_to_frames(length_s, engine_sample_rate);
                        }
                    }
                    // Fallback: derive end_frame from duration if still unset.
                    if (region.end_frame == 0) {
                        const double duration_s = value_any<double>(jr, "duration_seconds", "durationSeconds", 0.0);
                        if (duration_s > 0.0)
                            region.end_frame = region.start_frame
                                + seconds_to_frames(duration_s, engine_sample_rate);
                    }
                    region.transpose_semitones = value_any<Semitones>(jr, "transpose_semitones", "transposeSemitones", 0);
                    // Crossfade con la anterior (SongRegion.crossfadeSeconds, forma
                    // de trabajo): longitud de la ventana que abre esta región.
                    region.crossfade_in_frames = std::max<Frame>(0, seconds_to_frames(
                        value_any<double>(jr, "crossfade_seconds", "crossfadeSeconds", 0.0),
                        engine_sample_rate));
                    // Forma del crossfade (Rust la escribe ya convertida); tolerante.
                    for (const char* key : {"crossfade_curve", "crossfadeCurve"})
                        if (jr.contains(key) && jr[key].is_number())
                            region.crossfade_curve = sanitize_crossfade_curve(jr[key].get<double>());
                    for (const char* key : {"crossfade_crossing", "crossfadeCrossing"})
                        if (jr.contains(key) && jr[key].is_number())
                            region.crossfade_crossing = sanitize_crossfade_crossing(jr[key].get<double>());
                    region.warp_enabled = value_any<bool>(jr, "warp_enabled", "warpEnabled", false);
                    region.warp_source_bpm = value_any<double>(jr, "warp_source_bpm", "warpSourceBpm", 0.0);
                    // Cambios de tono audibles: Rust los añade en segundos de la
                    // línea de tiempo (pitchChangesView).
                    if (auto pc = jr.find("pitchChangesView"); pc != jr.end() && pc->is_array()) {
                        for (const auto& jc : *pc) {
                            PitchChangePoint change;
                            change.frame = seconds_to_frames(jc.value("seconds", 0.0), engine_sample_rate);
                            change.semitones = jc.value("semitones", static_cast<Semitones>(0));
                            region.pitch_changes.push_back(change);
                        }
                        std::sort(region.pitch_changes.begin(), region.pitch_changes.end(),
                                  [](const PitchChangePoint& a, const PitchChangePoint& b) {
                                      return a.frame < b.frame;
                                  });
                    }
                    // Automatización de tempo (session/warp_map.h): Rust la
                    // añade en segundos; aquí pasa a fotogramas del motor.
                    for (const char* key : {"warpSegments", "warp_segments"}) {
                        auto seg_it = jr.find(key);
                        if (seg_it == jr.end() || !seg_it->is_array()) continue;
                        const double sr = static_cast<double>(engine_sample_rate);
                        for (const auto& js : *seg_it) {
                            WarpSegment segment;
                            segment.view_start = js.value("view_start", 0.0) * sr;
                            segment.view_end = js.value("view_end", 0.0) * sr;
                            segment.source_start = js.value("source_start", 0.0) * sr;
                            segment.source_end = js.value("source_end", 0.0) * sr;
                            segment.target = {segment.view_start, segment.view_end,
                                              js.value("target_start_bpm", 120.0),
                                              js.value("target_end_bpm", 120.0)};
                            segment.source = {segment.source_start, segment.source_end,
                                              js.value("source_start_bpm", 120.0),
                                              js.value("source_end_bpm", 120.0)};
                            if (segment.view_end > segment.view_start
                                && segment.source_end > segment.source_start
                                && segment.target.start_bpm > 0.0 && segment.target.end_bpm > 0.0
                                && segment.source.start_bpm > 0.0 && segment.source.end_bpm > 0.0)
                                region.warp_segments.push_back(segment);
                        }
                        break;
                    }
                    // Per-region master fader (nested SongMaster struct). Falls
                    // back to unity if the project predates the field.
                    if (jr.contains("master") && jr.at("master").is_object()) {
                        const auto& master = jr.at("master");
                        region.master_gain = master.value("gain", 1.0f);
                        // EQ de máster (plan track-eq-2): el mismo lector tolerante.
                        if (auto eq_it = master.find("eq"); eq_it != master.end())
                            region.master_eq = parse_track_eq_json(*eq_it);
                        // Song fades live next to the gain (SongMaster). Absent
                        // in projects that predate them: no fade.
                        region.fade_in_frames = seconds_to_frames(
                            std::max(0.0, value_any<double>(master, "fade_in_seconds", "fadeInSeconds", 0.0)),
                            engine_sample_rate);
                        region.fade_out_frames = seconds_to_frames(
                            std::max(0.0, value_any<double>(master, "fade_out_seconds", "fadeOutSeconds", 0.0)),
                            engine_sample_rate);
                    }
                    // Per-song voice-guide count style (SongRegion.voiceGuideCountStyle,
                    // a camelCase token). Absent = follow the global setting.
                    region.voice_guide_count_style = voice_guide_count_style_token(
                        value_any<std::string>(jr, "voice_guide_count_style",
                                               "voiceGuideCountStyle", std::string{}));
                    // Only add the region if end_frame > start_frame (otherwise it is malformed
                    // and would never match in resolve_region_transpose).
                    if (region.end_frame > region.start_frame) {
                        medleys.emplace_back(region.start_frame,
                                             value_any<std::string>(jr, "medley", "medley",
                                                                    std::string{}));
                        song.regions.push_back(std::move(region));
                    }
                }
            }
            // Una canción sigue de corrido en la siguiente (por inicio) si las
            // dos son del mismo medley.
            for (auto& region : song.regions) {
                const std::string* own = nullptr;
                for (const auto& [start, name] : medleys)
                    if (start == region.start_frame) own = &name;
                if (!own || own->empty()) continue;
                const std::string* next = nullptr;
                Frame next_start = 0;
                for (const auto& [start, name] : medleys) {
                    if (start > region.start_frame && (!next || start < next_start)) {
                        next = &name;
                        next_start = start;
                    }
                }
                region.flows_into_next = next && *next == *own;
            }

            session.songs.push_back(std::move(song));
        }

        auto validation = validate_session(session);
        if (validation.is_err()) {
            return Result<Session>::err("Session validation failed: " + validation.error());
        }

        return Result<Session>::ok(std::move(session));
    } catch (const std::exception& ex) {
        return Result<Session>::err(std::string("session_from_project_json: ") + ex.what());
    }
}

} // namespace lt
