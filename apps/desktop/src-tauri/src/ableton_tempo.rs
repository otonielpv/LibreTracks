//! La curva de tempo de un proyecto de Ableton (`.als`), pasada a LibreTracks.
//!
//! Ableton guarda las posiciones en TIEMPOS (beats) y la automatización de
//! tempo como puntos `(beat, bpm)` unidos en línea recta EN BEATS; dos puntos
//! en el mismo beat son un escalón. Aquí:
//!
//! - [`AbletonTempoMap::seconds_at`] pasa beats a segundos integrando esa
//!   curva, así que clips y marcas caen donde caen en Ableton;
//! - [`AbletonTempoMap::describing_markers`] da las marcas de tempo para un
//!   audio que NO se estira (clips sin warp): solo mueven la cuadrícula y el
//!   clic. Las rampas de LibreTracks son lineales en TIEMPO; para que el clic
//!   no se desfase al acabar una rampa de Ableton, esta se parte en trozos;
//! - [`AbletonTempoMap::speed_markers`] da las marcas de VELOCIDAD para un
//!   audio con warp (sigue al tempo, como en Ableton), en el tiempo de fuente
//!   `beat * 60 / grabado`.

/// Un punto de la curva: desde `beat`, `bpm` (en rampa hasta el siguiente).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempoPoint {
    pub beat: f64,
    pub bpm: f64,
}

/// Una marca de tempo ya en segundos, lista para el `Song`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImportedTempoMarker {
    pub start_seconds: f64,
    pub bpm: f64,
    /// Rampa lineal hasta la marca siguiente.
    pub ramp: bool,
    /// Marca de velocidad: el tempo GRABADO del audio desde aquí.
    pub source_bpm: Option<f64>,
}

/// Un tramo de la curva entre dos puntos: lineal en beats.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    b0: f64,
    b1: f64,
    t0: f64,
    t1: f64,
}

impl Segment {
    fn bpm_at(&self, beat: f64) -> f64 {
        if !self.b1.is_finite() || self.b1 <= self.b0 {
            return self.t0;
        }
        let f = ((beat - self.b0) / (self.b1 - self.b0)).clamp(0.0, 1.0);
        self.t0 + (self.t1 - self.t0) * f
    }

    /// Segundos de `b0` a `beat` (dentro del tramo).
    fn seconds_to(&self, beat: f64) -> f64 {
        let beats = beat - self.b0;
        if beats <= 0.0 {
            return 0.0;
        }
        let end_bpm = self.bpm_at(beat);
        if (end_bpm - self.t0).abs() < 1e-9 {
            return 60.0 * beats / self.t0;
        }
        // ∫ 60 / T(b) db con T lineal en b.
        60.0 * beats / (end_bpm - self.t0) * (end_bpm / self.t0).ln()
    }
}

const MIN_BPM: f64 = 20.0;
const MAX_BPM: f64 = 300.0;
/// Desfase máximo de beats que se acepta al aproximar una rampa de Ableton
/// (lineal en beats) con rampas de LibreTracks (lineales en tiempo).
const RAMP_BEAT_TOLERANCE: f64 = 0.002;

#[derive(Debug, Clone)]
pub struct AbletonTempoMap {
    /// Tramos desde el beat 0; el último no termina.
    segments: Vec<Segment>,
}

impl AbletonTempoMap {
    /// `points` en beats y en el orden en que los escribió Ableton (los de
    /// tiempo negativo, como el inicial en -63072000, dan el valor de antes
    /// de empezar). Sin puntos, el tempo fijo `fallback_bpm`.
    pub fn new(points: &[TempoPoint], fallback_bpm: f64) -> Self {
        let clamp = |bpm: f64| bpm.clamp(MIN_BPM, MAX_BPM);
        let mut points: Vec<TempoPoint> = points
            .iter()
            .copied()
            .filter(|point| point.beat.is_finite() && point.bpm.is_finite() && point.bpm > 0.0)
            .map(|point| TempoPoint {
                beat: point.beat,
                bpm: clamp(point.bpm),
            })
            .collect();
        // Orden estable: dos puntos en el mismo beat (un escalón) conservan
        // el suyo.
        points.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        if points.is_empty() {
            return Self {
                segments: vec![Segment {
                    b0: 0.0,
                    b1: f64::INFINITY,
                    t0: clamp(fallback_bpm),
                    t1: clamp(fallback_bpm),
                }],
            };
        }

        // El valor en el beat 0: interpolado si hay puntos a los dos lados.
        let at_zero = {
            let before = points.iter().rev().find(|point| point.beat <= 0.0);
            let after = points.iter().find(|point| point.beat > 0.0);
            match (before, after) {
                (Some(a), Some(b)) => {
                    let f = (0.0 - a.beat) / (b.beat - a.beat);
                    a.bpm + (b.bpm - a.bpm) * f
                }
                (Some(a), None) => a.bpm,
                (None, Some(b)) => b.bpm,
                (None, None) => clamp(fallback_bpm),
            }
        };
        let mut from_zero = vec![TempoPoint {
            beat: 0.0,
            bpm: at_zero,
        }];
        from_zero.extend(points.into_iter().filter(|point| point.beat > 0.0));

        let mut segments = Vec::new();
        for (index, point) in from_zero.iter().enumerate() {
            match from_zero.get(index + 1) {
                Some(next) if next.beat - point.beat > 1e-9 => segments.push(Segment {
                    b0: point.beat,
                    b1: next.beat,
                    t0: point.bpm,
                    t1: next.bpm,
                }),
                // Escalón: el punto siguiente, en el mismo beat, manda.
                Some(_) => {}
                None => segments.push(Segment {
                    b0: point.beat,
                    b1: f64::INFINITY,
                    t0: point.bpm,
                    t1: point.bpm,
                }),
            }
        }
        Self { segments }
    }

