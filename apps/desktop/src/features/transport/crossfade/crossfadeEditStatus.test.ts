import { describe, expect, it } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

import { crossfadeMoveStatus, crossfadeReorderStatus } from "./crossfadeEditStatus";

const region = (
  id: string,
  start: number,
  end: number,
  extra: Partial<SongRegionSummary> = {},
): SongRegionSummary =>
  ({ id, name: id.toUpperCase(), startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

const t = (key: string, options?: Record<string, unknown>) =>
  `${key.split(".").pop()} ${JSON.stringify(options ?? {})}`;

describe("aviso al arrastrar una canción", () => {
  const medley = [
    region("a", 0, 40, { flowsIntoNext: true }),
    region("b", 36, 44, { crossfadeSeconds: 4 }),
  ];

  it("dentro de la ventana cambia el crossfade; fuera, se quita", () => {
    expect(crossfadeMoveStatus(t, medley, "b", 2)).toMatch(/^crossfadeOverlapSet .*"seconds":"2"/);
    expect(crossfadeMoveStatus(t, medley, "b", 6)).toMatch(/^crossfadeOverlapRemoved/);
    expect(crossfadeMoveStatus(t, medley, "b", 4)).toMatch(/^crossfadeOverlapRemoved/);
  });

  it("encima de una suelta crea el medley; sin solape no dice nada", () => {
    const loose = [region("a", 0, 40), region("b", 40, 80)];
    expect(crossfadeMoveStatus(t, loose, "b", -3)).toMatch(/^crossfadeMedleyJoined .*"seconds":"3"/);
    expect(crossfadeMoveStatus(t, loose, "b", 5)).toBeNull();
    expect(crossfadeMoveStatus(t, loose, "b", -0.2)).toBeNull();
  });
});

describe("aviso al reordenar", () => {
  it("avisa de los crossfades cuya anterior cambia", () => {
    const regions = [
      region("a", 0, 40, { flowsIntoNext: true }),
      region("b", 36, 80, { crossfadeSeconds: 4 }),
      region("c", 80, 120),
    ];
    expect(crossfadeReorderStatus(t, regions, "b", 0)).toMatch(/"count":1/);
    // c pasa delante de a: b sigue detrás de a.
    expect(crossfadeReorderStatus(t, regions, "c", 0)).toBeNull();
    expect(crossfadeReorderStatus(t, [region("a", 0, 4), region("b", 4, 8)], "b", 0)).toBeNull();
  });
});
