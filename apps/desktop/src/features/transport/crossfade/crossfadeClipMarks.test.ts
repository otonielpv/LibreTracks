import { describe, expect, it } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";
import {
  crossfadeClipMarks,
  crossfadeOverlapMarks,
  crossfadeScreenWindows,
  incomingGain,
  outgoingGain,
} from "./crossfadeClipMarks";

const region = (id: string, start: number, end: number, extra: Partial<SongRegionSummary> = {}) =>
  ({ id, name: id, startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

const band = { top: 0, bottom: 100 };

describe("curva de potencia constante", () => {
  it("coseno y seno en los extremos y en el cruce", () => {
    expect(outgoingGain(0)).toBeCloseTo(1);
    expect(outgoingGain(1)).toBeCloseTo(0);
    expect(incomingGain(0)).toBeCloseTo(0);
    expect(incomingGain(1)).toBeCloseTo(1);
    expect(outgoingGain(0.5)).toBeCloseTo(Math.SQRT1_2);
    expect(incomingGain(0.5)).toBeCloseTo(Math.SQRT1_2);
  });

  it("potencia constante: out² + in² = 1 en todo el recorrido", () => {
    for (let t = 0; t <= 1; t += 0.05) {
      expect(outgoingGain(t) ** 2 + incomingGain(t) ** 2).toBeCloseTo(1);
    }
  });
});

describe("crossfadeClipMarks (X sobre un clip)", () => {
  it("la saliente baja de arriba a abajo y la entrante sube, con la forma de la curva", () => {
    const marks = crossfadeClipMarks({ left: 100, right: 200 }, { left: 0, right: 300 }, band, 4);
    expect(marks).not.toBeNull();
    const { outgoing, incoming } = marks!;
    expect(outgoing).toHaveLength(5);
    // Inicio de la ventana: saliente arriba (y=0), entrante abajo (y=100).
    expect(outgoing[0]).toEqual({ x: 100, y: 0 });
    expect(incoming[0].y).toBeCloseTo(100);
    // Final de la ventana: al revés.
    expect(outgoing[4].y).toBeCloseTo(100);
    expect(incoming[4].y).toBeCloseTo(0);
    // Punto medio: ambas curvas se cruzan (cos = sin en t=0.5).
    expect(outgoing[2].x).toBeCloseTo(150);
    expect(outgoing[2].y).toBeCloseTo(incoming[2].y);
    // No es recta: en t=0.25 la saliente ya no está en 25 % sino en cos(pi/8).
    const quarterY = 100 - Math.cos(Math.PI / 8) * 100;
    expect(outgoing[1].y).toBeCloseTo(quarterY);
  });

  it("solo pinta el tramo donde el clip cae dentro de la ventana", () => {
    const marks = crossfadeClipMarks({ left: 100, right: 200 }, { left: 150, right: 400 }, band, 4);
    expect(marks!.outgoing[0].x).toBe(150);
    expect(marks!.outgoing[4].x).toBe(200);
  });

  it("un clip que contiene la ventana entera dibuja la X completa", () => {
    const marks = crossfadeClipMarks({ left: 100, right: 200 }, { left: 0, right: 1000 }, band, 4);
    expect(marks!.outgoing[0].x).toBe(100);
    expect(marks!.outgoing[4].x).toBe(200);
  });

  it("sin solape con la ventana no pinta nada", () => {
    expect(crossfadeClipMarks({ left: 100, right: 200 }, { left: 200, right: 300 }, band)).toBeNull();
    expect(crossfadeClipMarks({ left: 100, right: 200 }, { left: 0, right: 90 }, band)).toBeNull();
  });

  it("ventana de ancho cero no pinta nada", () => {
    expect(crossfadeClipMarks({ left: 100, right: 100 }, { left: 0, right: 300 }, band)).toBeNull();
  });

  it("sigue al zoom: el mismo tiempo se estira en píxeles", () => {
    const near = crossfadeClipMarks({ left: 100, right: 200 }, { left: 0, right: 1000 }, band, 2);
    const far = crossfadeClipMarks({ left: 100, right: 400 }, { left: 0, right: 1000 }, band, 2);
    expect(near!.outgoing[2].x - near!.outgoing[0].x).toBeCloseTo(100);
    expect(far!.outgoing[2].x - far!.outgoing[0].x).toBeCloseTo(300);
  });
});

describe("crossfadeScreenWindows", () => {
  it("convierte la ventana a píxeles con cámara y zoom", () => {
    const regions = [region("a", 0, 40, { flowsIntoNext: true }), region("b", 36, 80, { crossfadeSeconds: 4 })];
    // Ventana [36, 40) s; a 10 px/s y cámara 0 → [360, 400).
    expect(crossfadeScreenWindows(regions, 0, 10, 1000)).toEqual([{ left: 360, right: 400 }]);
    // Con cámara 100 px → [260, 300).
    expect(crossfadeScreenWindows(regions, 100, 10, 1000)).toEqual([{ left: 260, right: 300 }]);
  });

  it("sin medley ni crossfade no devuelve ventanas", () => {
    expect(crossfadeScreenWindows([region("a", 0, 40), region("b", 40, 80)], 0, 10, 1000)).toEqual([]);
  });

  it("descarta las ventanas fuera de la vista", () => {
    const regions = [region("a", 0, 40, { flowsIntoNext: true }), region("b", 36, 80, { crossfadeSeconds: 4 })];
    expect(crossfadeScreenWindows(regions, 2000, 10, 1000)).toEqual([]);
  });
});

describe("crossfadeOverlapMarks (solape de dos clips de la misma pista)", () => {
  const win = { left: 100, right: 200 };

  it("dos clips que se solapan dentro de la ventana: X en su intersección con la ventana", () => {
    const overlaps = crossfadeOverlapMarks([win], [
      { left: 0, right: 150 },
      { left: 120, right: 400 },
    ]);
    expect(overlaps).toEqual([{ window: win, span: { left: 120, right: 150 } }]);
  });

  it("un clip solo en su pista, aunque caiga en la ventana, no lleva X", () => {
    expect(crossfadeOverlapMarks([win], [{ left: 100, right: 200 }])).toEqual([]);
    expect(crossfadeOverlapMarks([win], [])).toEqual([]);
  });

  it("solape fuera de la ventana no marca nada", () => {
    expect(
      crossfadeOverlapMarks([win], [
        { left: 0, right: 300 },
        { left: 250, right: 400 },
      ]),
    ).toEqual([]);
  });

  it("clips contiguos (uno termina donde empieza el otro) no se solapan", () => {
    expect(
      crossfadeOverlapMarks([win], [
        { left: 0, right: 150 },
        { left: 150, right: 400 },
      ]),
    ).toEqual([]);
  });

  it("el solape se recorta a la ventana cuando sobresale", () => {
    const overlaps = crossfadeOverlapMarks([win], [
      { left: 50, right: 300 },
      { left: 60, right: 260 },
    ]);
    expect(overlaps).toEqual([{ window: win, span: { left: 100, right: 200 } }]);
  });

  it("tres clips solapados por pares dan un solape por par", () => {
    const overlaps = crossfadeOverlapMarks([win], [
      { left: 100, right: 180 },
      { left: 120, right: 190 },
      { left: 150, right: 200 },
    ]);
    expect(overlaps.map((o) => o.span)).toEqual([
      { left: 120, right: 180 },
      { left: 150, right: 180 },
      { left: 150, right: 190 },
    ]);
  });

  it("sin ventanas no hay X", () => {
    expect(
      crossfadeOverlapMarks([], [
        { left: 0, right: 300 },
        { left: 100, right: 400 },
      ]),
    ).toEqual([]);
  });
});

describe("la forma del crossfade en los clips", () => {
  const band = { top: 0, bottom: 100 };
  const window = { left: 0, right: 100 };
  it("sin forma sigue el coseno de siempre", () => {
    const marks = crossfadeClipMarks(window, { left: 0, right: 100 }, band, 4)!;
    expect(marks.outgoing[2].y).toBeCloseTo(100 - Math.cos(Math.PI / 4) * 100, 6);
  });
  it("con forma lineal y cruce 0,35 las curvas cambian y se cruzan en el cruce", () => {
    const shaped = { ...window, shape: { curve: "linear" as const, crossing: 0.35 } };
    const marks = crossfadeClipMarks(shaped, { left: 0, right: 100 }, band, 100)!;
    expect(marks.outgoing[35].y).toBeCloseTo(50, 6);
    expect(marks.incoming[35].y).toBeCloseTo(50, 6);
    expect(marks.outgoing[50].y).not.toBeCloseTo(100 - Math.cos(Math.PI / 4) * 100, 3);
  });
});