    /// Un solo tempo en todo el proyecto.
    pub fn is_constant(&self) -> bool {
        let first = self.segments[0].t0;
        self.segments
            .iter()
            .all(|segment| (segment.t0 - first).abs() < 1e-6 && (segment.t1 - first).abs() < 1e-6)
    }

    pub fn bpm_at(&self, beat: f64) -> f64 {
        self.segment_at(beat).bpm_at(beat.max(0.0))
    }

    fn segment_at(&self, beat: f64) -> &Segment {
        self.segments
            .iter()
            .rev()
            .find(|segment| segment.b0 <= beat)
            .unwrap_or(&self.segments[0])
    }

    /// Segundos desde el beat 0 (antes del 0, al tempo inicial).
    pub fn seconds_at(&self, beat: f64) -> f64 {
        if beat <= 0.0 {
            return 60.0 * beat / self.segments[0].t0;
        }
        let mut seconds = 0.0;
        for segment in &self.segments {
            if beat <= segment.b0 {
                break;
            }
            let end = beat.min(segment.b1);
            seconds += segment.seconds_to(end);
            if beat <= segment.b1 {
                break;
            }
        }
        seconds
    }

    /// Marcas de tempo que solo describen (audio sin warp), en segundos.
    pub fn describing_markers(&self) -> Vec<ImportedTempoMarker> {
        let mut markers = Vec::new();
        for segment in &self.segments {
            let ramp = segment.b1.is_finite() && (segment.t1 - segment.t0).abs() > 1e-6;
            if !ramp {
                push_marker(
                    &mut markers,
                    self.seconds_at(segment.b0),
                    segment.t0,
                    false,
                    None,
                );
                continue;
            }
            for (beat, bpm) in self.ramp_pieces(segment) {
                push_marker(&mut markers, self.seconds_at(beat), bpm, true, None);
            }
        }
        markers
    }

    /// Una rampa de Ableton en trozos de rampa lineal en tiempo, tantos como
    /// hagan falta para que el desfase de beats quede por debajo de la
    /// tolerancia. Devuelve el inicio de cada trozo.
    fn ramp_pieces(&self, segment: &Segment) -> Vec<(f64, f64)> {
        let duration = segment.seconds_to(segment.b1);
        let linear_beats = duration * (segment.t0 + segment.t1) / 120.0;
        let drift = (linear_beats - (segment.b1 - segment.b0)).abs();
        let pieces = ((drift / RAMP_BEAT_TOLERANCE).sqrt().ceil() as usize).clamp(1, 64);
        (0..pieces)
            .map(|index| {
                let beat = segment.b0 + (segment.b1 - segment.b0) * index as f64 / pieces as f64;
                (beat, segment.bpm_at(beat))
            })
            .collect()
    }

    /// Marcas de VELOCIDAD para audio con warp grabado a `recorded_bpm`, en
    /// tiempo de fuente (`beat * 60 / recorded_bpm`). La primera (el arranque
    /// de la canción) no lleva `source_bpm`: ese lo pone el warp de la región.
    pub fn speed_markers(&self, recorded_bpm: f64) -> Vec<ImportedTempoMarker> {
        let source_seconds = |beat: f64| beat * 60.0 / recorded_bpm;
        let mut markers = Vec::new();
        for segment in &self.segments {
            let ramp = segment.b1.is_finite() && (segment.t1 - segment.t0).abs() > 1e-6;
            let source_bpm = (segment.b0 > 1e-9).then_some(recorded_bpm);
            push_marker(
                &mut markers,
                source_seconds(segment.b0),
                segment.t0,
                ramp,
                source_bpm,
            );
        }
        markers
    }
}

/// Añade una marca salvo que repita la anterior (mismo tempo, sin rampa).
fn push_marker(
    markers: &mut Vec<ImportedTempoMarker>,
    start_seconds: f64,
    bpm: f64,
    ramp: bool,
    source_bpm: Option<f64>,
) {
    if let Some(last) = markers.last_mut() {
        if (last.start_seconds - start_seconds).abs() < 1e-6 {
            *last = ImportedTempoMarker {
                start_seconds,
                bpm,
                ramp,
                source_bpm,
            };
            return;
        }
        if !last.ramp && !ramp && (last.bpm - bpm).abs() < 1e-6 {
            return;
        }
    }
    markers.push(ImportedTempoMarker {
        start_seconds,
        bpm,
        ramp,
        source_bpm,
    });
}

/// El compás que Ableton guarda como un número en la automatización del
/// máster: `99 · log2(denominador) + (numerador − 1)` (201 = 4/4).
pub fn decode_ableton_time_signature(value: i64) -> Option<String> {
    if value < 0 {
        return None;
    }
    let exponent = value / 99;
    let numerator = value % 99 + 1;
    if !(0..=5).contains(&exponent) {
        return None;
    }
    Some(format!("{numerator}/{}", 1_i64 << exponent))
}

#[cfg(test)]
#[path = "ableton_tempo_tests.rs"]
mod tests;
