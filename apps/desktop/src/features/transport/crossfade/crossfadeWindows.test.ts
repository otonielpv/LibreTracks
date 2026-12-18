import { describe, expect, it } from "vitest";
import type { SectionMarkerSummary, SongRegionSummary, SongView } from "@libretracks/shared/models";

import {
  clampCrossfadeSeconds,
  crossfadeWarnings,
  crossfadeWindowRect,
  crossfadeWindows,
  maxCrossfadeSeconds,
  outgoingMarkersInWindow,
  songMoveMinStart,
  tempoMismatch,
  windowLongerThanFinalSection,
} from "./crossfadeWindows";

const region = (
  id: string,
  start: number,
  end: number,
  extra: Partial<SongRegionSummary> = {},
): SongRegionSummary =>
  ({ id, name: id.toUpperCase(), startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

const marker = (id: string, start: number) =>
  ({ id, name: id, startSeconds: start, kind: "verse" }) as unknown as SectionMarkerSummary;

describe("ventanas de crossfade", () => {
  it("la ventana va del inicio de la entrante a su duración, solo en un medley", () => {
    const regions = [
      region("a", 0, 40, { flowsIntoNext: true }),
      region("b", 36, 80, { crossfadeSeconds: 4 }),
    ];
    expect(crossfadeWindows(regions)).toEqual([
      { outgoingId: "a", incomingId: "b", startSeconds: 36, endSeconds: 40, seconds: 4 },
    ]);
    // Sin crossfade, o sin medley con la anterior: ninguna ventana.
    expect(crossfadeWindows([region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 80)])).toEqual([]);
    expect(crossfadeWindows([region("a", 0, 40), region("b", 36, 80, { crossfadeSeconds: 4 })])).toEqual([]);
  });

  it("el tope es 30 s y la mitad de la canción más corta", () => {
    expect(maxCrossfadeSeconds(region("a", 0, 200), region("b", 200, 400))).toBe(30);
    expect(maxCrossfadeSeconds(region("a", 0, 40), region("b", 40, 50))).toBe(5);
    expect(maxCrossfadeSeconds(region("a", 0, 0.8), region("b", 1, 100))).toBe(0);
  });

  it("acota lo escrito: 0 quita, por debajo sube al mínimo, por encima baja al tope", () => {
    expect(clampCrossfadeSeconds(0, 20)).toBe(0);
    expect(clampCrossfadeSeconds(0.2, 20)).toBe(0.5);
    expect(clampCrossfadeSeconds(25, 20)).toBe(20);
    expect(clampCrossfadeSeconds(4, 0)).toBe(0);
  });

  it("el rectángulo de la ventana sigue a la cámara (en píxeles) y se descarta fuera de pantalla", () => {
    const window = { startSeconds: 36, endSeconds: 40 };
    expect(crossfadeWindowRect(window, 300, 10, 1000)).toEqual({ left: 60, width: 40 });
    expect(crossfadeWindowRect(window, 1000, 10, 1000)).toBeNull();
    expect(crossfadeWindowRect(window, 0, 10, 300)).toBeNull();
    expect(crossfadeWindowRect({ startSeconds: 5, endSeconds: 5 }, 0, 10, 300)).toBeNull();
  });
});

describe("avisos del crossfade", () => {
  const song = (bpmB: number, rampOut = false) =>
    ({
      id: "s",
      title: "S",
      bpm: 100,
      timeSignature: "4/4",
      tempoMarkers: [
        { id: "ta", startSeconds: 0, bpm: 100, ...(rampOut ? { ramp: true } : {}) },
        { id: "tb", startSeconds: 36, bpm: bpmB },
      ],
      regions: [],
    }) as unknown as SongView;

  it("avisa con más de un 8 % de diferencia y no con 8 % o menos", () => {
    const incoming = region("b", 36, 80);
    expect(tempoMismatch(song(120), incoming)).toEqual({ outgoingBpm: 100, incomingBpm: 120 });
    expect(tempoMismatch(song(108), incoming)).toBeNull(); // exactamente 8 %
    expect(tempoMismatch(song(95), incoming)).toBeNull();
    expect(tempoMismatch(song(90), incoming)).not.toBeNull();
    expect(tempoMismatch(null, incoming)).toBeNull();
  });

  it("lee el tempo efectivo, también con rampas", () => {
    // Una rampa de 100 a 150 que casi ha llegado a 150 justo antes de la unión.
    const withRamp = song(150, true);
    const mismatch = tempoMismatch(withRamp, region("b", 36, 80));
    expect(mismatch).toBeNull(); // la rampa llega a 150: sin salto en la unión
  });

  it("lista las marcas de la saliente dentro de la ventana", () => {
    const out = region("a", 0, 40);
    const markers = [marker("m0", 0), marker("m1", 20), marker("m2", 37), marker("m3", 40)];
    expect(outgoingMarkersInWindow(out, markers, 4).map((m) => m.id)).toEqual(["m2"]);
    expect(outgoingMarkersInWindow(out, markers, 0.5)).toEqual([]);
  });

  it("avisa si la ventana es más larga que la última sección", () => {
    const out = region("a", 0, 40);
    const markers = [marker("m0", 0), marker("m1", 36)];
    expect(windowLongerThanFinalSection(out, markers, 8)).toBe(true);
    expect(windowLongerThanFinalSection(out, markers, 4)).toBe(false);
    expect(windowLongerThanFinalSection(out, [], 4)).toBe(false);
  });

  it("junta los avisos, sin ninguno cuando todo encaja", () => {
    const out = region("a", 0, 40);
    const inc = region("b", 36, 80);
    const warnings = crossfadeWarnings(song(120), out, inc, 4, [marker("m1", 37)]);
    expect(warnings.map((w) => w.kind)).toEqual(["tempo", "markers", "finalSection"]);
    expect(crossfadeWarnings(song(100), out, inc, 4, [marker("m1", 10)])).toEqual([]);
  });
});

describe("arrastrar una canción en la DAW", () => {
  it("dentro de un medley puede montarse sobre la anterior hasta el tope del crossfade", () => {
    const regions = [
      region("a", 0, 40, { flowsIntoNext: true }),
      region("b", 36, 44, { crossfadeSeconds: 4 }),
    ];
    // Tope = ½ · 8 s; el límite queda en 36, no en 40 (antes saltaba 4 s).
    expect(songMoveMinStart(regions[1], regions)).toBe(36);
  });

  it("fuera de un medley también: montarla crea el medley con crossfade", () => {
    const regions = [region("a", 0, 40), region("b", 40, 80)];
    expect(songMoveMinStart(regions[1], regions)).toBe(20);
    expect(songMoveMinStart(regions[0], regions)).toBe(0);
  });
});
