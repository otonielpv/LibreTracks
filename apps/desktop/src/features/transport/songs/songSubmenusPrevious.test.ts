import { describe, expect, it } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

import { previousSong } from "../crossfade/crossfadeHandlers";

const r = (id: string, start: number, flows: boolean) =>
  ({ id, startSeconds: start, endSeconds: start + 40, flowsIntoNext: flows }) as SongRegionSummary;

describe("previousSong", () => {
  it("devuelve la anterior solo si fluye hacia la canción", () => {
    const list = [r("a", 0, true), r("b", 30, false), r("c", 60, false)];
    expect(previousSong(list[1], list)?.id).toBe("a");
    expect(previousSong(list[2], list)).toBeNull();
    expect(previousSong(list[0], list)).toBeNull();
  });
});
