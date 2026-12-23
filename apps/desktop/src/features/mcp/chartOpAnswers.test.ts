import { describe, expect, it } from "vitest";

import type { SongView } from "@libretracks/shared/models";

import { useSongStore } from "../transport/songStore";
import { answerChartOp } from "./chartOpAnswers";

describe("mcp chart bridge", () => {
  it("answers with the result and keeps the request id", () => {
    const reply = answerChartOp({ id: "7", op: "parts", input: { chart: null, markers: [] } });
    expect(reply).toEqual({ id: "7", ok: true, value: { hasChart: false, sections: [], parts: [] } });
  });

  it("names a song to upload as the app's own export does, or says it is not loaded", () => {
    const request = {
      id: "1",
      op: "package_name",
      input: { chart: null, markers: [], regionId: "r1" },
    };
    useSongStore.setState({ song: null });
    expect(answerChartOp(request)).toMatchObject({ ok: false });
    useSongStore.setState({
      song: {
        bpm: 72,
        timeSignature: "4/4",
        tempoMarkers: [],
        regions: [
          { id: "r1", name: "Tu hijo soy", startSeconds: 0, endSeconds: 60, key: "G", transposeSemitones: 2 },
        ],
      } as unknown as SongView,
    });
    expect(answerChartOp(request)).toEqual({
      id: "1",
      ok: true,
      value: { fileName: "Tu hijo soy [72bpm A 4-4].ltpkg" },
    });
    expect(answerChartOp({ ...request, input: { ...request.input, regionId: "nope" } })).toMatchObject({ ok: false });
    useSongStore.setState((state) => ({ song: { ...state.song!, title: "Domingo: noche" } }));
    expect(answerChartOp({ ...request, input: { ...request.input, regionId: null } })).toMatchObject({
      ok: true,
      value: { fileName: expect.stringMatching(/^Domingo.*noche\.ltset$/) },
    });
    useSongStore.setState({ song: null });
  });

  it("turns a failure into an error the assistant can read, never a throw", () => {
    const reply = answerChartOp({ id: "8", op: "nope", input: { chart: null, markers: [] } });
    expect(reply.ok).toBe(false);
    expect(reply.error).toContain("nope");
    const noChart = answerChartOp({ id: "9", op: "transpose", input: { chart: null, markers: [], semitones: 2 } });
    expect(noChart).toMatchObject({ id: "9", ok: false });
  });
});
