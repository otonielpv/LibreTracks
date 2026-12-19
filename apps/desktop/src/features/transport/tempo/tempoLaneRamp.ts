import type { ContextMenuAction } from "../types";
import {
  formatTempoBpm,
  tempoEnvelopeSegments,
  type TempoEnvelopePoint,
} from "./tempoEnvelope";

/**
 * La rampa en el carril de tempo: desde un punto hasta el SIGUIENTE PUNTO DE
 * SU CANCIÓN; desde el último, hasta el tempo con el que arranca la canción
 * siguiente, al que llega justo al final de esta (el audio del final acelera
 * o frena hacia ella). Vale también para el arranque de la canción aunque no
 * tenga marca: el backend (`set_song_speed_ramp`) se la crea y convierte el
 * destino en punto de velocidad para que el audio deslice de verdad.
 */

/** El punto en el que acaba una rampa desde `point` (`crosses`: el arranque
 * de la canción siguiente), o null si no hay ninguno después. */
export function nextLanePoint(
  points: TempoEnvelopePoint[],
  point: TempoEnvelopePoint,
): { point: TempoEnvelopePoint; crosses: boolean } | null {
  const index = points.findIndex((item) => item.key === point.key);
  const next = index >= 0 ? points[index + 1] : undefined;
  return next ? { point: next, crosses: next.regionId !== point.regionId } : null;
}

/** Si la rampa de este punto está puesta. Un arranque sin marca nunca la
 * tiene (lo que hereda es la rampa de la canción anterior, que no cruza). */
export function laneRampIsOn(point: TempoEnvelopePoint): boolean {
  return point.marker?.ramp === true;
}

/** El punto del que sale el tramo de la curva bajo `seconds`, si hay un
 * punto después (en su canción o el arranque de la siguiente). */
export function lanePointBeforeSeconds(
  points: TempoEnvelopePoint[],
  seconds: number,
): TempoEnvelopePoint | null {
  const segment = tempoEnvelopeSegments(points).find(
    (item) => seconds >= item.fromSeconds && seconds < item.toSeconds,
  );
  if (!segment) return null;
  const point = points.find((item) => Math.abs(item.seconds - segment.fromSeconds) < 1e-6) ?? null;
  return point && nextLanePoint(points, point) ? point : null;
}

/** «Rampa hasta el siguiente punto (A → B BPM)», marcada si ya lo está. */
export function tempoLaneRampItem(
  points: TempoEnvelopePoint[],
  point: TempoEnvelopePoint,
  t: (key: string, options?: Record<string, unknown>) => string,
  setRamp: (point: TempoEnvelopePoint, ramp: boolean) => Promise<void> | void,
): ContextMenuAction {
  const next = nextLanePoint(points, point);
  const on = laneRampIsOn(point);
  return {
    label: next
      ? t(next.crosses ? "transport.tempoLane.rampNextSong" : "transport.tempoLane.ramp", {
          from: formatTempoBpm(point.bpm),
          to: formatTempoBpm(next.point.bpm),
        })
      : t("transport.tempoLane.rampNoNext"),
    swatch: on ? "var(--lt-accent)" : undefined,
    disabled: !next && !on,
    onSelect: () => setRamp(point, !on),
  };
}
