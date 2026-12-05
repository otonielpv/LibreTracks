import { describe, expect, it } from "vitest";

import {
  createSketchDensity,
  DESKTOP_INITIAL_MS_PER_COLUMN,
  MOBILE_INITIAL_MS_PER_COLUMN,
  SKETCH_MAX_COLUMN_PX,
  SKETCH_MIN_COLUMN_PX,
} from "./sketchDensity";

// Pistas visibles: 10 en un carril de 1333 px (Tab A7), 16 en 1920 px (PC).
const TABLET_SCREEN = 10 * 1333;
const PC_SCREEN = 16 * 1920;

describe("createSketchDensity", () => {
  it("parte de lo medido: fino en PC, grueso en la Tab A7", () => {
    expect(createSketchDensity(DESKTOP_INITIAL_MS_PER_COLUMN).columnPx(PC_SCREEN)).toBe(2);
    expect(createSketchDensity(MOBILE_INITIAL_MS_PER_COLUMN).columnPx(TABLET_SCREEN)).toBe(6);
  });

  it("un móvil rápido acaba afinando el relleno en pocos frames", () => {
    const density = createSketchDensity(MOBILE_INITIAL_MS_PER_COLUMN);
    // Dispositivo 4 veces más rápido que la Tab A7.
    for (let frame = 0; frame < 20; frame += 1) {
      density.record(5000 * (MOBILE_INITIAL_MS_PER_COLUMN / 4), 5000);
      density.endFrame();
    }
    expect(density.columnPx(TABLET_SCREEN)).toBe(2);
  });

  it("un equipo que resulta lento lo engruesa para no comerse el frame", () => {
    const density = createSketchDensity(DESKTOP_INITIAL_MS_PER_COLUMN);
    for (let frame = 0; frame < 20; frame += 1) {
      density.record(5000 * DESKTOP_INITIAL_MS_PER_COLUMN * 5, 5000);
      density.endFrame();
    }
    expect(density.columnPx(PC_SCREEN)).toBeGreaterThanOrEqual(7);
  });

  it("no aprende de frames con poco relleno (ruido del reloj)", () => {
    const density = createSketchDensity(DESKTOP_INITIAL_MS_PER_COLUMN);
    density.record(0.1, 50); // 0,1 ms en 50 columnas: un tic del reloj
    density.endFrame();
    expect(density.msPerColumn()).toBe(DESKTOP_INITIAL_MS_PER_COLUMN);
  });

  it("se queda entre los límites", () => {
    expect(createSketchDensity(0).columnPx(PC_SCREEN)).toBe(SKETCH_MIN_COLUMN_PX);
    expect(createSketchDensity(1).columnPx(PC_SCREEN)).toBe(SKETCH_MAX_COLUMN_PX);
  });
});
