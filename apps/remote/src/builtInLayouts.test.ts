import { BUILT_IN_LAYOUT_IDS } from "@libretracks/shared/remoteLayouts";
import { describe, expect, it } from "vitest";

import { builtInLayout, shareRows, type LayoutScreen } from "./builtInLayouts";
import { LAYOUT_COLUMNS, normalizeLayout } from "./remoteLayout";
import { sameDesign } from "./layoutLibrary";

const screens: LayoutScreen[] = [];
for (const [profile, narrow] of [["phone", true], ["phone", false], ["tablet", false]] as const) {
  for (let rows = 10; rows <= 90; rows += 1) screens.push({ profile, narrow, rows });
}

/** Below this a layout scrolls instead of squeezing its widgets. */
const MIN_ROWS = 26;

const where = (tab: string, type: string, screen: LayoutScreen) => `${tab}/${type} at ${JSON.stringify(screen)}`;

describe("built-in layouts", () => {
  it("shares rows out exactly", () => {
    expect(shareRows(20, [3, 5, 5, 4])).toHaveLength(4);
    for (let rows = 10; rows < 70; rows += 1) {
      expect(shareRows(rows, [3, 5, 5, 4, 4, 3]).reduce((a, b) => a + b)).toBe(rows);
    }
  });

  it.each(BUILT_IN_LAYOUT_IDS)("%s: inside the grid, no overlaps, on any screen", (id) => {
    const problems: string[] = [];
    for (const screen of screens) {
      for (const tab of builtInLayout(id, screen).tabs) {
        const taken = new Set<number>();
        expect(new Set(tab.widgets.map((widget) => widget.id)).size).toBe(tab.widgets.length);
        for (const { type, x, y, w, h } of tab.widgets) {
          const inside = x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= LAYOUT_COLUMNS;
          if (!inside || ![x, y, w, h].every(Number.isInteger)) problems.push(where(tab.name, type, screen));
          for (let row = y; row < y + h; row += 1) {
            for (let column = x; column < x + w; column += 1) {
              const cell = row * LAYOUT_COLUMNS + column;
              if (taken.has(cell)) problems.push(`overlap: ${where(tab.name, type, screen)}`);
              taken.add(cell);
            }
          }
        }
      }
    }
    expect(problems).toEqual([]);
  });

  it.each(["builtin-singer", "builtin-stage", "builtin-director", "builtin-drummer", "builtin-mixer"] as const)(
    "%s: the first tab fills the screen without scrolling",
    (id) => {
      for (const screen of screens.filter(({ rows }) => rows >= MIN_ROWS && rows <= 60)) {
        const [first] = builtInLayout(id, screen).tabs;
        const bottom = Math.max(...first.widgets.map((widget) => widget.y + widget.h));
        expect(bottom, JSON.stringify(screen)).toBe(screen.rows);
      }
    },
  );

  // Saving one sends it through the same cleaning as any layout.
  it.each(BUILT_IN_LAYOUT_IDS)("%s survives being saved", (id) => {
    for (const screen of screens) {
      const layout = builtInLayout(id, screen);
      expect(sameDesign(normalizeLayout(JSON.parse(JSON.stringify(layout))), layout), JSON.stringify(screen)).toBe(true);
    }
  });
});
