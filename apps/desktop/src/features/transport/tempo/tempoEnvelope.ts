/**
 * El carril de automatización de tempo (vista principal), como la envolvente
 * de tempo de Ableton: una curva del tempo que SUENA con un punto por cambio.
 *
 * Cada canción (región) aporta su punto de arranque y los puntos de sus marcas
 * de tempo. Mover un punto cambia la velocidad del audio desde ahí (ver
 * `libretracks_core::tempo_automation`): un punto de velocidad (`sourceBpm`)
 * ya lo hace; una marca que solo describe la grabación se convierte al
 * editarla en el carril. Fuera de las canciones no hay curva: el audio no se
 * estira entre ellas.
 *
 * Todo en segundos de VISTA, como el resto del timeline. Módulo puro: lo usan
 * el dibujo del canvas y la capa de interacción, que así no se desalinean.
 */
import type { SongView, TempoMarkerSummary } from "@libretracks/shared/models";

import { songTempoPoints } from "../setlist/lanes/TempoLane";

export { TEMPO_TRACK_ID } from "../library/pendingAudioImports";

/** Márgenes de la curva dentro del carril: arriba la etiqueta del punto. */
export const TEMPO_ENVELOPE_PADDING_TOP = 14;
export const TEMPO_ENVELOPE_PADDING_BOTTOM = 14;
/** Radio de un punto y distancia a la que el puntero lo «coge». */
export const TEMPO_POINT_RADIUS = 4;
export const TEMPO_POINT_HIT_PX = 9;

export const TEMPO_MIN_BPM = 20;
export const TEMPO_MAX_BPM = 300;

export type TempoEnvelopePointKind = "regionStart" | "speed" | "describe";

export type TempoEnvelopePoint = {
  /** Estable entre renders: id de la marca o `start:<región>`. */
  key: string;
  kind: TempoEnvelopePointKind;
  seconds: number;
  bpm: number;
  /** Desliza hasta el punto siguiente (rampa). */
  ramp: boolean;
  regionId: string;
  regionStartSeconds: number;
  regionEndSeconds: number;
  marker: TempoMarkerSummary | null;
};

/** Un tramo de la curva: de `from` a `to` (o al final de la canción). */
export type TempoEnvelopeSegment = {
  fromSeconds: number;
  toSeconds: number;
  fromBpm: number;
  toBpm: number;
};

export type TempoEnvelopeRange = { low: number; high: number };

function sortedRegions(song: SongView) {
  return [...(song.regions ?? [])]
    .filter((region) => region.endSeconds > region.startSeconds)
    .sort((left, right) => left.startSeconds - right.startSeconds);
}

/** Los puntos del carril, canción por canción y en orden. */
export function tempoEnvelopePoints(song: SongView): TempoEnvelopePoint[] {
  const points: TempoEnvelopePoint[] = [];
  for (const region of sortedRegions(song)) {
    for (const point of songTempoPoints(song, region)) {
      const atStart = Math.abs(point.seconds - region.startSeconds) < 1e-3;
      const kind: TempoEnvelopePointKind =
        atStart || !point.marker
          ? "regionStart"
          : point.marker.sourceBpm != null
            ? "speed"
            : "describe";
      points.push({
        key: kind === "regionStart" ? `start:${region.id}` : (point.marker as TempoMarkerSummary).id,
        kind,
        seconds: point.seconds,
        bpm: point.bpm,
        ramp: point.ramp,
        regionId: region.id,
        regionStartSeconds: region.startSeconds,
        regionEndSeconds: region.endSeconds,
        marker: point.marker,
      });
    }
  }
  return points;
}

/** Los tramos de la curva: plano hasta el siguiente punto, o en rampa. */
export function tempoEnvelopeSegments(points: TempoEnvelopePoint[]): TempoEnvelopeSegment[] {
  const segments: TempoEnvelopeSegment[] = [];
  points.forEach((point, index) => {
    const next = points[index + 1];
    const sameRegion = next && next.regionId === point.regionId;
    const toSeconds = sameRegion ? next.seconds : point.regionEndSeconds;
    // El último punto con rampa llega al final de su canción al tempo con el
    // que arranca la siguiente.
    const toBpm = next && point.ramp ? next.bpm : point.bpm;
    if (toSeconds > point.seconds) {
      segments.push({ fromSeconds: point.seconds, toSeconds, fromBpm: point.bpm, toBpm });
    }
  });
  return segments;
}

