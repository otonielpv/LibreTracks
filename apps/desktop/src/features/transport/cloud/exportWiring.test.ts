import { describe, expect, it, vi } from "vitest";

vi.mock("./cloudFlows", () => ({
  exportAskingWhere: vi.fn(),
  finishExportWithChoice: vi.fn(),
}));

import type { SongView } from "@libretracks/shared/models";

import { exportAskingWhere, finishExportWithChoice } from "./cloudFlows";
import { confirmSessionExport, confirmSongExport } from "./exportWiring";

describe("confirmSessionExport", () => {
  it("names the set by its title alone, without the first song's tempo or meter", () => {
    // The project bpm/timeSignature belong to the first song only; a set of
    // songs at 70, 71 and 72 bpm must not be labelled `[70bpm 4-4]`.
    const session = { title: "Test", bpm: 70, timeSignature: "4/4" };
    confirmSessionExport(session, vi.fn(), vi.fn())("full");

    expect(vi.mocked(finishExportWithChoice)).toHaveBeenCalledWith("Test.ltset", expect.any(Function));
  });

  it("prefers the project folder's name over a title nobody renamed", () => {
    const session = { title: "nueva-cancion", sessionName: "Reunión del domingo" };
    confirmSessionExport(session, vi.fn(), vi.fn())("full");

    expect(vi.mocked(finishExportWithChoice).mock.lastCall![0]).toBe("Reunión del domingo.ltset");
  });

  it("hands the cloud name to a local export too, for the save dialog", () => {
    const runExport = vi.fn();
    confirmSessionExport({ title: "Reunión del domingo" }, runExport, vi.fn())("full", true);
    const [fileName, run] = vi.mocked(finishExportWithChoice).mock.lastCall!;
    void run();

    expect(fileName).toBe("Reunión del domingo.ltset");
    expect(runExport).toHaveBeenCalledWith("full", undefined, true, fileName);
  });
});

describe("confirmSongExport", () => {
  it("hands the cloud name to a local export too, for the save dialog", () => {
    const song = {
      bpm: 72,
      timeSignature: "4/4",
      tempoMarkers: [],
      regions: [{ id: "r1", name: "Cuán grande es Él", startSeconds: 0, endSeconds: 60, key: "Am", transposeSemitones: 0 }],
    } as unknown as SongView;
    const runExport = vi.fn();
    confirmSongExport(song, runExport)("r1", true);
    const [, fileName, run] = vi.mocked(exportAskingWhere).mock.lastCall!;
    void run();

    expect(fileName).toBe("Cuán grande es Él [72bpm Am 4-4].ltpkg");
    expect(runExport).toHaveBeenCalledWith("r1", true, undefined, false, fileName);
  });
});
