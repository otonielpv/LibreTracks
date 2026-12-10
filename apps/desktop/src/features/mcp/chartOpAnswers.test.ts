import { describe, expect, it } from "vitest";

import { answerChartOp } from "./chartOpAnswers";

describe("mcp chart bridge", () => {
  it("answers with the result and keeps the request id", () => {
    const reply = answerChartOp({ id: "7", op: "parts", input: { chart: null, markers: [] } });
    expect(reply).toEqual({ id: "7", ok: true, value: { hasChart: false, sections: [], parts: [] } });
  });

  it("turns a failure into an error the assistant can read, never a throw", () => {
    const reply = answerChartOp({ id: "8", op: "nope", input: { chart: null, markers: [] } });
    expect(reply.ok).toBe(false);
    expect(reply.error).toContain("nope");
    const noChart = answerChartOp({ id: "9", op: "transpose", input: { chart: null, markers: [], semitones: 2 } });
    expect(noChart).toMatchObject({ id: "9", ok: false });
  });
});
