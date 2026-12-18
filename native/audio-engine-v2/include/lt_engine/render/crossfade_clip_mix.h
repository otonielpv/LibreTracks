#pragma once

// Plan crossfade, paso 07: la suma de UN clip al bus cuando su bloque toca una
// ventana de crossfade. La comparten el mezclador en vivo (track_renderer.cpp)
// y el render offline (offline_renderer.cpp): una sola copia de la fórmula,
// así que un render suena igual que el directo (D12).
//
// Header-only, sin asignaciones ni bloqueos.

#include <algorithm>

#include <lt_engine/render/crossfade.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/render/region_envelope.h>

namespace lt {

/// Suma `src_l/src_r[0..read)` a `dst_l/dst_r` con la ganancia del clip
/// (`base_gain`) multiplicada por la de su DUEÑO dentro de la ventana (curva ×
/// máster × fundidos de su canción). `t0` es el fotograma de la línea de tiempo
/// del primer fotograma. `dst_r` puede ser nulo (salida mono).
///
/// Devuelve `false` sin tocar nada si el bloque no toca ninguna ventana: quien
/// llama sigue por su rama de siempre, bit a bit idéntica a antes del plan.
inline bool crossfade_mix_clip(const Song& song, const Clip& clip, Frame t0, int read,
                               float base_gain,
                               const float* src_l, const float* src_r,
                               float* dst_l, float* dst_r,
                               bool short_mode = false, Frame short_frames = 0,
                               bool solo_in = false) noexcept {
    CrossfadeWindow window;
    if (!crossfade_window_in_range(song, t0, t0 + read, window))
        return false;
    const Region* owner = region_of_clip(song, clip, t0);
    if (!owner)
        return false;

    // Fuera de la ventana el clip suena con su ganancia de siempre (el bus
    // aplica el máster); dentro, rampa lineal por tramos de 32 fotogramas
    // entre valores exactos de (curva × máster × fundidos). La curva es lenta
    // (N >= 0,5 s) y el error de interpolar es < 1e-8; los tramos se parten
    // donde acaba la curva para no extrapolar.
    constexpr Frame kStep = 32;
    const int f_lo = static_cast<int>(std::max<Frame>(0, window.start - t0));
    const int f_hi = static_cast<int>(std::min<Frame>(
        read, std::min(window.end(), window.out->end_frame) - t0));
    Frame curve_end = window.end();
    if (short_mode && owner == window.out)
        curve_end = std::min(curve_end, window.start + std::min(short_frames, window.length));
    // Plan crossfade-shape: el remapeo del cruce tiene un codo en x = p; los
    // tramos se parten ahi para no interpolar a traves del. Con la forma por
    // defecto NO se añade el corte (bit-identidad con antes del plan).
    Frame knee = 0;
    if (window.curve != 0 || window.crossing != 0.5f)
        knee = window.start + crossfade_crossing_frame(window);
    auto gain_at = [&](Frame at) {
        return base_gain * crossfade_owner_gain(window, *owner, at,
                                                region_gain_at_frame(*owner, at),
                                                short_mode, short_frames, solo_in);
    };
    auto plain = [&](int from, int to) {
        for (int f = from; f < to; ++f) {
            dst_l[f] += src_l[f] * base_gain;
            if (dst_r) dst_r[f] += src_r[f] * base_gain;
        }
    };
    plain(0, std::min(f_lo, read));
    if (f_lo < f_hi) {
        float g_prev = gain_at(t0 + f_lo);
        for (int f = f_lo; f < f_hi;) {
            Frame n = std::min<Frame>(kStep, f_hi - f);
            const Frame at = t0 + f;
            if (at < curve_end) n = std::min(n, curve_end - at);
            if (knee > 0 && at < knee) n = std::min(n, knee - at);
            const float g_next = gain_at(at + n);
            const float dg = (g_next - g_prev) / static_cast<float>(n);
            for (int i = 0; i < static_cast<int>(n); ++i) {
                const float g = g_prev + dg * static_cast<float>(i);
                dst_l[f + i] += src_l[f + i] * g;
                if (dst_r) dst_r[f + i] += src_r[f + i] * g;
            }
            g_prev = g_next;
            f += static_cast<int>(n);
        }
    }
    plain(std::max(f_hi, f_lo), read);
    return true;
}

} // namespace lt
