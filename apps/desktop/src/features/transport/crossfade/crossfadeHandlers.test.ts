import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  setSongTransitionFade: vi.fn(async () => ({ projectRevision: 2 })),
}));
const prompt = vi.hoisted(() => ({ promptDialog: vi.fn() }));

vi.mock("../desktopApi", () => api);
vi.mock("../../../shared/dialog/dialogService", () => prompt);

import {
  createCrossfadeHandlers,
  crossfadeMenuActions,
  nextSong,
  transitionFadeSeconds,
} from "./crossfadeHandlers";

const region = (id: string, start: number, fadeIn = 0, fadeOut = 0) =>
  ({
    id,
    name: id.toUpperCase(),
    startSeconds: start,
    endSeconds: start + 10,
    master: { gain: 1, fadeInSeconds: fadeIn, fadeOutSeconds: fadeOut },
  }) as unknown as SongRegionSummary;

const deps = () => ({
  t: (key: string) => key,
  runAction: async (action: () => Promise<void>) => action(),
  applyPlaybackSnapshot: vi.fn(),
  setStatus: vi.fn(),
});

beforeEach(() => {
  api.setSongTransitionFade.mockClear();
  prompt.promptDialog.mockReset();
});

describe("crossfade (reserva sin solape)", () => {
  it("encuentra la canción siguiente por posición", () => {
    const list = [region("c", 20), region("a", 0), region("b", 10)];
    expect(nextSong(list[1], list)?.id).toBe("b");
    expect(nextSong(list[0], list)).toBeNull();
  });

  it("el fundido actual solo cuenta si las dos puntas coinciden", () => {
    expect(transitionFadeSeconds(region("a", 0, 0, 4), region("b", 10, 4, 0))).toBe(4);
    expect(transitionFadeSeconds(region("a", 0, 0, 4), region("b", 10, 2, 0))).toBe(0);
  });

  it("llama al comando con las dos canciones y la duración", async () => {
    const d = deps();
    await createCrossfadeHandlers(d).apply(region("a", 0), region("b", 10), 4);
    expect(api.setSongTransitionFade).toHaveBeenCalledWith("a", "b", 4);
    expect(d.applyPlaybackSnapshot).toHaveBeenCalled();
  });

  it("el aviso acepta coma decimal y lo escrito vacío quita el fundido", async () => {
    const [set] = crossfadeMenuActions(region("a", 0), region("b", 10), deps());
    prompt.promptDialog.mockResolvedValueOnce("2,5");
    await set.onSelect?.();
    expect(api.setSongTransitionFade).toHaveBeenLastCalledWith("a", "b", 2.5);
    prompt.promptDialog.mockResolvedValueOnce("");
    await set.onSelect?.();
    expect(api.setSongTransitionFade).toHaveBeenLastCalledWith("a", "b", 0);
    prompt.promptDialog.mockResolvedValueOnce(null);
    api.setSongTransitionFade.mockClear();
    await set.onSelect?.();
    expect(api.setSongTransitionFade).not.toHaveBeenCalled();
  });
});
