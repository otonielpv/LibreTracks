#pragma once

// Plan crossfade, paso 05: la mezcla de la ventana en la que se solapan dos
// canciones de un medley.
//
// Header-only, sin asignaciones ni bloqueos: lo usan el hilo de audio (mixer,
// track_renderer) y, en el paso 07, el render offline. Una sola copia de la
// curva y del dueño: el offline NO tiene su propia fórmula.
//
// Vocabulario (ver 00-DISENO.md): la región ENTRANTE `in` lleva
// `crossfade_in_frames = N` y empieza en `in.start_frame`; la ventana es
// [in.start, in.start + N). En ella suena también la región SALIENTE `out`
// (la que cubre `in.start` y empezó antes). Curva de potencia igual (D5):
// out = cos(pi/2 * x), in = sin(pi/2 * x), con x = pos / N.

#include <algorithm>
#include <cmath>

#include <lt_engine/session/session.h>

namespace lt {

struct CrossfadeWindow {
    const Region* out = nullptr;
    const Region* in  = nullptr;
    Frame start  = 0;
    Frame length = 0;
    // Forma (plan crossfade-shape), copiada de la región ENTRANTE.
    int   curve = 0;
    float crossing = 0.5f;
    Frame end() const noexcept { return start + length; }
};

/// ¿`frame` está dentro de la ventana `w` (con la saliente todavía sonando)?
inline bool crossfade_window_contains(const CrossfadeWindow& w, Frame frame) noexcept {
    return w.in && w.out && frame >= w.start && frame < w.end()
        && frame < w.out->end_frame;
}

/// La primera ventana de `song` que toca [first, last). Falsa si no hay
/// ninguna región con crossfade (el camino de siempre: un recorrido corto).
inline bool crossfade_window_in_range(const Song& song, Frame first, Frame last,
                                      CrossfadeWindow& w) noexcept {
    for (const auto& in : song.regions) {
        if (in.crossfade_in_frames <= 0) continue;
        const Frame end = in.start_frame + in.crossfade_in_frames;
        if (first >= end || last <= in.start_frame) continue;
        const Region* out = nullptr;
        for (const auto& r : song.regions) {
            if (&r == &in || r.start_frame >= in.start_frame) continue;
            if (in.start_frame >= r.end_frame) continue;
            if (!out || r.start_frame > out->start_frame) out = &r;
        }
        if (!out) continue;
        w = CrossfadeWindow{out, &in, in.start_frame, in.crossfade_in_frames,
                            in.crossfade_curve, in.crossfade_crossing};
        return true;
    }
    return false;
}

inline bool crossfade_window_in_range(const Session& session, Frame first, Frame last,
                                      CrossfadeWindow& w) noexcept {
    for (const auto& song : session.songs)
        if (crossfade_window_in_range(song, first, last, w))
            return true;
    return false;
}

struct CrossfadeGains {
    float out = 1.0f;
    float in  = 0.0f;
};

/// Curva del crossfade, LA UNICA definicion de la formula (plan
/// crossfade-shape, 00-DISENO.md §3). Con la forma por defecto (curva 0,
/// cruce 0.5) es la de potencia igual de siempre, bit a bit: out^2 + in^2 = 1.
///
///   y = x < p ? 0.5 x / p : 0.5 + 0.5 (x - p) / (1 - p)      (p = cruce)
///   potencia igual: out = cos(pi/2 y), in = sin(pi/2 y)
///   lineal:         out = 1 - y,       in = y
///   en S:           s = y^2 (3 - 2y); out = cos(pi/2 s), in = sin(pi/2 s)
inline CrossfadeGains crossfade_gains(Frame pos, Frame length, int curve = 0,
                                      float crossing = 0.5f) noexcept {
    if (length <= 0) return {0.0f, 1.0f};
    const double x = std::min(1.0, std::max(0.0,
        static_cast<double>(pos) / static_cast<double>(length)));
    if (curve == 0 && crossing == 0.5f) {
        const double angle = x * 1.57079632679489661923;
        return {static_cast<float>(std::cos(angle)), static_cast<float>(std::sin(angle))};
    }
    const double p = static_cast<double>(crossing);
    const double y = x < p ? 0.5 * x / p : 0.5 + 0.5 * (x - p) / (1.0 - p);
    if (curve == 1)
        return {static_cast<float>(1.0 - y), static_cast<float>(y)};
    const double shaped = curve == 2 ? y * y * (3.0 - 2.0 * y) : y;
    const double angle = shaped * 1.57079632679489661923;
    return {static_cast<float>(std::cos(angle)), static_cast<float>(std::sin(angle))};
}

/// Ganancia compuesta de un clip DUEÑO `owner` en `frame` dentro de `w`:
/// curva × (master × fundidos de su canción, `song_gain`). Cada canción lleva
/// SU máster y SUS fundidos (D6): la saliente no ve el máster de la entrante.
///
/// `short_mode` (D14): la saliente baja a silencio en `short_frames` (o la
/// ventana si es menor) y se queda en 0; la entrante no cambia.
inline float crossfade_owner_gain(const CrossfadeWindow& w, const Region& owner,
                                  Frame frame, float song_gain,
                                  bool short_mode = false,
                                  Frame short_frames = 0,
                                  bool solo_in = false) noexcept {
    // Paso 06 (D10): tras un salto a la entrante, la saliente no suena y la
    // entrante va a ganancia plena (sin su curva de entrada).
    if (solo_in) {
        if (&owner == w.out) return 0.0f;
        if (&owner == w.in) return song_gain;
    }
    const Frame pos = frame - w.start;
    if (&owner == w.in)
        return crossfade_gains(pos, w.length, w.curve, w.crossing).in * song_gain;
    if (&owner == w.out) {
        if (short_mode) {
            const Frame ramp = std::min(short_frames, w.length);
            if (ramp <= 0 || pos >= ramp) return 0.0f;
            return crossfade_gains(pos, ramp).out * song_gain;
        }
        return crossfade_gains(pos, w.length, w.curve, w.crossing).out * song_gain;
    }
    return song_gain;
}

/// En modo reducido, ¿la saliente ya está en silencio en `frame` (y se puede
/// dejar de renderizar)?
inline bool crossfade_out_is_silent(const CrossfadeWindow& w, const Region& owner,
                                    Frame frame, bool short_mode,
                                    Frame short_frames,
                                    bool solo_in = false) noexcept {
    if (&owner != w.out) return false;
    if (solo_in) return crossfade_window_contains(w, frame);
    if (!short_mode) return false;
    const Frame ramp = std::min(short_frames, w.length);
    return crossfade_window_contains(w, frame) && frame - w.start >= std::max<Frame>(0, ramp);
}

/// Modo reducido: ¿esta pista entera está muda en este bloque porque todos sus
/// clips que suenan son de la saliente ya en silencio? Entonces ni se renderiza
/// ni pasa por el resto del camino de pista (EQ, medidor, mezcla): es lo que
/// hace que la ventana cueste «una canción» y no dos (C9).
inline bool crossfade_track_is_silent(const Song& song, const Track& track, Frame frame,
                                      int num_frames, Frame short_frames,
                                      bool short_mode = true,
                                      bool solo_in = false) noexcept {
    CrossfadeWindow w;
    if (!crossfade_window_in_range(song, frame, frame + 1, w)) return false;
    bool any = false;
    for (const auto& clip : track.clips) {
        if (frame >= clip.timeline_start_frame + clip.length_frames
            || frame + num_frames <= clip.timeline_start_frame)
            continue;   // no suena en este bloque
        const Region* owner = nullptr;
        if (!clip.owner_region_id.empty())
            for (const auto& r : song.regions)
                if (r.id == clip.owner_region_id) { owner = &r; break; }
        if (!owner || !crossfade_out_is_silent(w, *owner, frame, short_mode, short_frames, solo_in))
            return false;
        any = true;
    }
    return any;
}

/// Paso 06 (D10): ¿una discontinuidad que aterriza en `landing` activa el estado
/// «solo entrante»? Sí si cae dentro de una ventana y es el inicio de la
/// entrante o una marca de la sesión (un salto a una marca de la entrante). Un
/// clic de seek en cualquier otro punto de la parte saliente usa la curva
/// posicional. Una marca de la saliente dentro de la ventana también lo
/// activaría: no hay dueño en las marcas (limitación documentada).
inline bool crossfade_landing_is_solo_in(const Session& session, Frame landing) noexcept {
    CrossfadeWindow w;
    if (!crossfade_window_in_range(session, landing, landing + 1, w)
        || !crossfade_window_contains(w, landing))
        return false;
    if (landing == w.start) return true;
    for (const auto& song : session.songs)
        for (const auto& marker : song.markers)
            if (marker.frame == landing) return true;
    return false;
}

/// Fotograma de la ventana donde las dos curvas se cruzan: `length / 2` con el
/// cruce por defecto (la expresion de siempre) y `round(length * cruce)` si no.
inline Frame crossfade_crossing_frame(const CrossfadeWindow& w) noexcept {
    if (w.crossing == 0.5f) return w.length / 2;
    return static_cast<Frame>(std::llround(static_cast<double>(w.length)
                                           * static_cast<double>(w.crossing)));
}

/// La región cuyo EQ de máster manda en `frame`: la saliente hasta el punto
/// de cruce de la ventana y la entrante desde ahí (D7). Fuera de ventanas, la de
/// siempre (la primera que cubre el fotograma).
inline const Region* master_eq_region_at(const Session& session, Frame frame) noexcept {
    CrossfadeWindow w;
    if (crossfade_window_in_range(session, frame, frame + 1, w)
        && crossfade_window_contains(w, frame))
        return (frame - w.start) < crossfade_crossing_frame(w) ? w.out : w.in;
    for (const auto& song : session.songs)
        for (const auto& region : song.regions)
            if (frame >= region.start_frame && frame < region.end_frame)
                return &region;
    return nullptr;
}

} // namespace lt
