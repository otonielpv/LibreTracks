import { describe, expect, it } from "vitest";
import { regionAtSeconds } from "@libretracks/shared/timelineMath";

import { findNextSongRegion, findPreviousSongRegion } from "../timeline/songNavigation";
import { crossfadeLinkSuffix } from "./crossfadeWindows";

// A 0–40, B 36–80 (ventana [36, 40)), C 76–120 (ventana [76, 80)).
const regions = [
  { id: "a", startSeconds: 0, endSeconds: 40 },
  { id: "b", startSeconds: 36, endSeconds: 80 },
  { id: "c", startSeconds: 76, endSeconds: 120 },
];

describe("vistas con crossfade (paso 09)", () => {
  it("«siguiente canción» salta al inicio de la entrante, ya dentro de la ventana", () => {
    expect(findNextSongRegion(regions, 10)?.id).toBe("b");
    expect(findNextSongRegion(regions, 10)?.startSeconds).toBe(36);
    // Dentro de la ventana, B ya es la actual: la siguiente es C.
    expect(findNextSongRegion(regions, 38)?.id).toBe("c");
  });

  it("«anterior» desde la ventana va a la saliente", () => {
    expect(findPreviousSongRegion(regions, 38)?.id).toBe("a");
  });

  it("la canción activa en la ventana es la entrante; fuera, la de siempre", () => {
    expect(regionAtSeconds(regions, 10)?.id).toBe("a");
    expect(regionAtSeconds(regions, 36)?.id).toBe("b");
    expect(regionAtSeconds(regions, 39.9)?.id).toBe("b");
    expect(regionAtSeconds(regions, 40)?.id).toBe("b");
    expect(regionAtSeconds(regions, 78)?.id).toBe("c");
    expect(regionAtSeconds(regions, 500)).toBeUndefined();
  });

  it("el indicador de la unión añade los segundos solo si hay crossfade", () => {
    const t = (key: string, o?: Record<string, unknown>) => `${key}:${o?.seconds}`;
    expect(crossfadeLinkSuffix(t, { crossfadeSeconds: 4 })).toBe(" · transport.medley.crossfadeBadge:4");
    expect(crossfadeLinkSuffix(t, { crossfadeSeconds: 2.5 })).toContain(":2.5");
    expect(crossfadeLinkSuffix(t, {})).toBe("");
    expect(crossfadeLinkSuffix(t, null)).toBe("");
  });
});

describe("sufijo con la forma del crossfade", () => {
  const t = (key: string, options?: Record<string, unknown>) =>
    options ? `${key}:${options.seconds}:${options.shape ?? ""}` : key;

  it("sin forma o con la de por defecto, el de siempre", () => {
    expect(crossfadeLinkSuffix(t, { crossfadeSeconds: 4, crossfadeShape: { curve: "equalPower", crossing: 0.5 } })).toBe(
      " · transport.medley.crossfadeBadge:4:",
    );
  });

  it("con otra curva o cruce, lo dice", () => {
    expect(crossfadeLinkSuffix(t, { crossfadeSeconds: 4, crossfadeShape: { curve: "linear", crossing: 0.5 } })).toBe(
      " · transport.medley.crossfadeBadgeShaped:4:transport.menu.crossfadecurvelinear",
    );
    expect(crossfadeLinkSuffix(t, { crossfadeSeconds: 4, crossfadeShape: { curve: "sCurve", crossing: 0.65 } })).toContain(
      "crossfadecurvescurve, transport.menu.crossfadecrossinglate",
    );
  });
});
