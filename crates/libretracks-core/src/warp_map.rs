//! Mapa de warp: de los segundos guardados (los de la grabación, «fuente») a
//! los de la línea de tiempo que suena («vista»), por tramos.
//!
//! Antes cada región con warp tenía UN solo ritmo de estiramiento (tempo al
//! inicio / `warp_source_bpm`) y las marcas de tempo interiores solo movían la
//! cuadrícula. Ahora una marca con `source_bpm` cambia la velocidad del audio a
//! partir de ella, como la automatización de tempo de Ableton.
//!
//! La regla que lo sostiene todo: **los pulsos de la grabación se conservan**.
//! Cada tramo tiene dos mapas de tempo:
//!   - el que suena (`target`, el `bpm` de las marcas), lineal en segundos de
//!     VISTA cuando es una rampa — como lo leen el metrónomo del motor y la
//!     cuadrícula del timeline, que reciben las marcas ya en vista;
//!   - el de la grabación (`source`), lineal en segundos de FUENTE.
//! Un instante de vista y uno de fuente se corresponden cuando llevan los
//! mismos pulsos desde el inicio del tramo. Así el clic sigue cayendo en el
//! pulso grabado aunque el audio acelere, frene o haga rampas.
//!
//! Tempo de la grabación en cada marca de una región con warp:
//!   - en el arranque de la región, `warp_source_bpm` (como siempre);
//!   - en una marca con `source_bpm` (marca «de velocidad»), ese valor;
//!   - en una marca sin él (marca que describe la grabación), el que conserva
//!     el ritmo que regía justo antes: una marca así NUNCA cambia la
//!     velocidad. Sin marcas de velocidad el ritmo es el de la región entera,
//!     exactamente el comportamiento de antes.
//!
//! Las mismas fórmulas viven en el motor (`warp_map.h`): mantenerlas a la par.

use crate::model::{Song, SongRegion, TempoMarker};
use crate::tempo_ramp::{tempo_spans, TempoSpan};
use crate::warp::{region_warp_ratio_in_song, semitones_to_pitch_scale};

/// Tolerancia para decidir si una marca cae dentro de una región (como el
/// resto del proyecto: 0,1 ms).
const EPS: f64 = 0.0001;

/// Un tramo del mapa: `[source_start, source_end)` de la grabación suena en
/// `[view_start, view_end)` de la línea de tiempo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpSegment {
    pub source_start: f64,
    pub source_end: f64,
    pub view_start: f64,
    pub view_end: f64,
    /// Tempo que suena, en segundos de vista (`start`/`end` = vista).
    pub target: TempoSpan,
    /// Tempo de la grabación, en segundos de fuente (`start`/`end` = fuente).
    pub source: TempoSpan,
    /// Tramo de ritmo único (región sin marcas de velocidad, o varispeed):
    /// sus `bpm` son solo la proporción (60 grabado, 60·ritmo sonando), no el
    /// tempo real.
    pub uniform: bool,
}

impl WarpSegment {
    /// Ritmo constante en todo el tramo (`target/source` no cambia): la
    /// correspondencia es una recta, se calcula sin pasar por los pulsos.
    fn affine_ratio(&self) -> Option<f64> {
        if self.target.is_ramp() || self.source.is_ramp() {
            let r0 = self.target.start_bpm / self.source.start_bpm;
            let r1 = self.target.end_bpm / self.source.end_bpm;
            return ((r0 - r1).abs() < 1e-12).then_some(r0);
        }
        Some(self.target.start_bpm / self.source.start_bpm)
    }

    pub fn view_at(&self, source_seconds: f64) -> f64 {
        if let Some(ratio) = self.affine_ratio() {
            return self.view_start + (source_seconds - self.source_start) / ratio;
        }
        let quarters = self.source.quarters_between(self.source_start, source_seconds);
        self.target.seconds_after(self.view_start, quarters)
    }

