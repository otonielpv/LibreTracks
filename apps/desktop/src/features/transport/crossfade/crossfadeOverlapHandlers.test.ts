import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  setSongCrossfade: vi.fn(async () => ({ projectRevision: 2 })),
}));
const prompt = vi.hoisted(() => ({ promptDialog: vi.fn() }));

vi.mock("../desktopApi", () => api);
vi.mock("../../../shared/dialog/dialogService", () => prompt);

import { createOverlapCrossfadeHandlers, overlapMenuActions } from "./crossfadeOverlapHandlers";

const region = (id: string, start: number, end: number, extra: Partial<SongRegionSummary> = {}) =>
  ({
    id,
    name: id.toUpperCase(),
    startSeconds: start,
    endSeconds: end,
    medley: "M",
    flowsIntoNext: true,
    ...extra,
  }) as unknown as SongRegionSummary;

const regions = [region("a", 0, 40), region("b", 40, 80), region("c", 80, 120, { flowsIntoNext: false })];

const deps = (list = regions, defaultSeconds = 0) => ({
  t: (key: string) => key,
  runAction: async (action: () => Promise<void>) => action(),
  applyPlaybackSnapshot: vi.fn(),
  setStatus: vi.fn(),
  regions: () => list,
  defaultSeconds: () => defaultSeconds,
});

beforeEach(() => {
  api.setSongCrossfade.mockClear();
  prompt.promptDialog.mockReset();
});

describe("crossfade con solape", () => {
  it("llama al comando de la entrante con los segundos y respeta el tope", async () => {
    const d = deps();
    const handlers = createOverlapCrossfadeHandlers(d);
    await handlers.set(regions[1], 4);
    expect(api.setSongCrossfade).toHaveBeenLastCalledWith("b", 4);
    // Tope = mitad de la más corta (40 s → 20 s).
    await handlers.set(regions[1], 99);
    expect(api.setSongCrossfade).toHaveBeenLastCalledWith("b", 20);
    // 0 quita (null al comando).
    await handlers.set(regions[1], 0);
    expect(api.setSongCrossfade).toHaveBeenLastCalledWith("b", null);
    expect(d.applyPlaybackSnapshot).toHaveBeenCalledTimes(3);
  });

  it("la primera canción no tiene anterior: no llama a nada", async () => {
    await createOverlapCrossfadeHandlers(deps()).set(regions[0], 4);
    expect(api.setSongCrossfade).not.toHaveBeenCalled();
  });

  it("el aviso acepta coma decimal y cancelar no hace nada", async () => {
    const handlers = createOverlapCrossfadeHandlers(deps());
    prompt.promptDialog.mockResolvedValueOnce("2,5");
    await handlers.promptAndSet(regions[1]);
    expect(api.setSongCrossfade).toHaveBeenLastCalledWith("b", 2.5);
    api.setSongCrossfade.mockClear();
    prompt.promptDialog.mockResolvedValueOnce(null);
    await handlers.promptAndSet(regions[1]);
    expect(api.setSongCrossfade).not.toHaveBeenCalled();
  });

  it("«aplicar a todo el medley» llama una vez por unión", async () => {
    const handlers = createOverlapCrossfadeHandlers(deps());
    await handlers.applyToMedley(regions[0], 3);
    expect(api.setSongCrossfade.mock.calls).toEqual([
      ["b", 3],
      ["c", 3],
    ]);
  });

  it("el control solo existe en canciones con vecina de medley", () => {
    // Menú de una unión: lo da quien conoce `following`; con una sola unión no
    // ofrece «aplicar a todo» y con dos sí.
    const single = [region("a", 0, 40), region("b", 40, 80, { flowsIntoNext: false })];
    expect(overlapMenuActions(single[0], single[1], deps(single))).toHaveLength(2);
    const actions = overlapMenuActions(regions[0], regions[1], deps(regions, 4));
    expect(actions).toHaveLength(3);
    expect(actions[2].disabled).toBeFalsy();
  });

  it("cambiar el global no mueve nada: no hay llamadas hasta que se aplica", () => {
    const d = deps(regions, 6);
    createOverlapCrossfadeHandlers(d);
    expect(api.setSongCrossfade).not.toHaveBeenCalled();
  });
});
