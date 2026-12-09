import { describe, expect, it, vi } from "vitest";

import { drawRulerMedleyLinks, drawRulerRegion } from "./drawBackground";
import type { SongRegionSummary } from "../desktopApi";

function createContextSpy() {
  const texts: string[] = [];
  const lines: Array<[number, number]> = [];
  let lastMove = 0;
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    rect: vi.fn(),
    roundRect: vi.fn(),
    clip: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    moveTo: vi.fn((x: number) => {
      lastMove = x;
    }),
    lineTo: vi.fn((x: number) => lines.push([lastMove, x])),
    fillText: vi.fn((text: string) => texts.push(text)),
    measureText: vi.fn((t: string) => ({ width: t.length * 6 })),
    set fillStyle(_v: string) {},
    set strokeStyle(_v: string) {},
    set lineWidth(_v: number) {},
    set font(_v: string) {},
    set textBaseline(_v: string) {},
  } as unknown as CanvasRenderingContext2D;
  return { ctx, texts, lines };
}

function region(overrides: Partial<SongRegionSummary>): SongRegionSummary {
  return {
    id: "r",
    name: "Canción",
    startSeconds: 0,
    endSeconds: 10,
    transposeSemitones: 0,
    key: null,
    warpEnabled: false,
    warpSourceBpm: null,
    master: { gain: 1.0 },
    compactColumnWidthRem: null,
    ...overrides,
  } as SongRegionSummary;
}

describe("medley en la regla", () => {
  it("pinta la etiqueta del medley en el bloque de la canción", () => {
    const { ctx, texts } = createContextSpy();
    drawRulerRegion(ctx, region({ medley: "Alabanza" }), 800, 0, 10, false);
    expect(texts).toContain("Medley: Alabanza");
  });

  it("no repite «Medley» si el nombre ya lo lleva", () => {
    const { ctx, texts } = createContextSpy();
    drawRulerRegion(ctx, region({ medley: "Medley" }), 800, 0, 10, false);
    expect(texts).toContain("Medley");
    expect(texts).not.toContain("Medley: Medley");
  });

  it("une las canciones del medley y deja fuera la que para", () => {
    const { ctx, lines } = createContextSpy();
    drawRulerMedleyLinks(
      ctx,
      [
        // Desordenadas a propósito: la costura depende del orden en el tiempo.
        region({ id: "c", startSeconds: 20, endSeconds: 30 }),
        region({ id: "a", startSeconds: 0, endSeconds: 10, medley: "M", flowsIntoNext: true }),
        region({ id: "b", startSeconds: 10, endSeconds: 20, medley: "M", flowsIntoNext: false }),
      ],
      800,
      0,
      10,
    );
    // Una sola unión: de a (0 s) al final de b (20 s), con 6 px de margen.
    expect(lines).toEqual([[6, 194]]);
  });

  it("no pinta nada sin medley", () => {
    const { ctx, lines } = createContextSpy();
    drawRulerMedleyLinks(
      ctx,
      [region({ id: "a" }), region({ id: "b", startSeconds: 10, endSeconds: 20 })],
      800,
      0,
      10,
    );
    expect(lines).toEqual([]);
    expect(ctx.roundRect).not.toHaveBeenCalled();
  });
});
