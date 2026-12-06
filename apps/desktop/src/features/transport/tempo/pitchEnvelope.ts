/**
 * El carril de tono (vista DAW): la transposición que SUENA a lo largo de la
 * sesión, en escalones de semitonos. Cada canción aporta su arranque (su
 * transposición de siempre) y sus cambios de tono audibles; cada uno rige
 * hasta el siguiente. Subir un punto sube el audio desde ahí sin cambiar la
 * velocidad (ver `SongRegion::pitch_changes`).
 *
 * Todo en segundos de VISTA. Módulo puro: lo comparten el dibujo del canvas
 * y la capa que recibe el puntero.
 */
import type { SongRegionSummary, SongView } from "@libretracks/shared/models";

export { PITCH_TRACK_ID } from "../library/pendingAudioImports";

export const PITCH_MIN_SEMITONES = -12;
export const PITCH_MAX_SEMITONES = 12;
export const PITCH_PADDING_TOP = 12;
export const PITCH_PADDING_BOTTOM = 12;
export const PITCH_POINT_HIT_PX = 9;

export type PitchEnvelopePoint = {
  /** `start:<región>` o el id del cambio de tono. */
  key: string;
  kind: "regionStart" | "change";
  changeId: string | null;
  seconds: number;
  semitones: number;
  regionId: string;
  regionStartSeconds: number;
  regionEndSeconds: number;
  /** La escala original de la canción, para enseñar la que suena. */
  regionKey: string | null;
};

export type PitchEnvelopeSegment = { fromSeconds: number; toSeconds: number; semitones: number };

function sortedRegions(song: SongView): SongRegionSummary[] {
  return [...(song.regions ?? [])]
    .filter((region) => region.endSeconds > region.startSeconds)
    .sort((left, right) => left.startSeconds - right.startSeconds);
}

/** Los puntos del carril, canción por canción y en orden. */
export function pitchEnvelopePoints(song: SongView): PitchEnvelopePoint[] {
  const points: PitchEnvelopePoint[] = [];
  for (const region of sortedRegions(song)) {
    const base = {
      regionId: region.id,
      regionStartSeconds: region.startSeconds,
      regionEndSeconds: region.endSeconds,
      regionKey: region.key ?? null,
    };
    points.push({
      ...base,
      key: `start:${region.id}`,
      kind: "regionStart",
      changeId: null,
      seconds: region.startSeconds,
      semitones: region.transposeSemitones ?? 0,
    });
    for (const change of [...(region.pitchChanges ?? [])].sort((a, b) => a.startSeconds - b.startSeconds)) {
      if (change.startSeconds <= region.startSeconds || change.startSeconds >= region.endSeconds) continue;
      points.push({
        ...base,
        key: change.id,
        kind: "change",
        changeId: change.id,
        seconds: change.startSeconds,
        semitones: change.semitones,
      });
    }
  }
  return points;
}

/** Los escalones: cada punto rige hasta el siguiente de su canción. */
export function pitchEnvelopeSegments(points: PitchEnvelopePoint[]): PitchEnvelopeSegment[] {
  return points.map((point, index) => {
    const next = points[index + 1];
    const toSeconds = next && next.regionId === point.regionId ? next.seconds : point.regionEndSeconds;
    return { fromSeconds: point.seconds, toSeconds, semitones: point.semitones };
  });
}

export function clampSemitones(value: number): number {
  return Math.min(PITCH_MAX_SEMITONES, Math.max(PITCH_MIN_SEMITONES, Math.round(value)));
}

export function semitonesToLaneY(semitones: number, laneHeight: number): number {
  const top = PITCH_PADDING_TOP;
  const bottom = laneHeight - PITCH_PADDING_BOTTOM;
  const span = PITCH_MAX_SEMITONES - PITCH_MIN_SEMITONES;
  return bottom - ((clampSemitones(semitones) - PITCH_MIN_SEMITONES) / span) * Math.max(1, bottom - top);
}

/** Inversa de `semitonesToLaneY`, redondeada al semitono. */
export function laneYToSemitones(y: number, laneHeight: number): number {
  const top = PITCH_PADDING_TOP;
  const bottom = laneHeight - PITCH_PADDING_BOTTOM;
  const span = PITCH_MAX_SEMITONES - PITCH_MIN_SEMITONES;
  const fraction = (bottom - y) / Math.max(1, bottom - top);
  return clampSemitones(PITCH_MIN_SEMITONES + fraction * span);
}

/** La transposición que suena en ese instante, o null fuera de las canciones. */
export function pitchEnvelopeAt(points: PitchEnvelopePoint[], seconds: number): number | null {
  const segment = pitchEnvelopeSegments(points).find(
    (item) => seconds >= item.fromSeconds && seconds < item.toSeconds,
  );
  return segment ? segment.semitones : null;
}

export function hitPitchEnvelopePoint(
  points: PitchEnvelopePoint[],
  x: number,
  y: number,
  secondsToX: (seconds: number) => number,
  laneHeight: number,
): PitchEnvelopePoint | null {
  let best: PitchEnvelopePoint | null = null;
  let bestDistance = PITCH_POINT_HIT_PX;
  for (const point of points) {
    const distance = Math.hypot(secondsToX(point.seconds) - x, semitonesToLaneY(point.semitones, laneHeight) - y);
    if (distance <= bestDistance) {
      best = point;
      bestDistance = distance;
    }
  }
  return best;
}

/** Hasta dónde se mueve un cambio: entre sus vecinos y dentro de su canción. */
export function pitchPointMoveBounds(
  points: PitchEnvelopePoint[],
  point: PitchEnvelopePoint,
): { min: number; max: number } {
  const index = points.findIndex((item) => item.key === point.key);
  const previous = points[index - 1];
  const next = points[index + 1];
  const gap = 0.01;
  const min = previous && previous.regionId === point.regionId ? previous.seconds + gap : point.regionStartSeconds + gap;
  const max = next && next.regionId === point.regionId ? next.seconds - gap : point.regionEndSeconds - gap;
  return { min, max: Math.max(min, max) };
}

/** «+2», «-3», «0». */
export function formatSemitoneLabel(semitones: number): string {
  return semitones > 0 ? `+${semitones}` : String(semitones);
}
