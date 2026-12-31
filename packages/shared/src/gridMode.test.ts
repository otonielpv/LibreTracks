import { afterEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_GRID_SETTING,
  gridStepBeats,
  readStoredGridSetting,
  setGridSetting,
  type FixedGridValue,
  type GridSetting,
} from "./gridMode";
import { buildVisibleTimelineGrid, snapToTimelineGrid } from "./timelineMath";

afterEach(() => setGridSetting(DEFAULT_GRID_SETTING));

const fixed = (value: FixedGridValue, triplet = false): GridSetting => ({
  mode: "fixed",
  value,
  triplet,
});

describe("paso de la rejilla", () => {
  it("las figuras fijas en 4/4 y en 6/8", () => {
    expect(gridStepBeats(fixed("1/4"), 4, 4, 50)).toBe(1);
    expect(gridStepBeats(fixed("1/16"), 4, 4, 50)).toBe(0.25);
    expect(gridStepBeats(fixed("2bars"), 4, 4, 50)).toBe(8);
    expect(gridStepBeats(fixed("1/8"), 6, 8, 50)).toBe(1);
    expect(gridStepBeats(fixed("1bar"), 6, 8, 50)).toBe(6);
  });

  it("los tresillos son 2/3 del paso", () => {
    expect(gridStepBeats(fixed("1/8", true), 4, 4, 50)).toBeCloseTo(1 / 3);
  });

  it("un «off» guardado de antes vuelve a la rejilla de siempre", () => {
    const stored = JSON.stringify({ mode: "off", triplet: false });
    vi.stubGlobal("localStorage", { getItem: () => stored });
    try {
      expect(readStoredGridSetting()).toEqual(DEFAULT_GRID_SETTING);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("la adaptable se ensancha al alejar y se estrecha al acercar", () => {
    const narrow: GridSetting = { mode: "adaptive", width: "narrow", triplet: false };
    // Un tiempo a 100 px: caben dieciseisavos (25 px ≥ 12).
    expect(gridStepBeats(narrow, 4, 4, 100)).toBe(0.25);
    // A 10 px el tiempo no llega a 12: el compás (40 px).
    expect(gridStepBeats(narrow, 4, 4, 10)).toBe(4);
    // La media nunca baja del tiempo: es la de siempre.
    expect(gridStepBeats(DEFAULT_GRID_SETTING, 4, 4, 400)).toBe(1);
  });
});

describe("ajustar con la rejilla elegida", () => {
  // 120 BPM: un tiempo = 0,5 s; un compás = 2 s.
  const snap = (seconds: number) => snapToTimelineGrid(seconds, 120, "4/4", 5, 100);

  it("a 1/16 un clip cae en el dieciseisavo más cercano", () => {
    setGridSetting(fixed("1/16"));
    expect(snap(0.3)).toBeCloseTo(0.25);
    expect(snap(0.33)).toBeCloseTo(0.375);
  });

  it("a 1 compás cae en el compás", () => {
    setGridSetting(fixed("1bar"));
    expect(snap(3.1)).toBeCloseTo(4);
  });

  it("sigue los cambios de tempo de la canción", () => {
    setGridSetting(fixed("1bar"));
    // De 0 a 8 s a 120 (4 compases); desde el 8, a 60 (compás de 4 s).
    const regions = [
      { startSeconds: 0, endSeconds: 8, bpm: 120, timeSignature: "4/4" },
      { startSeconds: 8, endSeconds: 40, bpm: 60, timeSignature: "4/4" },
    ];
    expect(snapToTimelineGrid(13.5, 120, "4/4", 5, 100, regions)).toBeCloseTo(12);
    expect(snapToTimelineGrid(14.5, 120, "4/4", 5, 100, regions)).toBeCloseTo(16);
  });

  it("la rejilla dibuja las divisiones finas", () => {
    setGridSetting(fixed("1/16"));
    const grid = buildVisibleTimelineGrid({
      durationSeconds: 4,
      bpm: 120,
      timeSignature: "4/4",
      zoomLevel: 5,
      pixelsPerSecond: 200,
      viewportStartSeconds: 0,
      viewportEndSeconds: 2,
    });
    // Tres divisiones por tiempo: la cuarta es el propio tiempo.
    expect(grid.subdivisionsBetween?.(0, 0.5, 200)).toEqual([0.125, 0.25, 0.375]);
    // Demasiado juntas para distinguirse: ninguna.
    expect(grid.subdivisionsBetween?.(0, 0.5, 20)).toEqual([]);
    expect(grid.snapIntervalSeconds).toBeCloseTo(0.125);
  });

  it("la rejilla fina no se corta en sesiones largas", () => {
    setGridSetting(fixed("1/16"));
    const hours = 5 * 3600;
    const grid = buildVisibleTimelineGrid({
      durationSeconds: hours + 3600,
      bpm: 120,
      timeSignature: "4/4",
      zoomLevel: 5,
      pixelsPerSecond: 200,
      viewportStartSeconds: 0,
      viewportEndSeconds: hours + 3600,
    });
    const lines = grid.subdivisionsBetween?.(hours, hours + 1, 200) ?? [];
    expect(lines.map((seconds) => seconds - hours)).toEqual([
      0.125, 0.25, 0.375, 0.625, 0.75, 0.875,
    ]);
  });
});
