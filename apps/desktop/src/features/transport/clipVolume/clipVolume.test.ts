import { describe, expect, it, vi } from "vitest";
import type { ClipSummary } from "@libretracks/shared/models";

import { clipVolumeBadge, clipVolumeMenuAction, drawClipVolumeBadge, sharedClipGain } from "./clipVolume";
import { useClipVolumeStore } from "./clipVolumeStore";

const clip = (id: string, gain: number) => ({ id, gain }) as ClipSummary;

const t = (key: string, options?: Record<string, unknown>) =>
  options?.value !== undefined ? `${key}:${options.value}` : key;

describe("clip volume", () => {
  it("shows a badge only when the clip is not at 0 dB", () => {
    expect(clipVolumeBadge(1)).toBeNull();
    expect(clipVolumeBadge(undefined)).toBeNull();
    expect(clipVolumeBadge(10 ** (4 / 20))).toBe("+4 dB");
    expect(clipVolumeBadge(10 ** (-3.5 / 20))).toBe("-3.5 dB");
    expect(clipVolumeBadge(0)).toBe("-inf dB");
  });

  it("opens one fader for the whole selection and says when the clips differ", () => {
    clipVolumeMenuAction([clip("a", 0.5), clip("b", 0.5)], { t }).onSelect();
    expect(useClipVolumeStore.getState().clipIds).toEqual(["a", "b"]);
    const mixed = [clip("a", 0.5), clip("b", 1)];
    expect(sharedClipGain(mixed)).toBeNull();
    expect(clipVolumeMenuAction(mixed, { t }).label).toContain("clipFadeMixed");
  });

  it("draws nothing on a clip at 0 dB or too small for it", () => {
    const context = {
      save: vi.fn(), restore: vi.fn(), beginPath: vi.fn(), roundRect: vi.fn(), fill: vi.fn(), fillText: vi.fn(),
      measureText: () => ({ width: 30 }),
    } as unknown as CanvasRenderingContext2D;
    const rect = { left: 0, width: 200, top: 0, height: 60 };
    drawClipVolumeBadge(context, clip("a", 1), rect);
    drawClipVolumeBadge(context, clip("a", 2), { ...rect, width: 20 });
    expect(context.fillText).not.toHaveBeenCalled();
    drawClipVolumeBadge(context, clip("a", 2), rect);
    expect(context.fillText).toHaveBeenCalledWith("+6 dB", expect.any(Number), expect.any(Number));
  });
});
