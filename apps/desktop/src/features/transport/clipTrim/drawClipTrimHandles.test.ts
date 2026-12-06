import { describe, expect, it } from "vitest";
import type { ClipSummary } from "@libretracks/shared/models";

import { hitClipTrimEdge, TRIM_MIN_CLIP_WIDTH_PX, TRIM_TOP_BAND_PX } from "./clipTrimDrag";
import { clipTrimHandleRects, TRIM_HANDLE_WIDTH_PX } from "./drawClipTrimHandles";

describe("clipTrimHandleRects", () => {
  it("un asa en cada borde, por dentro y por debajo de la franja de fundidos", () => {
    const [start, end] = clipTrimHandleRects(100, 200, 0, 120);
    expect(start.x).toBe(100);
    expect(end.x + end.width).toBe(300);
    expect(start.y).toBeGreaterThanOrEqual(TRIM_TOP_BAND_PX);
    expect(start.y + start.height).toBeLessThanOrEqual(120);
  });

  it("todo el asa cae en la zona que ya coge el borde", () => {
    const clip = {
      id: "c",
      timelineStartSeconds: 10,
      durationSeconds: 20,
    } as unknown as ClipSummary;
    // 10 px/s, cámara en 0: el clip ocupa [100, 300).
    for (const rect of clipTrimHandleRects(100, 200, 0, 120)) {
      const midY = rect.y + rect.height / 2;
      for (const x of [rect.x + 0.5, rect.x + rect.width - 0.5]) {
        expect(hitClipTrimEdge([clip], x, midY, 0, 10)).not.toBeNull();
      }
    }
    expect(TRIM_HANDLE_WIDTH_PX).toBeLessThanOrEqual(6);
  });

  it("sin asas en clips estrechos o bajos", () => {
    expect(clipTrimHandleRects(0, TRIM_MIN_CLIP_WIDTH_PX - 1, 0, 120)).toEqual([]);
    expect(clipTrimHandleRects(0, 200, 0, TRIM_TOP_BAND_PX + 10)).toEqual([]);
  });
});
