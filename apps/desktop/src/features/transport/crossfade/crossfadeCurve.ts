import type { CrossfadeCurve, CrossfadeShape, SongRegionSummary } from "@libretracks/shared/models";

/**
 * La ÚNICA copia TS de la curva del crossfade (solo para dibujar). La
 * definición es la del motor (`render/crossfade.h`, `crossfade_gains`) y la de
 * `docs/plans/crossfade-shape/00-DISENO.md` §3; el test de paridad compara con
 * la tabla de referencia.
 */
export type CrossfadeShapeValue = CrossfadeShape;

export const DEFAULT_SHAPE: CrossfadeShapeValue = { curve: "equalPower", crossing: 0.5 };

export const CROSSING_PRESETS = { early: 0.35, centre: 0.5, late: 0.65 } as const;

export const CROSSFADE_CURVES: readonly CrossfadeCurve[] = ["equalPower", "linear", "sCurve"];

export const MIN_CROSSING = 0.25;
export const MAX_CROSSING = 0.75;

/** La forma de la unión que abre `region` (la entrante); la de por defecto si no tiene. */
export function shapeOf(region: Pick<SongRegionSummary, "crossfadeShape"> | undefined): CrossfadeShapeValue {
  return region?.crossfadeShape ?? DEFAULT_SHAPE;
}

export function isDefaultShape(shape: CrossfadeShapeValue): boolean {
  return shape.curve === "equalPower" && Math.abs(shape.crossing - 0.5) < 1e-9;
}

export function clampCrossing(crossing: number): number {
  if (!Number.isFinite(crossing)) return 0.5;
  const clamped = Math.min(MAX_CROSSING, Math.max(MIN_CROSSING, crossing));
  return Math.round(clamped * 100) / 100;
}

/** Ganancia de la saliente y de la entrante en `x` (0 a 1 dentro de la ventana). */
export function crossfadeGainsAt(
  x: number,
  shape: CrossfadeShapeValue,
): { out: number; in: number } {
  const t = Math.min(1, Math.max(0, x));
  if (shape.curve === "equalPower" && shape.crossing === 0.5) {
    const angle = (t * Math.PI) / 2;
    return { out: Math.cos(angle), in: Math.sin(angle) };
  }
  const p = shape.crossing;
  const y = t < p ? (0.5 * t) / p : 0.5 + (0.5 * (t - p)) / (1 - p);
  if (shape.curve === "linear") return { out: 1 - y, in: y };
  const shaped = shape.curve === "sCurve" ? y * y * (3 - 2 * y) : y;
  const angle = (shaped * Math.PI) / 2;
  return { out: Math.cos(angle), in: Math.sin(angle) };
}

/** Las dos curvas como trazos SVG («M… L…») en un viewBox de 0 a 100: `y = 100 − ganancia·100`. */
export function crossfadeCurvePaths(
  shape: CrossfadeShapeValue = DEFAULT_SHAPE,
  steps = 24,
): { outgoing: string; incoming: string } {
  const outgoing: string[] = [];
  const incoming: string[] = [];
  for (let step = 0; step <= steps; step += 1) {
    const x = step / steps;
    const gains = crossfadeGainsAt(x, shape);
    outgoing.push(`${(x * 100).toFixed(2)},${(100 - gains.out * 100).toFixed(2)}`);
    incoming.push(`${(x * 100).toFixed(2)},${(100 - gains.in * 100).toFixed(2)}`);
  }
  return { outgoing: `M${outgoing.join(" L")}`, incoming: `M${incoming.join(" L")}` };
}

/** Clave estable de la forma (para saber si cambió sin comparar objetos). */
export function shapeKey(shape: CrossfadeShapeValue): string {
  return `${shape.curve}:${shape.crossing.toFixed(2)}`;
}