    pub fn source_at(&self, view_seconds: f64) -> f64 {
        if let Some(ratio) = self.affine_ratio() {
            return self.source_start + (view_seconds - self.view_start) * ratio;
        }
        let quarters = self.target.quarters_between(self.view_start, view_seconds);
        self.source.seconds_after(self.source_start, quarters)
    }

    /// Ritmo de estiramiento en ese instante de vista: segundos de grabación
    /// por segundo que suena (> 1 = más rápido). Es el `time_ratio` de Bungee.
    pub fn ratio_at_view(&self, view_seconds: f64) -> f64 {
        if let Some(ratio) = self.affine_ratio() {
            return ratio;
        }
        let source = self.source_at(view_seconds);
        self.target.bpm_at(view_seconds) / self.source.bpm_at(source)
    }
}

/// El mapa entero de una sesión: tramos ordenados y sin solaparse. Fuera de
/// ellos la correspondencia es la identidad desplazada por lo que acumularon
/// los tramos anteriores.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WarpMap {
    pub segments: Vec<WarpSegment>,
}

impl WarpMap {
    pub fn build(song: &Song) -> Self {
        let mut regions: Vec<&SongRegion> = song
            .regions
            .iter()
            .filter(|region| region.end_seconds > region.start_seconds)
            .collect();
        if regions.is_empty() {
            return Self::default();
        }
        regions.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));

        let spans = tempo_spans(song);
        let mut markers: Vec<&TempoMarker> = song.tempo_markers.iter().collect();
        markers.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));

        let mut segments = Vec::new();
        let mut shift = 0.0_f64;
        let mut last_source_end = f64::NEG_INFINITY;
        for region in regions {
            // Regiones solapadas: la de antes manda en lo que comparten, como
            // en el cálculo de antes (que solo miraba la primera).
            if region.start_seconds < last_source_end - EPS {
                continue;
            }
            let before = segments.len();
            push_region_segments(song, region, &spans, &markers, shift, &mut segments);
            if let Some(last) = segments[before..].last() {
                shift = last.view_end - last.source_end;
                last_source_end = last.source_end;
            }
        }
        Self { segments }
    }

    /// El tramo que contiene ese segundo de fuente o, si cae entre tramos, el
    /// último anterior (para el desplazamiento).
    fn segment_by_source(&self, source_seconds: f64) -> Option<&WarpSegment> {
        let index = self
            .segments
            .partition_point(|segment| segment.source_start < source_seconds);
        index.checked_sub(1).map(|i| &self.segments[i])
    }

    fn segment_by_view(&self, view_seconds: f64) -> Option<&WarpSegment> {
        let index = self
            .segments
            .partition_point(|segment| segment.view_start <= view_seconds);
        index.checked_sub(1).map(|i| &self.segments[i])
    }

    pub fn view_at_source(&self, source_seconds: f64) -> f64 {
        if !source_seconds.is_finite() {
            return source_seconds;
        }
        let view = match self.segment_by_source(source_seconds) {
            None => source_seconds,
            Some(segment) if source_seconds < segment.source_end => segment.view_at(source_seconds),
            Some(segment) => source_seconds + (segment.view_end - segment.source_end),
        };
        view.max(0.0)
    }

    pub fn source_at_view(&self, view_seconds: f64) -> f64 {
        if !view_seconds.is_finite() {
            return view_seconds;
        }
        let source = match self.segment_by_view(view_seconds) {
            None => view_seconds,
            Some(segment) if view_seconds < segment.view_end => segment.source_at(view_seconds),
            Some(segment) => view_seconds - (segment.view_end - segment.source_end),
        };
        source.max(0.0)
    }

    /// Ritmo de estiramiento en ese instante de vista (1 fuera de los tramos).
    pub fn ratio_at_view(&self, view_seconds: f64) -> f64 {
        match self.segment_by_view(view_seconds) {
            Some(segment) if view_seconds < segment.view_end => segment.ratio_at_view(view_seconds),
            _ => 1.0,
        }
    }

    /// Tempo que suena y tempo de la grabación (a velocidad original) en ese
    /// segundo de fuente. Fuera de los tramos los dos son el del mapa de tempo.
    pub fn tempos_at_source(&self, song: &Song, source_seconds: f64) -> (f64, f64) {
        let target_in_source = crate::warp::effective_bpm_at(song, source_seconds);
        // El tramo que EMPIEZA en ese punto manda (una marca rige desde ella).
        let containing = self.segments.iter().find(|segment| {
            source_seconds >= segment.source_start && source_seconds < segment.source_end
        });
        match containing {
            Some(segment) => {
                let view = segment.view_at(source_seconds);
                if segment.uniform {
                    let ratio = segment.ratio_at_view(view);
                    (target_in_source, target_in_source / ratio)
                } else {
                    (segment.target.bpm_at(view), segment.source.bpm_at(source_seconds))
                }
            }
            None => (target_in_source, target_in_source),
        }
    }

    /// Tramos de una región (por sus segundos de fuente).
    pub fn region_segments(&self, region: &SongRegion) -> Vec<WarpSegment> {
        self.segments
            .iter()
            .filter(|segment| {
                segment.source_start >= region.start_seconds - EPS
                    && segment.source_end <= region.end_seconds + EPS
            })
            .copied()
            .collect()
    }
}

