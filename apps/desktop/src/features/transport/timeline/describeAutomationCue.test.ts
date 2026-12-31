import { describe, expect, it } from "vitest";
import type { AutomationCueSummary } from "@libretracks/shared/models";

import { describeAutomationCue } from "./describeAutomationCue";

describe("describeAutomationCue", () => {
  it("names an action from a newer version instead of leaving a blank line", () => {
    const cue = {
      id: "c", name: "Cue", atSeconds: 1, enabled: true,
      actions: [{ type: "fromTheFuture" }],
    } as unknown as AutomationCueSummary;
    expect(describeAutomationCue(cue, null, (key) => key)).toContain(
      "transport.automation.actionUnknown",
    );
  });
});
