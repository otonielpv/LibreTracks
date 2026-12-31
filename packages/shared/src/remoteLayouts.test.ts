import { describe, expect, it } from "vitest";

import {
  BUILT_IN_LAYOUT_IDS,
  BUILT_IN_LAYOUT_PREFIX,
  isBuiltInLayoutId,
  layoutIdFromSearch,
  remoteLayoutUrl,
} from "./remoteLayouts";

describe("remote layout links", () => {
  it("round-trips a layout through the address", () => {
    const url = remoteLayoutUrl("http://10.0.0.2:3030/", "builtin-singer");
    expect(url).toBe("http://10.0.0.2:3030/?layout=builtin-singer");
    expect(layoutIdFromSearch(new URL(url).search)).toBe("builtin-singer");
  });

  it("leaves the address alone without a layout", () => {
    expect(remoteLayoutUrl("http://10.0.0.2:3030", null)).toBe("http://10.0.0.2:3030");
    expect(layoutIdFromSearch("")).toBeNull();
  });

  it("ignores what cannot be a layout id", () => {
    expect(layoutIdFromSearch("?layout=")).toBeNull();
    expect(layoutIdFromSearch("?layout=../../x")).toBeNull();
  });

  it("keeps every built-in id under the reserved prefix", () => {
    expect(BUILT_IN_LAYOUT_IDS.every((id) => id.startsWith(BUILT_IN_LAYOUT_PREFIX))).toBe(true);
    expect(isBuiltInLayoutId("builtin-nope")).toBe(false);
  });
});
