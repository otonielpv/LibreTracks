// @vitest-environment jsdom
import { describe, expect, it } from "vitest";

import { opaqueBackground, readScrollEnds, scrollAxis } from "./scrollHintGeometry";

const box = (patch: Partial<Record<string, number>> = {}) => ({
  scrollWidth: 400,
  clientWidth: 200,
  scrollHeight: 40,
  clientHeight: 40,
  scrollLeft: 0,
  scrollTop: 0,
  ...patch,
});

describe("scrollAxis", () => {
  it("tells a row from a column", () => {
    expect(scrollAxis(box(), { overflowX: "auto", overflowY: "hidden" })).toBe("x");
    expect(
      scrollAxis(box({ scrollWidth: 200, scrollHeight: 90 }), { overflowX: "hidden", overflowY: "auto" }),
    ).toBe("y");
  });

  it("gives no hint when all of it fits or it cannot be scrolled", () => {
    expect(scrollAxis(box({ scrollWidth: 202 }), { overflowX: "auto", overflowY: "auto" })).toBeNull();
    expect(scrollAxis(box(), { overflowX: "hidden", overflowY: "visible" })).toBeNull();
  });
});

describe("readScrollEnds", () => {
  it("points only where content is hidden", () => {
    expect(readScrollEnds(box(), "x")).toEqual({ start: false, end: true });
    expect(readScrollEnds(box({ scrollLeft: 100 }), "x")).toEqual({ start: true, end: true });
    expect(readScrollEnds(box({ scrollLeft: 199 }), "x")).toEqual({ start: true, end: false });
  });
});

describe("opaqueBackground", () => {
  it("skips see-through layers up to the one that paints", () => {
    document.body.innerHTML =
      '<div style="background-color: rgb(10, 20, 30)"><div style="background-color: rgba(255, 0, 0, 0.2)"><i></i></div></div>';
    expect(opaqueBackground(document.querySelector("i")!)).toEqual([10, 20, 30]);
  });
});
