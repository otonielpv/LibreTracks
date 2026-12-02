import { describe, expect, it } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { solfegeOf, songInfoTarget } from "./songInfoStore";

const song = (regions: Array<{ id: string; key?: string | null; startSeconds: number }>) =>
  ({ id: "session", regions }) as unknown as SongView;

const base = {
  dismissed: [] as string[],
  never: false,
  forcedRegionId: null as string | null,
  baselineSongId: "session",
  baselineRegionIds: ["old"],
};

describe("cuándo preguntar los datos de la canción", () => {
  it("por la primera canción nueva sin escala", () => {
    const view = song([
      { id: "old", startSeconds: 0 },
      { id: "keyed", key: "D", startSeconds: 10 },
      { id: "new", startSeconds: 20 },
    ]);
    expect(songInfoTarget(view, base)?.id).toBe("new");
  });

  it("no por las que la sesión ya tenía, ni las de «Ahora no», ni con «no volver a preguntar»", () => {
    const view = song([{ id: "old", startSeconds: 0 }, { id: "new", startSeconds: 20 }]);
    expect(songInfoTarget(view, { ...base, dismissed: ["new"] })).toBeNull();
    expect(songInfoTarget(view, { ...base, never: true })).toBeNull();
    expect(songInfoTarget(view, { ...base, baselineSongId: "otra" })).toBeNull();
  });

  it("desde el menú, siempre, aunque ya tenga escala", () => {
    const view = song([{ id: "keyed", key: "Am", startSeconds: 0 }]);
    expect(songInfoTarget(view, { ...base, never: true, forcedRegionId: "keyed" })?.id).toBe("keyed");
  });

  it("nombra la nota en solfeo", () => {
    expect(solfegeOf("C")).toBe("Do");
    expect(solfegeOf("F#m")).toBe("Fa#");
    expect(solfegeOf("Am")).toBe("La");
  });
});
