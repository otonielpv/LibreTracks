#pragma once

// Mapa de warp por tramos: automatización de tempo que cambia la velocidad del
// audio DENTRO de una canción (región). Lo calcula Rust
// (`libretracks_core::warp_map`) y llega en `Region::warp_segments` solo para
// las regiones que lo necesitan; el resto sigue con el ritmo único de siempre
// (`resolve_warp_time_ratio`).
//
// Cada tramo dice qué parte de la grabación (segundos de «fuente» del
// proyecto) suena en qué parte de la línea de tiempo (segundos de «vista»),
// con dos mapas de tempo: el que suena (lineal en vista si es rampa) y el de
// la grabación (lineal en fuente). Un instante de vista y uno de fuente se
// corresponden cuando llevan los mismos pulsos desde el inicio del tramo: así
// el clic no se separa del audio en una rampa. Mantener a la par con Rust.
//
// Unidades: Rust manda los tramos en FOTOGRAMAS del motor (vista y fuente),
// con los bpm tal cual. Contar pulsos «por 60 fotogramas» en vez de por
// minuto escala igual los dos lados, así que la correspondencia no cambia y
// el motor no necesita la frecuencia de muestreo.
//
// Realtime-safe: sin reservas ni bloqueos; búsqueda lineal en pocos tramos.

#include <algorithm>
#include <cmath>
#include <vector>

namespace lt {

// Tramo de tempo lineal en el tiempo (segundos), como `TempoSpan` de Rust.
struct WarpTempoSpan {
    double start = 0.0;
    double end = 0.0;
    double start_bpm = 120.0;
    double end_bpm = 120.0;

    bool is_ramp() const noexcept {
        return std::isfinite(end) && end > start && start_bpm != end_bpm;
    }
    double slope() const noexcept {
        return is_ramp() ? (end_bpm - start_bpm) / (end - start) : 0.0;
    }
    double bpm_at(double t) const noexcept {
        if (!is_ramp() || t <= start) return start_bpm;
        if (t >= end) return end_bpm;
        return start_bpm + slope() * (t - start);
    }
    double quarters_from_start(double t) const noexcept {
        const double dt = t - start;
        if (!is_ramp() || dt <= 0.0) return dt * start_bpm / 60.0;
        const double ramp = std::max(0.0, std::min(t, end) - start);
        const double inside = (start_bpm * ramp + 0.5 * slope() * ramp * ramp) / 60.0;
        return inside + std::max(0.0, t - end) * end_bpm / 60.0;
    }
    double quarters_between(double from, double to) const noexcept {
        return quarters_from_start(to) - quarters_from_start(from);
    }
    double seconds_after(double from, double quarters) const noexcept {
        const double target = quarters_from_start(from) + quarters;
        if (!is_ramp() || target <= 0.0) return start + target * 60.0 / start_bpm;
        const double ramp_quarters = quarters_from_start(end);
        if (target >= ramp_quarters) return end + (target - ramp_quarters) * 60.0 / end_bpm;
        const double a = start_bpm;
        const double k = slope();
        const double q60 = 60.0 * target;
        return start + 2.0 * q60 / (a + std::sqrt(std::max(0.0, a * a + 2.0 * k * q60)));
    }
};

struct WarpSegment {
    double view_start = 0.0;     // fotogramas de la línea de tiempo
    double view_end = 0.0;
    double source_start = 0.0;   // fotogramas de la grabación (proyecto)
    double source_end = 0.0;
    WarpTempoSpan target;        // tempo que suena; start/end en vista
    WarpTempoSpan source;        // tempo grabado; start/end en fuente

    // Ritmo constante en todo el tramo: correspondencia lineal.
    bool affine(double& ratio) const noexcept {
        const double r0 = target.start_bpm / source.start_bpm;
        if (!target.is_ramp() && !source.is_ramp()) {
            ratio = r0;
            return true;
        }
        const double r1 = target.end_bpm / source.end_bpm;
        if (std::abs(r0 - r1) < 1e-12) {
            ratio = r0;
            return true;
        }
        return false;
    }

    double source_at(double view) const noexcept {
        double ratio = 1.0;
        if (affine(ratio)) return source_start + (view - view_start) * ratio;
        const double quarters = target.quarters_between(view_start, view);
        return source.seconds_after(source_start, quarters);
    }

    double ratio_at(double view) const noexcept {
        double ratio = 1.0;
        if (affine(ratio)) return ratio;
        const double src = source_at(view);
        return target.bpm_at(view) / source.bpm_at(src);
    }
};

// Fotograma de la grabación que suena en `view_frame`, según los tramos de una
// región. Antes del primer tramo y después del último, ritmo 1 desde su borde.
inline double warp_map_source_at_view(const std::vector<WarpSegment>& segments,
                                      double view_frame) noexcept {
    if (segments.empty()) return view_frame;
    const WarpSegment* found = nullptr;
    for (const auto& segment : segments) {
        if (segment.view_start <= view_frame) found = &segment;
        else break;
    }
    if (!found) {
        const auto& first = segments.front();
        return first.source_start - (first.view_start - view_frame);
    }
    if (view_frame < found->view_end) return found->source_at(view_frame);
    return found->source_end + (view_frame - found->view_end);
}

// Ritmo de estiramiento (fotogramas de grabación por fotograma que suena) en
// `view_frame`. 0 si cae fuera de los tramos: el llamante usa entonces su
// ritmo de siempre.
inline double warp_map_ratio_at_view(const std::vector<WarpSegment>& segments,
                                     double view_frame) noexcept {
    for (const auto& segment : segments) {
        if (view_frame >= segment.view_start && view_frame < segment.view_end) {
            const double ratio = segment.ratio_at(view_frame);
            return (std::isfinite(ratio) && ratio > 0.0) ? ratio : 1.0;
        }
    }
    return 0.0;
}

// Fotogramas de grabación desde el arranque de un clip (`clip_view_start`)
// hasta `view_frame`, ambos en fotogramas de la línea de tiempo. Sustituye a
// `(view_frame - clip_start) * ratio` cuando la región tiene automatización.
inline double warp_map_source_offset_frames(const std::vector<WarpSegment>& segments,
                                            double clip_view_start,
                                            double view_frame) noexcept {
    return warp_map_source_at_view(segments, view_frame)
        - warp_map_source_at_view(segments, clip_view_start);
}

} // namespace lt
