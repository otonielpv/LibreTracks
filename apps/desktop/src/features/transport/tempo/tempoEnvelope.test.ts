import { describe, expect, it } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import {
  bpmToLaneY,
  formatTempoBpm,
  hitTempoEnvelopePoint,
  laneYToBpm,
  tempoEnvelopeBpmAt,
  tempoEnvelopePoints,
  tempoEnvelopeRange,
  tempoEnvelopeSegments,
  tempoPointMoveBounds,
} from "./tempoEnvelope";

function song(partial: Partial<SongView>): SongView {
  return {
    id: "s",
    title: "S",
    bpm: 120,
    timeSignature: "4/4",
    durationSeconds: 200,
    tempoMarkers: [],
    timeSignatureMarkers: [],
    regions: [],
    tracks: [],
    clips: [],
    sectionMarkers: [],
    ...partial,
  } as unknown as SongView;
}

const twoSongs = song({
  regions: [
    { id: "a", name: "A", startSeconds: 0, endSeconds: 60 },
    { id: "b", name: "B", startSeconds: 60, endSeconds: 120 },
  ] as SongView["regions"],
  tempoMarkers: [
    { id: "speed", startSeconds: 30, bpm: 90, ramp: false, sourceBpm: 120 },
    { id: "ramp", startSeconds: 40, bpm: 90, ramp: true, sourceBpm: 120 },
    { id: "end", startSeconds: 50, bpm: 110, ramp: false },
    { id: "b-start", startSeconds: 60, bpm: 100 },
  ],
});

describe("los puntos del carril de tempo", () => {
  it("una canción aporta su arranque y sus marcas, en orden", () => {
    const points = tempoEnvelopePoints(twoSongs);
    expect(points.map((point) => [point.key, point.kind, point.bpm])).toEqual([
      ["start:a", "regionStart", 120],
      ["speed", "speed", 90],
      ["ramp", "speed", 90],
      ["end", "describe", 110],
      // La marca justo en el arranque de B es su punto de arranque.
      ["start:b", "regionStart", 100],
    ]);
  });

  it("la curva es plana, en rampa donde la marca la pide, y se corta en cada canción", () => {
    const segments = tempoEnvelopeSegments(tempoEnvelopePoints(twoSongs));
    expect(segments).toEqual([
      { fromSeconds: 0, toSeconds: 30, fromBpm: 120, toBpm: 120 },
      { fromSeconds: 30, toSeconds: 40, fromBpm: 90, toBpm: 90 },
      { fromSeconds: 40, toSeconds: 50, fromBpm: 90, toBpm: 110 },
      { fromSeconds: 50, toSeconds: 60, fromBpm: 110, toBpm: 110 },
      { fromSeconds: 60, toSeconds: 120, fromBpm: 100, toBpm: 100 },
    ]);
    expect(tempoEnvelopeBpmAt(tempoEnvelopePoints(twoSongs), 45)).toBe(100);
    expect(tempoEnvelopeBpmAt(tempoEnvelopePoints(twoSongs), 130)).toBeNull();
  });
});

describe("la escala vertical", () => {
  it("deja aire y redondea a decenas", () => {
    expect(tempoEnvelopeRange(tempoEnvelopePoints(twoSongs))).toEqual({ low: 70, high: 140 });
  });

  it("un tempo único sigue teniendo recorrido", () => {
    const range = tempoEnvelopeRange(
      tempoEnvelopePoints(song({ regions: [{ id: "a", name: "A", startSeconds: 0, endSeconds: 10 }] as SongView["regions"] })),
    );
    expect(range.high - range.low).toBeGreaterThanOrEqual(40);
  });

  it("y ↔ bpm son inversas", () => {
    const range = { low: 60, high: 180 };
    for (const bpm of [60, 92.5, 120, 180]) {
      expect(laneYToBpm(bpmToLaneY(bpm, 80, range), 80, range)).toBeCloseTo(bpm, 1);
    }
    // Fuera del carril no se sale de 20–300 ni de la escala.
    expect(laneYToBpm(-500, 80, range)).toBeLessThanOrEqual(300);
  });
});

describe("coger y mover puntos", () => {
  const points = tempoEnvelopePoints(twoSongs);
  const range = tempoEnvelopeRange(points);
  const x = (seconds: number) => seconds * 10;

  it("el puntero coge el punto más cercano", () => {
    const y = bpmToLaneY(90, 80, range);
    expect(hitTempoEnvelopePoint(points, 302, y + 2, x, 80, range)?.key).toBe("speed");
    expect(hitTempoEnvelopePoint(points, 350, y, x, 80, range)).toBeNull();
  });

  it("un punto se mueve entre sus vecinos, sin salir de su canción", () => {
    const speed = points.find((point) => point.key === "speed")!;
    const bounds = tempoPointMoveBounds(points, speed);
    expect(bounds.min).toBeCloseTo(0.01);
    expect(bounds.max).toBeCloseTo(39.99);
    const end = points.find((point) => point.key === "end")!;
    expect(tempoPointMoveBounds(points, end).max).toBeCloseTo(59.99);
  });

  it("el tempo se escribe sin decimales de sobra", () => {
    expect(formatTempoBpm(120)).toBe("120");
    expect(formatTempoBpm(92.5)).toBe("92.5");
    expect(formatTempoBpm(92.456)).toBe("92.46");
  });
});
