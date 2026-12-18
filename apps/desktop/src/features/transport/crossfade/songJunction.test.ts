import { describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

vi.mock("../desktopApi", () => ({ setSongJunction: vi.fn() }));

import { junctionBefore, planJunctionChange } from "./songJunction";

const region = (
  id: string,
  start: number,
  end: number,
  extra: Partial<SongRegionSummary> = {},
): SongRegionSummary =>
  ({ id, name: id.toUpperCase(), startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

describe("unión entre dos canciones (Setlist)", () => {
  const loose = [region("a", 0, 40), region("b", 44, 84)];
  const medley = [
    region("a", 0, 40, { medley: "M", flowsIntoNext: true }),
    region("b", 36, 76, { medley: "M", crossfadeSeconds: 4 }),
  ];

  it("lee el modo de la unión", () => {
    expect(junctionBefore(loose, "b")?.mode).toBe("stop");
    expect(junctionBefore(medley, "b")).toMatchObject({ mode: "crossfade", seconds: 4, maxSeconds: 20 });
    expect(junctionBefore(loose, "a")).toBeNull();
  });

  it("crossfade se acota al tope y al mínimo; el mismo valor no hace nada", () => {
    const junction = junctionBefore(loose, "b")!;
    expect(planJunctionChange(junction, "crossfade", 4)).toEqual({ regionId: "b", mode: "crossfade", seconds: 4 });
    expect(planJunctionChange(junction, "crossfade", 99)).toMatchObject({ seconds: 20 });
    expect(planJunctionChange(junction, "crossfade", 0.1)).toMatchObject({ seconds: 0.5 });
    expect(planJunctionChange(junctionBefore(medley, "b")!, "crossfade", 4)).toBeNull();
  });

  it("seguir y parar", () => {
    expect(planJunctionChange(junctionBefore(loose, "b")!, "medley", 0)).toEqual({
      regionId: "b",
      mode: "medley",
      seconds: null,
    });
    expect(planJunctionChange(junctionBefore(medley, "b")!, "stop", 0)).toMatchObject({ mode: "stop" });
    expect(planJunctionChange(junctionBefore(loose, "b")!, "stop", 0)).toBeNull();
  });
});
