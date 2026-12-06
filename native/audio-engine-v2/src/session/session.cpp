#include <lt_engine/session/session.h>
#include <nlohmann/json.hpp>
#include <set>
#include <sstream>

namespace lt {

using json = nlohmann::json;

MarkerKind marker_kind_from_string(const std::string& token) noexcept {
    if (token == "intro") return MarkerKind::Intro;
    if (token == "verse") return MarkerKind::Verse;
    if (token == "pre_chorus") return MarkerKind::PreChorus;
    if (token == "chorus") return MarkerKind::Chorus;
    if (token == "post_chorus") return MarkerKind::PostChorus;
    if (token == "bridge") return MarkerKind::Bridge;
    if (token == "breakdown") return MarkerKind::Breakdown;
    if (token == "drop") return MarkerKind::Drop;
    if (token == "solo") return MarkerKind::Solo;
    if (token == "outro") return MarkerKind::Outro;
    if (token == "acapella") return MarkerKind::Acapella;
    if (token == "instrumental") return MarkerKind::Instrumental;
    if (token == "interlude") return MarkerKind::Interlude;
    if (token == "refrain") return MarkerKind::Refrain;
    if (token == "tag") return MarkerKind::Tag;
    if (token == "vamp") return MarkerKind::Vamp;
    if (token == "ending") return MarkerKind::Ending;
    if (token == "exhortation") return MarkerKind::Exhortation;
    if (token == "rap") return MarkerKind::Rap;
    if (token == "turnaround") return MarkerKind::Turnaround;
    if (token == "ad_lib") return MarkerKind::AdLib;
    if (token == "all_in") return MarkerKind::AllIn;
    if (token == "bass") return MarkerKind::Bass;
    if (token == "big_ending") return MarkerKind::BigEnding;
    if (token == "break") return MarkerKind::Break;
    if (token == "build") return MarkerKind::Build;
    if (token == "drums_in") return MarkerKind::DrumsIn;
    if (token == "drums") return MarkerKind::Drums;
    if (token == "guitar") return MarkerKind::Guitar;
    if (token == "hits") return MarkerKind::Hits;
    if (token == "hold") return MarkerKind::Hold;
    if (token == "key_change_down") return MarkerKind::KeyChangeDown;
    if (token == "key_change_up") return MarkerKind::KeyChangeUp;
    if (token == "keys") return MarkerKind::Keys;
    if (token == "last_time") return MarkerKind::LastTime;
    if (token == "slowly_build") return MarkerKind::SlowlyBuild;
    if (token == "softly") return MarkerKind::Softly;
    if (token == "swell") return MarkerKind::Swell;
    if (token == "worship_freely") return MarkerKind::WorshipFreely;
    if (token == "ease_down") return MarkerKind::EaseDown;
    if (token == "get_ready") return MarkerKind::GetReady;
    if (token == "next_song") return MarkerKind::NextSong;
    if (token == "drum_solo") return MarkerKind::DrumSolo;
    if (token == "bass_solo") return MarkerKind::BassSolo;
    if (token == "guitar_solo") return MarkerKind::GuitarSolo;
    if (token == "tempo_up") return MarkerKind::TempoUp;
    if (token == "tempo_down") return MarkerKind::TempoDown;
    if (token == "count") return MarkerKind::Count;
    if (token == "count_it") return MarkerKind::CountIt;
    if (token == "silence") return MarkerKind::Silence;
    if (token == "loud") return MarkerKind::Loud;
    if (token == "here_we_go") return MarkerKind::HereWeGo;
    if (token == "horns") return MarkerKind::Horns;
    if (token == "custom_cue") return MarkerKind::CustomCue;
    return MarkerKind::Custom;
}

bool marker_kind_is_cue(MarkerKind kind) noexcept {
    // The original cue block is contiguous, but the kinds appended after it are
    // a mix: EaseDown and GetReady are cues while NextSong (right behind them)
    // is a section, so the tail cannot be folded into the range check.
    if (static_cast<int>(kind) >= static_cast<int>(MarkerKind::AdLib)
        && static_cast<int>(kind) <= static_cast<int>(MarkerKind::WorshipFreely))
        return true;
    return kind == MarkerKind::EaseDown || kind == MarkerKind::GetReady
        || kind == MarkerKind::TempoUp || kind == MarkerKind::TempoDown
        || kind == MarkerKind::Count
        || (static_cast<int>(kind) >= static_cast<int>(MarkerKind::CountIt)
            && static_cast<int>(kind) <= static_cast<int>(MarkerKind::CustomCue));
}

MarkerCategoryOverride marker_category_override_from_string(const std::string& token) noexcept {
    if (token == "section") return MarkerCategoryOverride::Section;
    if (token == "cue")     return MarkerCategoryOverride::Cue;
    // Empty (older callers) or unrecognised: let the kind decide, which is the
    // behaviour that predates draggable lanes.
    return MarkerCategoryOverride::Inherit;
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------
Result<void> validate_session(const Session& session) {
    if (session.id.empty())
        return Result<void>::err("Session id is empty");
    if (session.sample_rate <= 0)
        return Result<void>::err("Session sample_rate must be > 0");

    // Build source id set for clip validation.
    std::set<Id> source_ids;
    for (const auto& src : session.sources) {
        if (src.id.empty())
            return Result<void>::err("Source has empty id");
        if (!source_ids.insert(src.id).second)
            return Result<void>::err("Duplicate source id: " + src.id);
    }

    std::set<Id> all_ids;

    for (const auto& song : session.songs) {
        if (song.id.empty())
            return Result<void>::err("Song has empty id");
        if (!all_ids.insert(song.id).second)
            return Result<void>::err("Duplicate id: " + song.id);
        if (song.end_frame <= song.start_frame)
            return Result<void>::err("Song '" + song.id + "': end_frame <= start_frame");
        if (song.transpose_semitones < -12 || song.transpose_semitones > 12)
            return Result<void>::err("Song '" + song.id + "': transpose out of [-12, 12]");

        for (const auto& track : song.tracks) {
            if (track.id.empty())
                return Result<void>::err("Track has empty id in song " + song.id);
            if (!all_ids.insert(track.id).second)
                return Result<void>::err("Duplicate id: " + track.id);

            for (const auto& clip : track.clips) {
                if (clip.id.empty())
                    return Result<void>::err("Clip has empty id in track " + track.id);
                if (!all_ids.insert(clip.id).second)
                    return Result<void>::err("Duplicate id: " + clip.id);
                if (!source_ids.count(clip.source_id))
                    return Result<void>::err("Clip '" + clip.id + "' references unknown source: " + clip.source_id);
                if (clip.length_frames <= 0)
                    return Result<void>::err("Clip '" + clip.id + "': length_frames must be > 0");
            }
        }

        for (const auto& marker : song.markers) {
            if (marker.id.empty())
                return Result<void>::err("Marker has empty id in song " + song.id);
            if (!all_ids.insert(marker.id).second)
                return Result<void>::err("Duplicate id: " + marker.id);
            // Only a negative position is invalid. A marker PAST the song end is
            // deliberate and must not make the session unloadable: a "Next Song"
            // marker announces the transition between songs, so it belongs after
            // the last region — and the song's end_frame is derived from clips
            // and regions only, so such a marker always falls outside it.
            // Rejecting it took the whole session down ("Marker '...' is outside
            // its song" on play). A marker is just a named position: it decodes
            // nothing and reserves nothing, so it can never corrupt playback.
            // The Rust model has allowed this since c93d828; renderers clamp or
            // ignore out-of-range markers on their own.
            if (marker.frame < 0)
                return Result<void>::err("Marker '" + marker.id + "' has a negative position");
        }

        for (const auto& region : song.regions) {
            if (region.id.empty())
                return Result<void>::err("Region has empty id in song " + song.id);
            if (!all_ids.insert(region.id).second)
                return Result<void>::err("Duplicate id: " + region.id);
            if (region.start_frame < song.start_frame || region.end_frame > song.end_frame)
                return Result<void>::err("Region '" + region.id + "' is outside its song");
            if (region.end_frame <= region.start_frame)
                return Result<void>::err("Region '" + region.id + "': end_frame <= start_frame");
            if (region.transpose_semitones < -12 || region.transpose_semitones > 12)
                return Result<void>::err("Region '" + region.id + "': transpose out of [-12, 12]");
        }
    }
    return Result<void>::ok();
}

// ---------------------------------------------------------------------------
// JSON helpers
// ---------------------------------------------------------------------------
static std::string decode_status_str(DecodeStatus s) {
    switch (s) {
        case DecodeStatus::Unknown:  return "Unknown";
        case DecodeStatus::Queued:   return "Queued";
        case DecodeStatus::Running:  return "Running";
        case DecodeStatus::Ready:    return "Ready";
        case DecodeStatus::Failed:   return "Failed";
    }
    return "Unknown";
}

static std::string cache_status_str(CacheStatus s) {
    switch (s) {
        case CacheStatus::Uncached: return "Uncached";
        case CacheStatus::Partial:  return "Partial";
        case CacheStatus::Complete: return "Complete";
    }
    return "Uncached";
}

static std::string transpose_behavior_str(TransposeBehavior b) {
    return b == TransposeBehavior::NeverTranspose
        ? "NeverTranspose" : "FollowsSongOrRegion";
}

static std::string track_role_str(TrackRole r) {
    switch (r) {
        case TrackRole::Normal:  return "Normal";
        case TrackRole::Click:   return "Click";
        case TrackRole::Guide:   return "Guide";
        case TrackRole::Cue:     return "Cue";
        case TrackRole::Backing: return "Backing";
        case TrackRole::Other:   return "Other";
    }
    return "Other";
}

std::string session_to_json(const Session& session) {
    json j;
    j["id"]          = session.id;
    j["name"]        = session.name;
    j["sample_rate"] = session.sample_rate;

    json sources = json::array();
    for (const auto& s : session.sources) {
        sources.push_back({
            {"id",                  s.id},
            {"file_path",           s.file_path},
            {"original_sample_rate",s.original_sample_rate},
            {"channel_count",       s.channel_count},
            {"duration_frames",     s.duration_frames},
            {"decode_status",       decode_status_str(s.decode_status)},
            {"cache_status",        cache_status_str(s.cache_status)},
        });
    }
    j["sources"] = sources;

    json songs = json::array();
    for (const auto& song : session.songs) {
        json jsong;
        jsong["id"]                  = song.id;
        jsong["name"]                = song.name;
        jsong["start_frame"]         = song.start_frame;
        jsong["end_frame"]           = song.end_frame;
        jsong["transpose_semitones"] = song.transpose_semitones;

        json tracks = json::array();
        for (const auto& track : song.tracks) {
            json jtrack;
            jtrack["id"]                  = track.id;
            jtrack["name"]                = track.name;
            jtrack["gain"]                = track.gain;
            jtrack["pan"]                 = track.pan;
            jtrack["audio_to"]            = track.audio_to;
            jtrack["mute"]                = track.mute;
            jtrack["solo"]                = track.solo;
            jtrack["channel_mode"]        = track_channel_mode_str(track.channel_mode);
            jtrack["mono_downmix"]        = track.channel_mode == TrackChannelMode::Mono;
            jtrack["transpose_behavior"]  = transpose_behavior_str(track.transpose_behavior);
            jtrack["role"]                = track_role_str(track.role);

            json clips = json::array();
            for (const auto& clip : track.clips) {
                clips.push_back({
                    {"id",                   clip.id},
                    {"source_id",            clip.source_id},
                    {"timeline_start_frame", clip.timeline_start_frame},
                    {"source_start_frame",   clip.source_start_frame},
                    {"length_frames",        clip.length_frames},
                    {"gain",                 clip.gain},
                    {"fade_in_frames",       clip.fade_in_frames},
                    {"fade_out_frames",      clip.fade_out_frames},
                    {"fade_in_curve_x",      clip.fade_in_curve_x},
                    {"fade_in_curve_y",      clip.fade_in_curve_y},
                    {"fade_out_curve_x",     clip.fade_out_curve_x},
                    {"fade_out_curve_y",     clip.fade_out_curve_y},
                    {"prerendered",          clip.prerendered},
                });
            }
            jtrack["clips"] = clips;
            tracks.push_back(jtrack);
        }
        jsong["tracks"] = tracks;

        json markers = json::array();
        for (const auto& m : song.markers)
            markers.push_back({{"id", m.id}, {"name", m.name}, {"frame", m.frame}});
        jsong["markers"] = markers;

        json regions = json::array();
        for (const auto& r : song.regions)
            regions.push_back({
                {"id",                  r.id},
                {"name",                r.name},
                {"start_frame",         r.start_frame},
                {"end_frame",           r.end_frame},
                {"transpose_semitones", r.transpose_semitones},
            });
        jsong["regions"] = regions;
        songs.push_back(jsong);
    }
    j["songs"] = songs;
    return j.dump(2);
}

Result<Session> session_from_json(const std::string& raw) {
    try {
        json j = json::parse(raw);
        Session session;
        session.id          = j.at("id").get<std::string>();
        session.name        = j.value("name", "");
        session.sample_rate = j.value("sample_rate", 48000);
        // Full deserialization omitted for brevity — sources and songs follow
        // the same pattern as serialization above.
        return Result<Session>::ok(std::move(session));
    } catch (const std::exception& ex) {
        return Result<Session>::err(ex.what());
    }
}

} // namespace lt
