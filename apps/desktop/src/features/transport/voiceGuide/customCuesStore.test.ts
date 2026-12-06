import { beforeEach, describe, expect, it, vi } from "vitest";

const listCustomVoiceCues = vi.fn();
vi.mock("../desktopApi", () => ({
  listCustomVoiceCues: () => listCustomVoiceCues(),
  openCustomCuesFolder: async () => "/datos/custom-cues",
}));

import { customCueLabel, useCustomCuesStore } from "./customCuesStore";

describe("anuncios personalizados", () => {
  beforeEach(() => {
    useCustomCuesStore.setState({ cues: [], loaded: false });
    listCustomVoiceCues.mockReset();
  });

  it("la lista viene de la carpeta", async () => {
    listCustomVoiceCues.mockResolvedValue([
      { name: "subir_intensidad_fuerte", label: "Subir intensidad fuerte" },
    ]);
    const cues = await useCustomCuesStore.getState().refresh();
    expect(cues).toHaveLength(1);
    expect(useCustomCuesStore.getState().loaded).toBe(true);
    expect(customCueLabel("subir_intensidad_fuerte")).toBe("Subir intensidad fuerte");
  });

  it("un fallo deja la lista que había", async () => {
    useCustomCuesStore.setState({ cues: [{ name: "a", label: "A" }] });
    listCustomVoiceCues.mockRejectedValue(new Error("sin backend"));
    expect(await useCustomCuesStore.getState().refresh()).toEqual([{ name: "a", label: "A" }]);
  });

  it("una marca cuyo archivo ya no está sigue teniendo nombre", () => {
    expect(customCueLabel("todos-arriba_ya")).toBe("Todos arriba ya");
    expect(customCueLabel(null)).toBe("");
  });
});