/// Un trozo de un clip con un estiramiento uniforme: los segundos de grabación
/// `[source_offset, +source_length)` desde el arranque del clip suenan en
/// `[view_offset, +view_length)` desde su arranque en la línea de tiempo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipWarpPiece {
    pub view_offset: f64,
    pub view_length: f64,
    pub source_offset: f64,
    pub source_length: f64,
}

/// Rampas: en cuántos trozos rectos se dibuja cada tramo curvo de un clip.
const RAMP_PIECES: usize = 8;

/// Cómo dibujar la forma de onda de un clip cuya canción tiene automatización
/// de tempo: en trozos de estiramiento uniforme (las rampas, en varios), para
/// que lo que se ve caiga donde suena. `None` cuando el clip se estira igual
/// de principio a fin (todo lo de siempre).
pub fn clip_warp_pieces(
    song: &Song,
    source_start: f64,
    source_length: f64,
) -> Option<Vec<ClipWarpPiece>> {
    if !(source_length > 0.0) || !song_has_tempo_automation(song) {
        return None;
    }
    let map = WarpMap::build(song);
    let source_end = source_start + source_length;
    let touched: Vec<&WarpSegment> = map
        .segments
        .iter()
        .filter(|segment| !segment.uniform)
        .filter(|segment| segment.source_end > source_start && segment.source_start < source_end)
        .collect();
    if touched.is_empty() {
        return None;
    }
    let mut cuts = vec![source_start, source_end];
    for segment in &map.segments {
        let curved = segment.affine_ratio().is_none();
        let from = segment.source_start.max(source_start);
        let to = segment.source_end.min(source_end);
        if to <= from {
            continue;
        }
        cuts.push(from);
        cuts.push(to);
        if curved {
            for step in 1..RAMP_PIECES {
                cuts.push(from + (to - from) * step as f64 / RAMP_PIECES as f64);
            }
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let view_start = map.view_at_source(source_start);
    let pieces = cuts
        .windows(2)
        .map(|pair| {
            let view_from = map.view_at_source(pair[0]);
            let view_to = map.view_at_source(pair[1]);
            ClipWarpPiece {
                view_offset: view_from - view_start,
                view_length: (view_to - view_from).max(0.0),
                source_offset: pair[0] - source_start,
                source_length: pair[1] - pair[0],
            }
        })
        .filter(|piece| piece.source_length > 0.0)
        .collect();
    Some(pieces)
}

/// Si alguna región con warp tiene marcas de velocidad dentro. Sin ninguna,
/// los cálculos de siempre (`warp`) se usan tal cual.
pub fn song_has_tempo_automation(song: &Song) -> bool {
    song.regions.iter().filter(|region| region_is_warped(region)).any(|region| {
        song.tempo_markers.iter().any(|marker| {
            marker.source_bpm.is_some_and(valid_bpm)
                && marker.start_seconds > region.start_seconds + EPS
                && marker.start_seconds < region.end_seconds - EPS
        })
    })
}

/// Si la región cambia la velocidad del audio en algún punto (una marca de
/// velocidad cuyo ritmo no es el de la región). Sin eso, su ritmo es uno solo.
pub fn region_has_tempo_automation(song: &Song, region: &SongRegion) -> bool {
    if !region_is_warped(region) {
        return false;
    }
    let map = WarpMap::build(song);
    let segments = map.region_segments(region);
    let Some(first) = segments.first() else {
        return false;
    };
    let base = first.ratio_at_view(first.view_start);
    segments.iter().any(|segment| {
        let start = segment.ratio_at_view(segment.view_start);
        let end = segment.ratio_at_view(segment.view_end);
        (start - base).abs() > 1e-9 || (end - base).abs() > 1e-9
    })
}

fn region_is_warped(region: &SongRegion) -> bool {
    region.warp_enabled
        && region
            .warp_source_bpm
            .is_some_and(|bpm| bpm.is_finite() && bpm > 0.0)
}

fn valid_bpm(bpm: f64) -> bool {
    bpm.is_finite() && bpm > 0.0
}

/// El tramo del mapa de tempo (en segundos de fuente) que rige en `seconds`.
fn span_at(spans: &[TempoSpan], fallback_bpm: f64, seconds: f64) -> TempoSpan {
    let index = spans.partition_point(|span| span.start <= seconds);
    index
        .checked_sub(1)
        .map(|i| spans[i])
        .unwrap_or_else(|| TempoSpan::constant(0.0, fallback_bpm))
}

fn push_region_segments(
    song: &Song,
    region: &SongRegion,
    spans: &[TempoSpan],
    markers: &[&TempoMarker],
    shift: f64,
    out: &mut Vec<WarpSegment>,
) {
    let start = region.start_seconds;
    let end = region.end_seconds;

    if region.warp_enabled && !region_is_warped(region) {
        // Warp sin BPM original: la identidad, como siempre.
        return;
    }
    if !region_is_warped(region) {
        // Varispeed (sin warp, con tono): el tono ES la velocidad, un ritmo
        // para toda la región. Sin tono, la identidad: ningún tramo.
        if region.transpose_semitones == 0 {
            return;
        }
        let ratio = semitones_to_pitch_scale(region.transpose_semitones);
        if (ratio - 1.0).abs() < f64::EPSILON {
            return;
        }
        out.push(uniform_segment(start, end, shift, ratio));
        return;
    }

    let base_ratio = region_warp_ratio_in_song(region, song);
    let base_ratio = if valid_bpm(base_ratio) { base_ratio } else { 1.0 };
    let inside: Vec<&TempoMarker> = markers
        .iter()
        .copied()
        .filter(|marker| marker.start_seconds > start + EPS && marker.start_seconds < end - EPS)
        .collect();

    // Una rampa que sale de la canción hacia el tempo de la siguiente (la del
    // carril de tempo): el audio del final desliza con ella.
    let leaves_region = |span: &TempoSpan| span.is_ramp() && span.end >= end - EPS;
    let start_ramps_out = inside.is_empty() && leaves_region(&span_at(spans, song.bpm, start));

    // Sin marcas de velocidad: un solo ritmo, la recta de siempre.
    if !start_ramps_out && !inside.iter().any(|marker| marker.source_bpm.is_some_and(valid_bpm)) {
        if (base_ratio - 1.0).abs() < f64::EPSILON {
            return;
        }
        out.push(uniform_segment(start, end, shift, base_ratio));
        return;
    }

    let source_bpm_at_start = region.warp_source_bpm.unwrap_or(1.0);
    let mut boundaries: Vec<f64> = Vec::with_capacity(inside.len() + 2);
    boundaries.push(start);
    boundaries.extend(inside.iter().map(|marker| marker.start_seconds));
    boundaries.push(end);

    let marker_at = |seconds: f64| {
        inside
            .iter()
            .copied()
            .find(|marker| (marker.start_seconds - seconds).abs() <= EPS)
    };

    let mut view = start + shift;
    // Ritmo con el que acabó el tramo anterior: una marca que solo describe
    // la grabación lo conserva.
    let mut ratio_in_force = base_ratio;
    for pair in boundaries.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b - a <= 0.0 {
            continue;
        }
        let span = span_at(spans, song.bpm, a);
        let mut t0 = span.bpm_at(a);
        let mut t1 = if span.is_ramp() { span.bpm_at(b) } else { t0 };
        if !valid_bpm(t0) || !valid_bpm(t1) {
            t0 = 120.0;
            t1 = 120.0;
        }

        let s0 = if a <= start + EPS {
            source_bpm_at_start
        } else {
            match marker_at(a).and_then(|marker| marker.source_bpm) {
                Some(bpm) if valid_bpm(bpm) => bpm,
                _ => t0 / ratio_in_force,
            }
        };
        let s0 = if valid_bpm(s0) { s0 } else { t0 };
        // Una rampa que termina en una marca de velocidad desliza también el
        // tempo de la grabación hasta el suyo; si no, conserva el ritmo.
        // Si sale de la canción desde un punto de velocidad (o su arranque), la
        // grabación sigue a su tempo y es el audio el que acelera hasta el de
        // la canción siguiente.
        let from_speed_point = a <= start + EPS
            || marker_at(a)
                .and_then(|marker| marker.source_bpm)
                .is_some_and(valid_bpm);
        let s1 = if span.is_ramp() && b >= end - EPS && leaves_region(&span) && from_speed_point {
            s0
        } else if span.is_ramp() {
            let ends_at_speed_marker = (span.end - b).abs() <= EPS;
            match marker_at(b).and_then(|marker| marker.source_bpm) {
                Some(bpm) if ends_at_speed_marker && valid_bpm(bpm) => bpm,
                _ => t1 * s0 / t0,
            }
        } else {
            s0
        };

        let source_span = TempoSpan {
            start: a,
            end: b,
            start_bpm: s0,
            end_bpm: s1,
        };
        let quarters = source_span.quarters_between(a, b);
        let view_length = 120.0 * quarters / (t0 + t1);
        let target_span = TempoSpan {
            start: view,
            end: view + view_length,
            start_bpm: t0,
            end_bpm: t1,
        };
        out.push(WarpSegment {
            source_start: a,
            source_end: b,
            view_start: view,
            view_end: view + view_length,
            target: target_span,
            source: source_span,
            uniform: false,
        });
        view += view_length;
        ratio_in_force = t1 / s1;
    }
}

/// Un tramo con el mismo ritmo de principio a fin (`ratio` = segundos de
/// fuente por segundo de vista).
fn uniform_segment(start: f64, end: f64, shift: f64, ratio: f64) -> WarpSegment {
    let view_start = start + shift;
    let view_end = view_start + (end - start) / ratio;
    WarpSegment {
        source_start: start,
        source_end: end,
        view_start,
        view_end,
        target: TempoSpan {
            start: view_start,
            end: view_end,
            start_bpm: 60.0 * ratio,
            end_bpm: 60.0 * ratio,
        },
        source: TempoSpan {
            start,
            end,
            start_bpm: 60.0,
            end_bpm: 60.0,
        },
        uniform: true,
    }
}

#[cfg(test)]
#[path = "warp_map_tests.rs"]
mod tests;