/** Escala vertical: de 10 en 10, con aire alrededor de los tempos que hay y
 * al menos 40 BPM de alto para que mover un punto tenga recorrido. */
export function tempoEnvelopeRange(points: TempoEnvelopePoint[]): TempoEnvelopeRange {
  if (points.length === 0) return { low: 60, high: 180 };
  const bpms = points.map((point) => point.bpm);
  let low = Math.floor((Math.min(...bpms) - 20) / 10) * 10;
  let high = Math.ceil((Math.max(...bpms) + 20) / 10) * 10;
  if (high - low < 40) {
    const middle = (high + low) / 2;
    low = Math.floor((middle - 20) / 10) * 10;
    high = low + 40;
  }
  return {
    low: Math.max(TEMPO_MIN_BPM, low),
    high: Math.min(TEMPO_MAX_BPM, Math.max(high, low + 10)),
  };
}

export function bpmToLaneY(bpm: number, laneHeight: number, range: TempoEnvelopeRange): number {
  const top = TEMPO_ENVELOPE_PADDING_TOP;
  const bottom = laneHeight - TEMPO_ENVELOPE_PADDING_BOTTOM;
  const span = Math.max(1e-6, range.high - range.low);
  const clamped = Math.min(range.high, Math.max(range.low, bpm));
  return bottom - ((clamped - range.low) / span) * Math.max(1, bottom - top);
}

/** Inversa de `bpmToLaneY`, redondeada a centésimas y dentro de 20–300. */
export function laneYToBpm(y: number, laneHeight: number, range: TempoEnvelopeRange): number {
  const top = TEMPO_ENVELOPE_PADDING_TOP;
  const bottom = laneHeight - TEMPO_ENVELOPE_PADDING_BOTTOM;
  const fraction = (bottom - y) / Math.max(1, bottom - top);
  const bpm = range.low + fraction * (range.high - range.low);
  return clampTempo(Math.round(bpm * 100) / 100);
}

export function clampTempo(bpm: number): number {
  return Math.min(TEMPO_MAX_BPM, Math.max(TEMPO_MIN_BPM, bpm));
}

/** El tempo de la curva en ese instante (dentro de una canción), o null. */
export function tempoEnvelopeBpmAt(points: TempoEnvelopePoint[], seconds: number): number | null {
  const segments = tempoEnvelopeSegments(points);
  const segment = segments.find((item) => seconds >= item.fromSeconds && seconds < item.toSeconds);
  if (!segment) return null;
  const length = segment.toSeconds - segment.fromSeconds;
  const fraction = length > 0 ? (seconds - segment.fromSeconds) / length : 0;
  return segment.fromBpm + (segment.toBpm - segment.fromBpm) * fraction;
}

/** El punto bajo el puntero (x, y en píxeles del carril), el más cercano
 * dentro de `TEMPO_POINT_HIT_PX`. */
export function hitTempoEnvelopePoint(
  points: TempoEnvelopePoint[],
  x: number,
  y: number,
  secondsToX: (seconds: number) => number,
  laneHeight: number,
  range: TempoEnvelopeRange,
): TempoEnvelopePoint | null {
  let best: TempoEnvelopePoint | null = null;
  let bestDistance = TEMPO_POINT_HIT_PX;
  for (const point of points) {
    const dx = secondsToX(point.seconds) - x;
    const dy = bpmToLaneY(point.bpm, laneHeight, range) - y;
    const distance = Math.hypot(dx, dy);
    if (distance <= bestDistance) {
      best = point;
      bestDistance = distance;
    }
  }
  return best;
}

/** Hasta dónde puede moverse un punto: dentro de su canción y sin cruzar a
 * los vecinos (los arranques de canción no se mueven). */
export function tempoPointMoveBounds(
  points: TempoEnvelopePoint[],
  point: TempoEnvelopePoint,
): { min: number; max: number } {
  const index = points.findIndex((item) => item.key === point.key);
  const previous = points[index - 1];
  const next = points[index + 1];
  const gap = 0.01;
  const min =
    previous && previous.regionId === point.regionId
      ? previous.seconds + gap
      : point.regionStartSeconds + gap;
  const max =
    next && next.regionId === point.regionId ? next.seconds - gap : point.regionEndSeconds - gap;
  return { min, max: Math.max(min, max) };
}

export function formatTempoBpm(bpm: number): string {
  const rounded = Math.round(bpm * 100) / 100;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(rounded * 10 === Math.round(rounded * 10) ? 1 : 2);
}
