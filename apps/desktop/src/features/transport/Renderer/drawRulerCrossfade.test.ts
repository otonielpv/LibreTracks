import { describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "../desktopApi";

import { drawRulerCrossfadeWindows } from "./drawBackground";

function spy() {
  const rects: number[][] = [];
  const texts: string[] = [];
  const points: number[][] = [];
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    rect: vi.fn((...a: number[]) => rects.push(a)),
    clip: vi.fn(),
    fillRect: vi.fn(),
    moveTo: vi.fn((...a: number[]) => points.push(a)),
    lineTo: vi.fn((...a: number[]) => points.push(a)),
    stroke: vi.fn(),
    closePath: vi.fn(),
    fill: vi.fn(),
    fillText: vi.fn((t: string) => texts.push(t)),
    set fillStyle(_v: string) {},
    set strokeStyle(_v: string) {},
    set lineWidth(_v: number) {},
    set font(_v: string) {},
    set textBaseline(_v: string) {},
    set textAlign(_v: string) {},
  } as unknown as CanvasRenderingContext2D;
  return { ctx, rects, texts, points };
}

const region = (id: string, start: number, end: number, extra: Partial<SongRegionSummary> = {}) =>
  ({ id, name: id, startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

describe("ventana de crossfade en la regla", () => {
  it("pinta la franja de la ventana para regiones solapadas", () => {
    const { ctx, rects, texts } = spy();
    drawRulerCrossfadeWindows(
      ctx,
      [region("a", 0, 40, { flowsIntoNext: true }), region("b", 36, 80, { crossfadeSeconds: 4 })],
      1000,
      0,
      10,
    );
    expect(rects).toHaveLength(1);
    expect(rects[0][0]).toBe(360);
    expect(rects[0][2]).toBe(40);
    expect(texts).toEqual([]);
  });

  it("sin crossfade no pinta nada", () => {
    const { ctx, rects } = spy();
    drawRulerCrossfadeWindows(ctx, [region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 80)], 1000, 0, 10);
    expect(rects).toHaveLength(0);
  });

  it("dibuja las curvas reales de la forma, no dos diagonales rectas", () => {
    const draw = (shape?: SongRegionSummary["crossfadeShape"]) => {
      const { ctx, points } = spy();
      drawRulerCrossfadeWindows(
        ctx,
        [
          region("a", 0, 40, { flowsIntoNext: true }),
          region("b", 36, 80, { crossfadeSeconds: 4, ...(shape ? { crossfadeShape: shape } : {}) }),
        ],
        1000,
        0,
        10,
      );
      return points;
    };
    const diagonal = (points: number[][]) => {
      // En la curva de potencia igual, el punto medio de la saliente NO está
      // sobre la diagonal recta (cos(pi/4) = 0,707 frente a 0,5).
      const mid = points.find((point) => Math.abs(point[0] - 380) < 1e-6);
      return mid ? mid[1] : NaN;
    };
    const equalPower = diagonal(draw());
    const linear = diagonal(draw({ curve: "linear", crossing: 0.5 }));
    expect(Number.isNaN(equalPower)).toBe(false);
    expect(equalPower).not.toBeCloseTo(linear, 1);
  });
});
