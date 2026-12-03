import { describe, expect, it } from "vitest";

import { planMedleyTransposes, shortestShift } from "./medleyKeys";

const song = (startKey: string | null, transpose = 0, endKey: string | null = null) => ({
  startKey,
  endKey: endKey ?? startKey,
  transpose,
});

describe("planMedleyTransposes", () => {
  it("keep deja cada canción como está", () => {
    expect(planMedleyTransposes([song("C", 1), song("E", -2)], "keep")).toEqual([1, -2]);
  });

  it("first lleva todas al tono de la primera por el camino más corto", () => {
    // G, A (−2), F (+2), Em (relativo de G: 0).
    expect(planMedleyTransposes([song("G"), song("A"), song("F"), song("Em")], "first")).toEqual([
      0, -2, 2, 0,
    ]);
  });

  it("first respeta la transposición que ya tiene la primera", () => {
    // La primera suena en A (G +2); la segunda, en D, llega a A por el camino corto (−5).
    expect(planMedleyTransposes([song("G", 2), song("D")], "first")).toEqual([2, -5]);
  });

  it("smooth elige un vecino Camelot con el menor cambio", () => {
    // Tras C, una canción en D: C está a −2, F a +3 y G a +5; gana C.
    expect(planMedleyTransposes([song("C"), song("D")], "smooth")).toEqual([0, -2]);
    // Tras C, una en G ya es vecina: no se toca.
    expect(planMedleyTransposes([song("C"), song("G")], "smooth")).toEqual([0, 0]);
    // Tras C, Am (relativo) tampoco.
    expect(planMedleyTransposes([song("C"), song("Am")], "smooth")).toEqual([0, 0]);
  });

  it("smooth enlaza con donde ACABA la anterior (sus modulaciones)", () => {
    // La primera empieza en C y acaba en D: la siguiente, en D, no se toca.
    expect(planMedleyTransposes([song("C", 0, "D"), song("D")], "smooth")).toEqual([0, 0]);
  });

  it("smooth y lift cuentan el último cambio de tono de la anterior", () => {
    // La primera, en C, acaba con un cambio de tono +2 (suena en D): la
    // siguiente, en D, ya enlaza; y lift sube desde D, no desde C.
    const endsUp = { ...song("C"), endPitchOffset: 2 };
    expect(planMedleyTransposes([endsUp, song("D")], "smooth")).toEqual([0, 0]);
    expect(planMedleyTransposes([endsUp, song("D")], "lift")).toEqual([0, 1]);
  });

  it("lift sube un semitono (o un tono) en cada canción", () => {
    expect(planMedleyTransposes([song("C"), song("C"), song("C")], "lift")).toEqual([0, 1, 2]);
    expect(planMedleyTransposes([song("C"), song("C")], "lift", 2)).toEqual([0, 2]);
  });

  it("una canción sin nota se queda como está y no rompe el enlace", () => {
    expect(planMedleyTransposes([song("C"), song(null, 3), song("D")], "first")).toEqual([0, 3, -2]);
  });
});

describe("shortestShift", () => {
  it("va por el lado corto", () => {
    expect(shortestShift(0, 7)).toBe(-5);
    expect(shortestShift(0, 5)).toBe(5);
    expect(shortestShift(11, 1)).toBe(2);
  });
});
