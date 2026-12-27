import { describe, expect, it } from "vitest";

import type { SectionMarkerSummary } from "@libretracks/shared/models";

import { markerJumpIndexes } from "./markerJumpIndexes";

const marker = (id: string, startSeconds: number, kind = "verse") =>
  ({ id, name: id, startSeconds, kind }) as SectionMarkerSummary;

// The same session as the Rust test of `nth_section`.
const markers = [
  marker("b-chorus", 100, "chorus"),
  marker("a-verse", 0),
  marker("b-build", 80, "build"),
  marker("a-chorus", 30, "chorus"),
  marker("b-verse", 85),
];
const regions = [
  { startSeconds: 0, endSeconds: 60 },
  { startSeconds: 80, endSeconds: 120 },
];

describe("markerJumpIndexes", () => {
  it("counts the whole session, skipping cues", () => {
    expect(Object.fromEntries(markerJumpIndexes(markers, null))).toEqual({
      "a-verse": 1,
      "a-chorus": 2,
      "b-verse": 3,
      "b-chorus": 4,
    });
  });

  it("starts again at 1 in each song", () => {
    expect(Object.fromEntries(markerJumpIndexes(markers, regions))).toEqual({
      "a-verse": 1,
      "a-chorus": 2,
      "b-verse": 1,
      "b-chorus": 2,
    });
  });
});
