import type { CrossfadeShape, SectionMarkerSummary, SongRegionSummary, SongView } from "@libretracks/shared/models";
import { getEffectiveBpmAt } from "@libretracks/shared/models";
import { isDefaultShape } from "./crossfadeCurve";
import { crossfadeShapePreview } from "./crossfadeShapePreview";

/**
 * Cálculos puros del crossfade con solape (plan crossfade, paso 09): ventanas,
 * topes y avisos. Sin React ni canvas: los usan el menú, el dibujo del timeline
 * y los tests.
 */

/** Tope del crossfade (D2; el mismo que valida el backend). */
export const MAX_CROSSFADE_SECONDS = 30;
/** Mínimo de un crossfade (D2). */
export const MIN_CROSSFADE_SECONDS = 0.5;
/** Diferencia de tempo (relativa) a partir de la cual se avisa (D8). */
export const TEMPO_MISMATCH_RATIO = 0.08;

export type CrossfadeWindow = {
  outgoingId: string;
  incomingId: string;
  startSeconds: number;
  endSeconds: number;
  seconds: number;
  /** Forma de la unión (la de la entrante); sin ella, la de por defecto. */
  shape?: CrossfadeShape;
};

function byStart(regions: readonly SongRegionSummary[]): SongRegionSummary[] {
  return [...regions].sort((a, b) => a.startSeconds - b.startSeconds);
}

/** La canción anterior a `region` por posición, o null. */
export function previousSong(
  region: SongRegionSummary,
  regions: readonly SongRegionSummary[],
): SongRegionSummary | null {
  const ordered = byStart(regions);
  const index = ordered.findIndex((other) => other.id === region.id);
  return index > 0 ? ordered[index - 1] : null;
}

/**
 * Tope de un crossfade entre `outgoing` e `incoming` (D2): 30 s y la mitad de
 * la canción más corta. 0 si las dos no pueden hacerlo (más cortas que 1 s).
 */
export function maxCrossfadeSeconds(
  outgoing: Pick<SongRegionSummary, "startSeconds" | "endSeconds">,
  incoming: Pick<SongRegionSummary, "startSeconds" | "endSeconds">,
): number {
  const shortest = Math.min(
    outgoing.endSeconds - outgoing.startSeconds,
    incoming.endSeconds - incoming.startSeconds,
  );
  const max = Math.min(MAX_CROSSFADE_SECONDS, shortest / 2);
  return max >= MIN_CROSSFADE_SECONDS ? Math.floor(max * 100) / 100 : 0;
}

/**
 * Hasta dónde puede arrastrarse `region` hacia la izquierda en la DAW: el final
 * de la anterior menos el tope del crossfade. Soltarla encima lo crea (si no
 * eran del mismo medley, pasan a serlo; ver `plan_song_move` en el backend).
 * Ese tope (≤ ½ de la más corta) nunca llega al centro de la anterior, así que
 * no choca con el umbral de reordenar.
 */
export function songMoveMinStart(
  region: SongRegionSummary,
  regions: readonly SongRegionSummary[],
): number {
  const outgoing = previousSong(region, regions);
  if (!outgoing) return 0;
  return outgoing.endSeconds - maxCrossfadeSeconds(outgoing, region);
}

/**
 * Ajusta lo escrito al rango válido: 0 = quitar; por debajo del mínimo sube al
 * mínimo; por encima del tope baja al tope.
 */
export function clampCrossfadeSeconds(seconds: number, max: number): number {
  if (!Number.isFinite(seconds) || seconds <= 0 || max <= 0) return 0;
  return Math.min(Math.max(seconds, MIN_CROSSFADE_SECONDS), max);
}

/** Las ventanas de crossfade de la sesión, en la forma de trabajo (solapada). */
export function crossfadeWindows(regions: readonly SongRegionSummary[]): CrossfadeWindow[] {
  const ordered = byStart(regions);
  const windows: CrossfadeWindow[] = [];
  for (let index = 1; index < ordered.length; index += 1) {
    const incoming = ordered[index];
    const outgoing = ordered[index - 1];
    const seconds = incoming.crossfadeSeconds ?? 0;
    if (!(seconds > 0) || !outgoing.flowsIntoNext) continue;
    windows.push({
      outgoingId: outgoing.id,
      incomingId: incoming.id,
      startSeconds: incoming.startSeconds,
      endSeconds: incoming.startSeconds + seconds,
      seconds,
      shape: crossfadeShapePreview(incoming.id) ?? incoming.crossfadeShape,
    });
  }
  return windows;
}

/** Rectángulo de una ventana en pantalla (x, ancho), o null si queda fuera. */
export function crossfadeWindowRect(
  window: Pick<CrossfadeWindow, "startSeconds" | "endSeconds">,
  cameraX: number,
  pixelsPerSecond: number,
  viewportWidth: number,
): { left: number; width: number } | null {
  // cameraX está en píxeles (como en secondsToScreenX), no en segundos.
  const left = window.startSeconds * pixelsPerSecond - cameraX;
  const width = (window.endSeconds - window.startSeconds) * pixelsPerSecond;
  if (width <= 0 || left + width < 0 || left > viewportWidth) return null;
  return { left, width };
}

