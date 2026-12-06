import { describe, expect, it } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import {
  hitPitchEnvelopePoint,
  laneYToSemitones,
  pitchEnvelopeAt,
  pitchEnvelopePoints,
  pitchEnvelopeSegments,
  pitchPointMoveBounds,
  semitonesToLaneY,
} from "./pitchEnvelope";

const song = {
  id: "s",
  regions: [
    {
      id: "a",
      name: "A",
      startSeconds: 0,
      endSeconds: 60,
      transposeSemitones: 0,
      key: "G",
      pitchChanges: [{ id: "coro", startSeconds: 40, semitones: 2 }],
    },
    { id: "b", name: "B", startSeconds: 60, endSeconds: 90, transposeSemitones: -1 },
  ],
} as unknown as SongView;

describe("el carril de tono", () => {
  it("cada canción aporta su arranque y sus cambios, y cada uno rige hasta el siguiente", () => {
    const points = pitchEnvelopePoints(song);
    expect(points.map((point) => [point.key, point.semitones])).toEqual([
      ["start:a", 0],
      ["coro", 2],
      ["start:b", -1],
    ]);
    expect(pitchEnvelopeSegments(points)).toEqual([
      { fromSeconds: 0, toSeconds: 40, semitones: 0 },
      { fromSeconds: 40, toSeconds: 60, semitones: 2 },
      { fromSeconds: 60, toSeconds: 90, semitones: -1 },
    ]);
    expect(pitchEnvelopeAt(points, 50)).toBe(2);
    expect(pitchEnvelopeAt(points, 95)).toBeNull();
  });

  it("la altura va de semitono en semitono", () => {
    for (const semitones of [-12, -3, 0, 5, 12]) {
      expect(laneYToSemitones(semitonesToLaneY(semitones, 100), 100)).toBe(semitones);
    }
    expect(laneYToSemitones(-500, 100)).toBe(12);
  });

  it("se coge un punto y se mueve sin salir de su canción", () => {
    const points = pitchEnvelopePoints(song);
    const x = (seconds: number) => seconds * 10;
    expect(hitPitchEnvelopePoint(points, 401, semitonesToLaneY(2, 100), x, 100)?.key).toBe("coro");
    const bounds = pitchPointMoveBounds(points, points[1]);
    expect(bounds.min).toBeCloseTo(0.01);
    expect(bounds.max).toBeCloseTo(59.99);
  });
});
