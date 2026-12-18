import type { SongRegionSummary } from "@libretracks/shared/models";

import { DEFAULT_SHAPE, shapeOf, type CrossfadeShapeValue } from "./crossfadeCurve";
import { MIN_CROSSFADE_SECONDS, maxCrossfadeSeconds, previousSong } from "./crossfadeWindows";

/** Margen del backend para «soltada justo en el borde» (`plan_song_move`). */
const EDGE_TOLERANCE_SECONDS = 1e-3;

/**
 * Qué pasará al soltar una canción arrastrada en la DAW con su inicio en
 * `startSeconds`. Refleja `plan_song_move` del backend (allí está la regla;
 * aquí solo se anticipa para la vista previa y el aviso):
 *
 * - `crossfade`: encima de la anterior de su medley → crossfade de `seconds`.
 * - `join`: encima de una anterior que NO es de su medley → se unen en un
 *   medley con ese crossfade.
 * - `glue`: al borde o montada menos del mínimo → quedan pegadas.
 * - `none`: no toca a la anterior.
 */
export type SongDropOutcome = {
  kind: "crossfade" | "join" | "glue" | "none";
  outgoing: SongRegionSummary | null;
  /** Segundos del crossfade resultante (0 si no hay). */
  seconds: number;
  /** El solape pedido pasaba del tope y se quedará en el tope. */
  atMax: boolean;
  /** La canción tenía crossfade con la anterior antes de moverla. */
  hadCrossfade: boolean;
  /** Forma con la que se dibuja la ventana: la de la unión si ya existía, la de por defecto si es nueva. */
  shape: CrossfadeShapeValue;
};

export function songDropOutcome(
  regions: readonly SongRegionSummary[],
  regionId: string,
  startSeconds: number,
): SongDropOutcome {
  const region = regions.find((entry) => entry.id === regionId);
  const outgoing = region ? previousSong(region, regions) : null;
  const none: SongDropOutcome = {
    kind: "none",
    outgoing,
    seconds: 0,
    atMax: false,
    hadCrossfade: false,
    shape: DEFAULT_SHAPE,
  };
  if (!region || !outgoing) return none;
  const hadCrossfade = (region.crossfadeSeconds ?? 0) > 0 && Boolean(outgoing.flowsIntoNext);
  const shape = hadCrossfade ? shapeOf(region) : DEFAULT_SHAPE;
  const overlap = outgoing.endSeconds - startSeconds;
  const max = maxCrossfadeSeconds(outgoing, region);
  const fits = overlap >= MIN_CROSSFADE_SECONDS && max >= MIN_CROSSFADE_SECONDS;
  const seconds = fits ? Math.round(Math.min(overlap, max) * 1000) / 1000 : 0;
  const atMax = fits && overlap > max + 1e-3;
  if (outgoing.flowsIntoNext && overlap > -EDGE_TOLERANCE_SECONDS) {
    return { kind: fits ? "crossfade" : "glue", outgoing, seconds, atMax, hadCrossfade, shape };
  }
  if (!outgoing.flowsIntoNext && fits) {
    return { kind: "join", outgoing, seconds, atMax, hadCrossfade, shape };
  }
  if (overlap > 0) return { kind: "glue", outgoing, seconds: 0, atMax: false, hadCrossfade, shape };
  return { ...none, hadCrossfade };
}
