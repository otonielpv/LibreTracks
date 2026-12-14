#include <lt_engine/render/pitch_resolution.h>
#include <algorithm>
#include <cmath>

namespace lt {

namespace {

// Effective BPM at a frame: latest tempo marker at-or-before frame, else
// song.bpm. Matches the Rust-side `effective_bpm_at` semantics so the warp
// ratio is consistent across the FFI boundary.
double effective_bpm_at_frame(const Song& song, Frame frame) noexcept {
    double bpm = song.bpm;
    Frame best = std::numeric_limits<Frame>::min();
    for (const auto& marker : song.tempo_markers) {
        if (marker.frame <= frame && marker.frame > best) {
            best = marker.frame;
            bpm = marker.bpm;
        }
    }
    return bpm;
}

// Transposición de `region` (o la de la canción si no hay región) en `frame`.
Semitones transpose_in_region(const Song& song, const Region* region,
                              Frame timeline_frame) noexcept {
    if (!region) return song.transpose_semitones;
    // Cambios de tono audibles: el último en o antes de este instante.
    Semitones semitones = region->transpose_semitones;
    for (const auto& change : region->pitch_changes) {
        if (change.frame > timeline_frame) break;
        semitones = change.semitones;
    }
    return semitones;
}

double warp_ratio_in_region(const Song& song, const Region* region,
                            Frame timeline_frame) noexcept {
    if (!region) return 1.0;
    if (!region->warp_enabled) return 1.0;
    const double source = region->warp_source_bpm;
    if (!(source > 0.0) || !std::isfinite(source)) return 1.0;
    // Automatización de tempo: el ritmo de ESTE instante.
    if (!region->warp_segments.empty()) {
        const double ratio = warp_map_ratio_at_view(
            region->warp_segments, static_cast<double>(timeline_frame));
        if (ratio > 0.0) return ratio;
    }
    const double target = effective_bpm_at_frame(song, region->start_frame);
    if (!(target > 0.0) || !std::isfinite(target)) return 1.0;
    return target / source;
}

double stable_ratio_of(const Region* region, double ratio) noexcept {
    if (!region) return ratio;
    const double at_start = warp_map_ratio_at_view(
        region->warp_segments, region->warp_segments.front().view_start);
    return at_start > 0.0 ? at_start : ratio;
}

const Region* warp_map_region_of(const Region* region) noexcept {
    if (!region || !region->warp_enabled || region->warp_segments.empty()) return nullptr;
    if (!(region->warp_source_bpm > 0.0) || !std::isfinite(region->warp_source_bpm)) return nullptr;
    return region;
}

} // namespace

const Region* region_at_frame(const Song& song, Frame frame) noexcept {
    for (const auto& r : song.regions) {
        if (frame >= r.start_frame && frame < r.end_frame)
            return &r;
    }
    return nullptr;
}

int regions_at_frame(const Song& song, Frame frame, const Region* out[2]) noexcept {
    int count = 0;
    for (const auto& r : song.regions) {
        if (frame < r.start_frame || frame >= r.end_frame) continue;
        if (count < 2) out[count] = &r;
        ++count;
    }
    count = std::min(count, 2);
    // Saliente primero, entrante después (la que empieza antes es la saliente).
    if (count == 2 && out[1]->start_frame < out[0]->start_frame)
        std::swap(out[0], out[1]);
    return count;
}

const Region* region_of_clip(const Song& song, const Clip& clip, Frame frame) noexcept {
    if (!clip.owner_region_id.empty()) {
        for (const auto& r : song.regions)
            if (r.id == clip.owner_region_id) return &r;
    }
    return region_at_frame(song, frame);
}

Semitones clamp_supported_semitones(Semitones semitones) noexcept {
    return std::max(kMinSupportedPitchSemitones,
                    std::min(kMaxSupportedPitchSemitones, semitones));
}

Semitones resolve_region_transpose(const Song& song, Frame timeline_frame) noexcept {
    return transpose_in_region(song, region_at_frame(song, timeline_frame), timeline_frame);
}

Semitones resolve_region_transpose(const Song& song, const Clip& clip,
                                   Frame timeline_frame) noexcept {
    return transpose_in_region(song, region_of_clip(song, clip, timeline_frame),
                               timeline_frame);
}

Semitones resolve_effective_semitones(const Track& track,
                                      const Clip& clip,
                                      const Song& song,
                                      Frame timeline_frame) noexcept {
    const Semitones full = clamp_supported_semitones(
        resolve_region_transpose(song, clip, timeline_frame) + clip.semitones);
    // NeverTranspose suppresses pitch whenever the region is in warp mode,
    // even if the current BPM makes the ratio exactly 1.0. Warp mode
    // decouples pitch from duration, so the track can ignore the semitone
    // shift while still following the shared timeline.
    if (track.transpose_behavior == TransposeBehavior::NeverTranspose) {
        const Region* region = region_of_clip(song, clip, timeline_frame);
        if (region && region->warp_enabled && region->warp_source_bpm > 0.0)
            return 0;
    }
    return full;
}

PitchRenderDecision resolve_pitch_render_decision(
    const Track& track, const Clip& clip, const Song& song, Frame timeline_frame) noexcept {
    PitchRenderDecision d;

    // Audio preparado: la fuente ya trae el tono y el warp de la región, a
    // 1:1 con la línea de tiempo. Copia directa, sin Bungee ni varispeed.
    // is_neutral_warp() devuelve true para estos clips por la misma razón,
    // y así enumerate_voices tampoco les crea voz.
    if (clip.prerendered) {
        d.is_never_transpose =
            track.transpose_behavior == TransposeBehavior::NeverTranspose;
        d.path = ClipPathKind::Direct;
        return d;
    }

    const Region* region = region_of_clip(song, clip, timeline_frame);
    const bool warp_mode_active =
        region && region->warp_enabled && region->warp_source_bpm > 0.0;
    const double ratio = resolve_warp_time_ratio(song, clip, timeline_frame);
    if (warp_mode_active) {
        d.warp_active = true;
        d.warp_time_ratio = ratio > 0.0 && std::isfinite(ratio) ? ratio : 1.0;
    }

    const bool never_transpose =
        track.transpose_behavior == TransposeBehavior::NeverTranspose;
    d.is_never_transpose = never_transpose;

    // Pitch is ignored only when NeverTranspose AND warp is active. Under
    // varispeed (no warp), NeverTranspose tracks still time-stretch so the
    // grid stays aligned — they just don't gain a pitch shift on top, but
    // since varispeed *is* time-stretch driven by pitch_scale, the duration
    // matches even when the audible pitch is preserved by reading the source
    // at the same advance rate without semitone shift would desync. The
    // simplest coherent behaviour: under no-warp, NeverTranspose follows the
    // region's transpose like everyone else.
    if (never_transpose && d.warp_active) {
        // Warp absorbs duration; ignore pitch safely.
        d.effective_semitones = 0;
        d.needs_pitch = false;
    } else {
        d.effective_semitones = clamp_supported_semitones(
            resolve_region_transpose(song, clip, timeline_frame) + clip.semitones);
        d.needs_pitch = (d.effective_semitones != 0);
    }

    d.pitch_scale = std::pow(2.0,
        static_cast<double>(d.effective_semitones) / 12.0);

    // Ableton-style selection:
    //   - warp on → Bungee (preserves duration, decouples pitch from speed)
    //   - warp off + pitch → Varispeed (pitch changes speed; no Bungee voice)
    //   - otherwise → Direct
    //
    // Salvo cuando el warp es la identidad: ratio exactamente 1.0 y 0
    // semitonos efectivos. Ahí Bungee analizaría y resintetizaría para
    // devolver lo mismo que entró, a ~1 % del presupuesto por pista. Ver
    // is_neutral_warp() en el cabecero.
    if (d.warp_active && is_neutral_warp(track, clip, song, timeline_frame)) {
        d.path = ClipPathKind::Direct;
    } else if (d.warp_active) {
        d.path = ClipPathKind::Stretched;
    } else if (d.needs_pitch) {
        d.path = ClipPathKind::Varispeed;
    } else {
        d.path = ClipPathKind::Direct;
    }
    return d;
}

bool is_neutral_warp(const Track& track,
                     const Clip& clip,
                     const Song& song,
                     Frame timeline_frame) noexcept {
    const Region* region = region_of_clip(song, clip, timeline_frame);
    if (!region || !region->warp_enabled || !(region->warp_source_bpm > 0.0))
        return false;   // sin warp no hay nada que evitar; ya va por Direct

    // Audio preparado: Bungee ya no tiene nada que hacer (ver Clip::prerendered).
    if (clip.prerendered)
        return true;

    // Con automatización de tempo el ritmo cambia dentro de la región: aunque
    // aquí valga 1, el clip ha de ir siempre por Bungee (Direct leería la
    // fuente como si nunca hubiera cambiado de velocidad).
    if (!region->warp_segments.empty())
        return false;
    // Igual con cambios de tono: aunque aquí no transponga, más adelante sí.
    if (!region->pitch_changes.empty())
        return false;

    const double ratio = resolve_warp_time_ratio(song, clip, timeline_frame);
    if (!std::isfinite(ratio) || ratio != kNeutralWarpRatio)
        return false;

    // La transposición efectiva se calcula igual que en
    // resolve_pitch_render_decision, incluida la regla de NeverTranspose.
    //
    // Ese caso es fácil de pasar por alto y es justo donde más se gana: una
    // pista marcada «no transponer» con warp activo ya ignora los semitonos, así
    // que si además el ratio es 1.0 no le queda nada que hacer a Bungee. Antes
    // pagaba la voz entera para copiar el audio tal cual.
    const bool never_transpose =
        track.transpose_behavior == TransposeBehavior::NeverTranspose;
    if (never_transpose)
        return true;

    const Semitones effective = clamp_supported_semitones(
        resolve_region_transpose(song, clip, timeline_frame) + clip.semitones);
    return effective == 0;
}

double resolve_warp_time_ratio(const Song& song, Frame timeline_frame) noexcept {
    return warp_ratio_in_region(song, region_at_frame(song, timeline_frame), timeline_frame);
}

double resolve_warp_time_ratio(const Song& song, const Clip& clip,
                               Frame timeline_frame) noexcept {
    return warp_ratio_in_region(song, region_of_clip(song, clip, timeline_frame),
                                timeline_frame);
}

const Region* warp_map_region_at(const Song& song, Frame frame) noexcept {
    return warp_map_region_of(region_at_frame(song, frame));
}

const Region* warp_map_region_at(const Song& song, const Clip& clip, Frame frame) noexcept {
    return warp_map_region_of(region_of_clip(song, clip, frame));
}

double clip_source_offset_frames(const Song& song, const Clip& clip,
                                 Frame timeline_frame, double ratio) noexcept {
    const double linear = static_cast<double>(timeline_frame - clip.timeline_start_frame) * ratio;
    if (clip.prerendered) return linear;
    // La región del último fotograma consumido: el final de un bloque puede
    // caer justo en el borde de la región siguiente.
    const Frame probe = std::max(clip.timeline_start_frame, timeline_frame - 1);
    const Region* region = warp_map_region_at(song, clip, probe);
    if (!region) return linear;
    return warp_map_source_offset_frames(region->warp_segments,
                                         static_cast<double>(clip.timeline_start_frame),
                                         static_cast<double>(timeline_frame));
}

double stable_warp_ratio(const Song& song, Frame timeline_frame, double ratio) noexcept {
    return stable_ratio_of(warp_map_region_at(song, timeline_frame), ratio);
}

double stable_warp_ratio(const Song& song, const Clip& clip, Frame timeline_frame,
                         double ratio) noexcept {
    return stable_ratio_of(warp_map_region_at(song, clip, timeline_frame), ratio);
}

} // namespace lt
