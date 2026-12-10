import { describe, expect, it } from "vitest";

import { externalProjectName } from "./songPackageImport";

describe("externalProjectName", () => {
  it("uses the project file name without folder or extension", () => {
    expect(externalProjectName("/private/var/Mi Proyecto/Mi Cancion.als")).toBe("Mi Cancion");
    expect(externalProjectName("C:\\Music\\Set\\Cancion.v2.rpp")).toBe("Cancion.v2");
  });

  it("falls back to a generic name when there is no stem", () => {
    expect(externalProjectName("/x/.als")).toBe("Proyecto importado");
    expect(externalProjectName("")).toBe("Proyecto importado");
  });
});
