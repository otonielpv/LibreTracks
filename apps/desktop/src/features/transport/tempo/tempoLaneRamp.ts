import type { ContextMenuAction } from "../types";
import {
  formatTempoBpm,
  tempoEnvelopeSegments,
  type TempoEnvelopePoint,
} from "./tempoEnvelope";

/**
 * La rampa en el carril de tempo: desde un punto hasta el SIGUIENTE PUNTO DE
 * SU CANCIÓN (la regla, en cambio, encadena con la siguiente marca de toda la
 * sesión). Vale también para el arranque de la canción aunque no tenga marca:
 * el backend (`set_song_speed_ramp`) se la crea y convierte el destino en
 * punto de velocidad para que el audio deslice de verdad.
 */

/** El punto en el que acaba una rampa desde `point`, o null si es el último
 * de su canción. */
export function nextLanePoint(
  points: TempoEnvelopePoint[],
  point: TempoEnvelopePoint,
): TempoEnvelopePoint | null {
  const index = points.findIndex((item) => item.key === point.key);
  const next = index >= 0 ? points[index + 1] : undefined;
  return next && next.regionId === point.regionId ? next : null;
}

/** Si la rampa de este punto está puesta. Un arranque sin marca nunca la
 * tiene (lo que hereda es la rampa de la canción anterior, que no cruza). */
export function laneRampIsOn(point: TempoEnvelopePoint): boolean {
  return point.marker?.ramp === true;
}

/** El punto del que sale el tramo de la curva bajo `seconds`, si ese tramo
 * acaba en otro punto de la misma canción (donde una rampa tiene sentido). */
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
      ? t("transport.tempoLane.ramp", { from: formatTempoBpm(point.bpm), to: formatTempoBpm(next.bpm) })
      : t("transport.tempoLane.rampNoNext"),
    swatch: on ? "var(--lt-accent)" : undefined,
    disabled: !next && !on,
    onSelect: () => setRamp(point, !on),
  };
}
