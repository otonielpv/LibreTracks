import type { SongRegionSummary, TransportSnapshot } from "@libretracks/shared/models";

import type { CrossfadeCurve } from "@libretracks/shared/models";

import { setSongCrossfadeShape, setSongJunction } from "../desktopApi";
import { MIN_CROSSFADE_SECONDS, maxCrossfadeSeconds, previousSong } from "./crossfadeWindows";

/**
 * La unión entre dos canciones seguidas (vista Setlist): qué pasa al acabar la
 * saliente. «stop» = transición global (corte o fade, pausa/vamp); «medley» =
 * sigue de corrido; «crossfade» = sigue solapándose `seconds`. Crossfade
 * implica medley (el motor solo enlaza canciones del mismo medley).
 */
export type JunctionMode = "stop" | "medley" | "crossfade";

export type Junction = {
  outgoing: SongRegionSummary;
  incoming: SongRegionSummary;
  mode: JunctionMode;
  seconds: number;
  /** Tope del crossfade en esta unión (0 = no cabe). */
  maxSeconds: number;
};

export function junctionBefore(
  regions: readonly SongRegionSummary[],
  incomingId: string,
): Junction | null {
  const incoming = regions.find((region) => region.id === incomingId);
  if (!incoming) return null;
  const outgoing = previousSong(incoming, regions);
  if (!outgoing) return null;
  const seconds = outgoing.flowsIntoNext ? incoming.crossfadeSeconds ?? 0 : 0;
  return {
    outgoing,
    incoming,
    mode: !outgoing.flowsIntoNext ? "stop" : seconds > 0 ? "crossfade" : "medley",
    seconds,
    maxSeconds: maxCrossfadeSeconds(outgoing, incoming),
  };
}

/** Lo que hay que pedir al backend (`set_song_junction`: pega, enlaza o parte
 * en un solo deshacer). null si no cambia nada. */
export type JunctionOp = { regionId: string; mode: JunctionMode; seconds: number | null };

export function planJunctionChange(
  junction: Junction,
  target: JunctionMode,
  seconds: number,
): JunctionOp | null {
  const regionId = junction.incoming.id;
  if (target !== "crossfade") {
    return junction.mode === target ? null : { regionId, mode: target, seconds: null };
  }
  if (junction.maxSeconds < MIN_CROSSFADE_SECONDS) return null;
  const value = Math.min(Math.max(seconds, MIN_CROSSFADE_SECONDS), junction.maxSeconds);
  if (junction.mode === "crossfade" && Math.abs(value - junction.seconds) < 1e-3) return null;
  return { regionId, mode: "crossfade", seconds: value };
}

export function runJunctionOp(op: JunctionOp): Promise<TransportSnapshot> {
  return setSongJunction(op.regionId, op.mode, op.seconds);
}

/** Cambia la curva y el cruce de la unión (un comando, un deshacer). */
export function runShapeOp(
  regionId: string,
  curve: CrossfadeCurve,
  crossing: number,
): Promise<TransportSnapshot> {
  return setSongCrossfadeShape(regionId, curve, crossing);
}