/**
 * Aviso de tempo (D8): el BPM efectivo de la entrante en su inicio difiere más
 * de un 8 % del de la saliente justo antes. Con el mapa de tempo global, la
 * saliente cuenta hasta el instante anterior al inicio de la entrante. Rampas y
 * velocidad (warp) entran porque se lee el BPM efectivo, no el escrito.
 */
export function tempoMismatch(
  song: SongView | null | undefined,
  incoming: Pick<SongRegionSummary, "startSeconds">,
): { outgoingBpm: number; incomingBpm: number } | null {
  if (!song) return null;
  const outgoingBpm = getEffectiveBpmAt(song, incoming.startSeconds - 0.01);
  const incomingBpm = getEffectiveBpmAt(song, incoming.startSeconds);
  if (!(outgoingBpm > 0) || !(incomingBpm > 0)) return null;
  return Math.abs(incomingBpm - outgoingBpm) / outgoingBpm > TEMPO_MISMATCH_RATIO
    ? { outgoingBpm, incomingBpm }
    : null;
}

/**
 * Marcas de sección de la saliente que quedarían dentro de una ventana de
 * `seconds` (D9). Solo es exacto ANTES de solapar (cuando todavía son de la
 * saliente): al solapar, las de la ventana pasan a ser de la entrante.
 */
export function outgoingMarkersInWindow(
  outgoing: Pick<SongRegionSummary, "startSeconds" | "endSeconds">,
  markers: readonly SectionMarkerSummary[],
  seconds: number,
): SectionMarkerSummary[] {
  const windowStart = outgoing.endSeconds - seconds;
  return markers.filter(
    (marker) =>
      marker.startSeconds >= windowStart - 1e-6 &&
      marker.startSeconds < outgoing.endSeconds - 1e-6 &&
      marker.startSeconds >= outgoing.startSeconds - 1e-6,
  );
}

/** ¿La ventana es más larga que la última sección de la saliente? */
export function windowLongerThanFinalSection(
  outgoing: Pick<SongRegionSummary, "startSeconds" | "endSeconds">,
  markers: readonly SectionMarkerSummary[],
  seconds: number,
): boolean {
  const inside = markers.filter(
    (marker) =>
      marker.startSeconds >= outgoing.startSeconds - 1e-6 &&
      marker.startSeconds < outgoing.endSeconds - 1e-6,
  );
  if (inside.length === 0) return false;
  const lastStart = Math.max(...inside.map((marker) => marker.startSeconds));
  return outgoing.endSeconds - lastStart < seconds - 1e-6;
}

export type CrossfadeWarning =
  | { kind: "tempo"; outgoingBpm: number; incomingBpm: number }
  | { kind: "markers"; count: number }
  | { kind: "finalSection" };

/** Todos los avisos informativos de un crossfade (nunca bloquean). */
export function crossfadeWarnings(
  song: SongView | null | undefined,
  outgoing: SongRegionSummary,
  incoming: SongRegionSummary,
  seconds: number,
  markers: readonly SectionMarkerSummary[],
): CrossfadeWarning[] {
  const warnings: CrossfadeWarning[] = [];
  const mismatch = tempoMismatch(song, incoming);
  if (mismatch) warnings.push({ kind: "tempo", ...mismatch });
  const inWindow = outgoingMarkersInWindow(outgoing, markers, seconds);
  if (inWindow.length > 0) warnings.push({ kind: "markers", count: inWindow.length });
  if (windowLongerThanFinalSection(outgoing, markers, seconds)) {
    warnings.push({ kind: "finalSection" });
  }
  return warnings;
}

/** «4», «2.5», «0.75»: los segundos de un crossfade, sin ceros de más. */
export function formatCrossfadeSeconds(seconds: number): string {
  return Number.isInteger(seconds) ? String(seconds) : seconds.toFixed(2).replace(/0$/, "");
}

/**
 * Sufijo del indicador de unión en Setlist, Live y Compacta: « · Crossfade 4 s»
 * si la entrante tiene crossfade, vacío si no.
 */
export function crossfadeLinkSuffix(
  t: (key: string, options?: Record<string, unknown>) => string,
  incoming: Pick<SongRegionSummary, "crossfadeSeconds" | "crossfadeShape"> | null | undefined,
): string {
  const seconds = incoming?.crossfadeSeconds ?? 0;
  if (!(seconds > 0)) return "";
  const text = formatCrossfadeSeconds(seconds);
  const shape = incoming?.crossfadeShape;
  if (shape && !isDefaultShape(shape)) {
    const parts: string[] = [];
    if (shape.curve !== "equalPower") {
      parts.push(
        t(
          shape.curve === "linear"
            ? "transport.menu.crossfadeCurveLinear"
            : "transport.menu.crossfadeCurveSCurve",
        ).toLowerCase(),
      );
    }
    if (Math.abs(shape.crossing - 0.5) > 0.005) {
      parts.push(
        t(
          shape.crossing < 0.5
            ? "transport.menu.crossfadeCrossingEarly"
            : "transport.menu.crossfadeCrossingLate",
        ).toLowerCase(),
      );
    }
    return ` · ${t("transport.medley.crossfadeBadgeShaped", { seconds: text, shape: parts.join(", ") })}`;
  }
  return ` · ${t("transport.medley.crossfadeBadge", { seconds: text })}`;
}
