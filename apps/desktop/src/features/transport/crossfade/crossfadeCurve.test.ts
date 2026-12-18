import { describe, expect, it } from "vitest";

import {
  clampCrossing,
  crossfadeCurvePaths,
  crossfadeGainsAt,
  DEFAULT_SHAPE,
  shapeOf,
  type CrossfadeShapeValue,
} from "./crossfadeCurve";

// Tabla de referencia de docs/plans/crossfade-shape/00-DISENO.md §3 (la misma
// que comprueba el motor C++): out/in en x = 0, .25, .35, .5, .65, .75, 1.
const XS = [0, 0.25, 0.35, 0.5, 0.65, 0.75, 1];
const TABLE: Array<[CrossfadeShapeValue["curve"], number, number[], number[]]> = [
  ["equalPower", 0.5, [1, 0.92388, 0.85264, 0.707107, 0.522499, 0.382683, 0], [0, 0.382683, 0.522499, 0.707107, 0.85264, 0.92388, 1]],
  ["equalPower", 0.35, [1, 0.846724, 0.707107, 0.568065, 0.410413, 0.297503, 0], [0, 0.532032, 0.707107, 0.822984, 0.9119, 0.954721, 1]],
  ["equalPower", 0.65, [1, 0.954721, 0.9119, 0.822984, 0.707107, 0.532032, 0], [0, 0.297503, 0.410413, 0.568065, 0.707107, 0.846724, 1]],
  ["linear", 0.5, [1, 0.75, 0.65, 0.5, 0.35, 0.25, 0], [0, 0.25, 0.35, 0.5, 0.65, 0.75, 1]],
  ["linear", 0.35, [1, 0.642857, 0.5, 0.384615, 0.269231, 0.192308, 0], [0, 0.357143, 0.5, 0.615385, 0.730769, 0.807692, 1]],
  ["linear", 0.65, [1, 0.807692, 0.730769, 0.615385, 0.5, 0.357143, 0], [0, 0.192308, 0.269231, 0.384615, 0.5, 0.642857, 1]],
  ["sCurve", 0.5, [1, 0.970031, 0.903653, 0.707107, 0.428265, 0.24298, 0], [0, 0.24298, 0.428265, 0.707107, 0.903653, 0.970031, 1]],
  ["sCurve", 0.35, [1, 0.896957, 0.707107, 0.495452, 0.276615, 0.151348, 0], [0, 0.442118, 0.707107, 0.868635, 0.960981, 0.988481, 1]],
  ["sCurve", 0.65, [1, 0.988481, 0.960981, 0.868635, 0.707107, 0.442118, 0], [0, 0.151348, 0.276615, 0.495452, 0.707107, 0.896957, 1]],
];

describe("crossfadeCurve", () => {
  it.each(TABLE)("matches the engine table for %s at crossing %s", (curve, crossing, outs, ins) => {
    XS.forEach((x, index) => {
      const gains = crossfadeGainsAt(x, { curve, crossing });
      expect(Math.abs(gains.out - outs[index])).toBeLessThan(1e-6);
      expect(Math.abs(gains.in - ins[index])).toBeLessThan(1e-6);
    });
  });

  it("clamps the crossing to 0.25..0.75 and rounds to 0.01", () => {
    expect(clampCrossing(9)).toBe(0.75);
    expect(clampCrossing(-1)).toBe(0.25);
    expect(clampCrossing(Number.NaN)).toBe(0.5);
    expect(clampCrossing(0.3549)).toBe(0.35);
  });

  it("draws both curves from the real gains and defaults to equal power", () => {
    expect(shapeOf(undefined)).toBe(DEFAULT_SHAPE);
    const { outgoing, incoming } = crossfadeCurvePaths({ curve: "linear", crossing: 0.5 }, 4);
    expect(outgoing).toBe("M0.00,0.00 L25.00,25.00 L50.00,50.00 L75.00,75.00 L100.00,100.00");
    expect(incoming).toBe("M0.00,100.00 L25.00,75.00 L50.00,50.00 L75.00,25.00 L100.00,0.00");
  });
});
