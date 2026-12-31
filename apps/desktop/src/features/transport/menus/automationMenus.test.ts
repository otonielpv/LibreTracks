import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AutomationCueSummary } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  upsertAutomationCue: vi.fn(async () => ({ projectRevision: 2 })),
  deleteAutomationCue: vi.fn(async () => ({ projectRevision: 4 })),
  setAutomationTrackEnabled: vi.fn(async () => ({ projectRevision: 3 })),
}));
vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  ...api,
}));

import { createAutomationMenus } from "./automationMenus";
import type { TimelineMenuDeps } from "./timelineMenus";

const cue = {
  id: "c1",
  name: "Coro",
  atSeconds: 10,
  enabled: false,
  maxRuns: 2,
  actions: [{ type: "wait", durationSeconds: 1 }],
} as AutomationCueSummary;

function deps() {
  return {
    t: (key: string) => key,
    songRef: { current: { automationCues: [cue] } },
    runAction: vi.fn(async (action: () => Promise<void>) => {
      await action();
    }),
    applyPlaybackSnapshot: vi.fn(),
    refreshSongView: vi.fn(async () => null),
    setStatus: vi.fn(),
    setIsMixSceneModalOpen: vi.fn(),
  };
}

beforeEach(() => {
  api.upsertAutomationCue.mockClear();
  api.deleteAutomationCue.mockClear();
  api.setAutomationTrackEnabled.mockClear();
});

describe("automation menus", () => {
  it("moving a cue re-upserts it with only its position changed, then refreshes", async () => {
    const d = deps();
    const menus = createAutomationMenus(() => d as unknown as TimelineMenuDeps);
    await menus.moveAutomationCue("c1", 14);
    expect(api.upsertAutomationCue).toHaveBeenCalledTimes(1);
    expect(api.upsertAutomationCue).toHaveBeenCalledWith({ ...cue, atSeconds: 14 });
    expect(d.applyPlaybackSnapshot).toHaveBeenCalledWith({ projectRevision: 2 });
    expect(d.refreshSongView).toHaveBeenCalledWith({ sync: true });
  });

  it("a move to the same place, or of an unknown cue, sends nothing", async () => {
    const d = deps();
    const menus = createAutomationMenus(() => d as unknown as TimelineMenuDeps);
    await menus.moveAutomationCue("c1", 10);
    await menus.moveAutomationCue("missing", 3);
    expect(api.upsertAutomationCue).not.toHaveBeenCalled();
  });

  it("the lane switch and the scenes manager", async () => {
    const d = deps();
    const menus = createAutomationMenus(() => d as unknown as TimelineMenuDeps);
    await menus.setAutomationTrackOn(false);
    expect(api.setAutomationTrackEnabled).toHaveBeenCalledWith(false);
    expect(d.setStatus).toHaveBeenCalledWith("transport.automation.statusTrackDisabled");
    menus.openMixScenes();
    expect(d.setIsMixSceneModalOpen).toHaveBeenCalledWith(true);
  });

  describe("automatic vamp on a marker", () => {
    const section = { id: "m1", name: "Coro", startSeconds: 20, kind: "chorus" } as never;
    const actionsFor = (cues: AutomationCueSummary[], marker = section) => {
      const d = { ...deps(), songRef: { current: { automationCues: cues } } };
      return createAutomationMenus(() => d as unknown as TimelineMenuDeps).autoVampActions(marker);
    };
    const at20 = (actions: unknown[]) =>
      ({ ...cue, atSeconds: 20, enabled: true, actions }) as AutomationCueSummary;

    it("creates a cue on the marker, and removes it", async () => {
      await actionsFor([cue])[0].onSelect?.();
      expect(api.upsertAutomationCue).toHaveBeenCalledWith(
        expect.objectContaining({ atSeconds: 20, enabled: true, actions: [{ type: "startVamp" }] }),
      );
      const [remove] = actionsFor([at20([{ type: "startVamp" }])]);
      expect(remove.label).toBe("transport.automation.autoVampRemove");
      await remove.onSelect?.();
      expect(api.deleteAutomationCue).toHaveBeenCalledWith("c1");
    });

    it("joins the cue already there and leaves its other actions", async () => {
      const wait = { type: "wait", durationSeconds: 1 };
      await actionsFor([at20([wait])])[0].onSelect?.();
      expect(api.upsertAutomationCue).toHaveBeenLastCalledWith(
        expect.objectContaining({ id: "c1", actions: [{ type: "startVamp" }, wait] }),
      );
      await actionsFor([at20([wait, { type: "startVamp" }])])[0].onSelect?.();
      expect(api.upsertAutomationCue).toHaveBeenLastCalledWith(
        expect.objectContaining({ id: "c1", actions: [wait] }),
      );
      expect(api.deleteAutomationCue).not.toHaveBeenCalled();
    });

    it("is off when a cue jumps from the marker", () => {
      expect(actionsFor([at20([{ type: "jump" }])])[0].disabled).toBe(true);
    });
  });
});
