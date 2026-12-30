import { describe, expect, it } from "vitest";

import { act, fireEvent, renderApp, waitFor } from "../test/testUtils";
import { useTimelineUIStore } from "../features/transport/uiStore";
import { readPerfSnapshot, startPerfMetrics, stopPerfMetrics } from "../features/transport/perf/perfMetrics";

/**
 * The timeline used to end one hour after the content: with ten minutes of
 * songs nothing could be placed past 1h10.
 */
describe("timeline without a fixed end", () => {
  it("scrolls past the first hour of empty room and draws the grid there", async () => {
    await renderApp();
    const ruler = document.querySelector(".lt-ruler-track") as HTMLElement;
    expect(ruler).toBeTruthy();
    const pixelsPerSecond = () => useTimelineUIStore.getState().zoomLevel * 18;
    const target = 5 * 3600;

    startPerfMetrics();
    try {
      const before = readPerfSnapshot().gridBuilds;
      act(() => {
        fireEvent.wheel(ruler, { deltaX: target * pixelsPerSecond(), deltaY: 0 });
      });
      await waitFor(() => {
        expect(useTimelineUIStore.getState().cameraX / pixelsPerSecond()).toBeCloseTo(target, 0);
      });
      const grown = readPerfSnapshot().gridBuilds;
      expect(grown).toBeGreaterThan(before);

      // Small scrolls within the grown workspace must not rebuild the grid.
      const cameraX = useTimelineUIStore.getState().cameraX;
      act(() => {
        fireEvent.wheel(ruler, { deltaX: 50, deltaY: 0 });
      });
      await waitFor(() => {
        expect(useTimelineUIStore.getState().cameraX).toBeCloseTo(cameraX + 50, 0);
      });
      expect(readPerfSnapshot().gridBuilds).toBe(grown);
    } finally {
      stopPerfMetrics();
    }
  });
});
