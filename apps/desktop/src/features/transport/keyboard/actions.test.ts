import { describe, expect, it } from "vitest";

import { SHORTCUT_ACTIONS, SHORTCUT_GROUP_ORDER } from "./actions";

describe("shortcut groups", () => {
  // The settings tab only draws the groups in SHORTCUT_GROUP_ORDER: one left
  // out works but nobody can see or change its keys (it happened to rhythm).
  it("lists the group of every action, once", () => {
    const used = new Set(SHORTCUT_ACTIONS.map((action) => action.group));
    expect([...SHORTCUT_GROUP_ORDER].sort()).toEqual([...used].sort());
  });
});
