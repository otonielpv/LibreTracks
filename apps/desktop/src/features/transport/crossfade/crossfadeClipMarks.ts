import type { SongRegionSummary } from "@libretracks/shared/models";
import type { CrossfadeShape } from "@libretracks/shared/models";
import { crossfadeGainsAt, shapeOf } from "./crossfadeCurve";
import { crossfadeWindowRect, crossfadeWindows } from "./crossfadeWindows";

/**
 * Geometría pura de la X de crossfade sobre los clips (estilo Reaper). Sin
 * canvas: la usan el dibujo del timeline y los tests. Todo en píxeles de
 * pantalla (como `secondsToScreenX`), así que sigue al zoom y al scroll.
 */

/** Tramo horizontal en píxeles de pantalla. */
export type ScreenSpan = { left: number; right: number; shape?: CrossfadeShape };

export type CurvePoint = { x: number; y: number };

export type CrossfadeClipMarks = {
  /** Saliente: baja de arriba a abajo siguiendo el coseno. */
  outgoing: CurvePoint[];
  /** Entrante: sube de abajo a arriba siguiendo el seno. */
  incoming: CurvePoint[];
};

/**
 * Ganancia de la saliente en t ∈ [0, 1] (0 = inicio de la ventana, 1 = final).
 * Coseno: out² + in² = 1 en todo el recorrido, potencia constante.
 */
export function outgoingGain(t: number): number {
  return Math.cos((Math.PI / 2) * t);
}

/** Ganancia de la entrante en t ∈ [0, 1]. Seno (par de `outgoingGain`). */
export function incomingGain(t: number): number {
  return Math.sin((Math.PI / 2) * t);
}

/**
 * Tramos en pantalla de cada ventana de crossfade visible (recorta con
 * `crossfadeWindowRect`, así que las fuera de la vista no se devuelven).
 */
export function crossfadeScreenWindows(
  regions: readonly SongRegionSummary[],
  cameraX: number,
  pixelsPerSecond: number,
  viewportWidth: number,
): ScreenSpan[] {
  const spans: ScreenSpan[] = [];
  for (const window of crossfadeWindows(regions)) {
    const rect = crossfadeWindowRect(window, cameraX, pixelsPerSecond, viewportWidth);
    if (rect) spans.push({ left: rect.left, right: rect.left + rect.width, shape: window.shape });
  }
  return spans;
}

/**
 * Puntos de la X dentro de un clip: solo el tramo donde el clip cae dentro de
 * la ventana (intersección). Fuera de la ventana, o si no hay solape, null.
 * `band` es la franja vertical donde se dibuja (top arriba, bottom abajo).
 */
export function crossfadeClipMarks(
  window: ScreenSpan,
  clip: ScreenSpan,
  band: { top: number; bottom: number },
  steps = 24,
): CrossfadeClipMarks | null {
  const windowWidth = window.right - window.left;
  if (!(windowWidth > 0)) return null;
  const x0 = Math.max(window.left, clip.left);
  const x1 = Math.min(window.right, clip.right);
  if (!(x1 > x0)) return null;

  const height = band.bottom - band.top;
  const segments = Math.max(1, Math.floor(steps));
  const shape = shapeOf({ crossfadeShape: window.shape });
  const outgoing: CurvePoint[] = [];
  const incoming: CurvePoint[] = [];
  for (let index = 0; index <= segments; index += 1) {
    const x = x0 + ((x1 - x0) * index) / segments;
    // t es lineal en x: la forma de la curva se conserva al recortar.
    const t = (x - window.left) / windowWidth;
    const gains = crossfadeGainsAt(t, shape);
    outgoing.push({ x, y: band.bottom - gains.out * height });
    incoming.push({ x, y: band.bottom - gains.in * height });
  }
  return { outgoing, incoming };
}

/** Solape de dos clips de una misma pista, recortado a una ventana de crossfade. */
export type CrossfadeOverlap = { window: ScreenSpan; span: ScreenSpan };

/**
 * X de crossfade (estilo Reaper): solo donde DOS clips de la MISMA pista se
 * solapan dentro de una ventana, en el tramo común a los dos clips y a la
 * ventana (clipA ∩ clipB ∩ ventana). Un clip solo, aunque caiga en la ventana,
 * no marca nada. `trackClips` son los clips de audio de una sola pista.
 */
export function crossfadeOverlapMarks(
  windows: readonly ScreenSpan[],
  trackClips: readonly ScreenSpan[],
): CrossfadeOverlap[] {
  if (windows.length === 0 || trackClips.length < 2) return [];
  const ordered = [...trackClips].sort((a, b) => a.left - b.left);
  const overlaps: CrossfadeOverlap[] = [];
  for (let i = 0; i < ordered.length; i += 1) {
    const a = ordered[i];
    for (let j = i + 1; j < ordered.length; j += 1) {
      const b = ordered[j];
      // Ordenados por inicio: si b ya empieza tras el final de a, los siguientes también.
      if (b.left >= a.right) break;
      const left = Math.max(a.left, b.left);
      const right = Math.min(a.right, b.right);
      if (!(right > left)) continue;
      for (const window of windows) {
        const l = Math.max(left, window.left);
        const r = Math.min(right, window.right);
        if (r > l) overlaps.push({ window, span: { left: l, right: r } });
      }
    }
  }
  return overlaps;
}
