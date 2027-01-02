import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { calculatePopoverAnchor } from "./popoverPosition";

/** The rule of a class in a stylesheet. */
function rule(path: string, selector: string): string {
  const css = readFileSync(resolve(__dirname, path), "utf8").replace(/\r\n/g, "\n");
  const start = css.indexOf(`\n${selector} {`);
  expect(start).toBeGreaterThan(-1);
  return css.slice(start, css.indexOf("\n}", start));
}

describe("the height JS gives a floating panel", () => {
  it("covers its padding and border, so it ends where it was told to", () => {
    for (const selector of [".lt-pads-popover", ".lt-context-menu"]) {
      expect(rule("../../../shared/styles.css", selector)).toContain("box-sizing: border-box");
    }
  });
});

describe("calculatePopoverAnchor", () => {
  it("opens below controls near the top bar", () => {
    expect(
      calculatePopoverAnchor(
        { top: 40, bottom: 70, left: 100 },
        300,
        420,
        1200,
        800,
      ),
    ).toMatchObject({ placement: "below", top: 76, left: 100 });
  });

  it("opens above Live View controls near the bottom edge", () => {
    const anchor = calculatePopoverAnchor(
      { top: 720, bottom: 760, left: 1100 },
      300,
      420,
      1280,
      800,
    );

    expect(anchor.placement).toBe("above");
    expect(anchor.top).toBe(294);
    expect(anchor.left).toBe(968);
    expect(anchor.maxHeight).toBe(702);
  });

  it("keeps a tall panel clear of the bottom safe area", () => {
    // iPhone 13 landscape: 390 px tall, home indicator inset of 21 px.
    const anchor = calculatePopoverAnchor(
      { top: 20, bottom: 56, left: 600 },
      300,
      900,
      844,
      390,
      21,
    );

    expect(anchor.placement).toBe("below");
    expect(anchor.top + anchor.maxHeight).toBeLessThanOrEqual(390 - 21 - 12);
  });
});

