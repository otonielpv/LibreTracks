// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "../../../shared/i18n";

const api = vi.hoisted(() => ({
  readCueFiles: vi.fn(),
  saveCueItem: vi.fn(),
  saveCuePack: vi.fn(),
  placeCueItems: vi.fn(),
  listCueLibrary: vi.fn(),
}));
const picker = vi.hoisted(() => ({
  pickFilesForImport: vi.fn(),
}));
const mobile = vi.hoisted(() => ({ value: false }));

vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  ...api,
  get isMobileApp() {
    return mobile.value;
  },
}));
vi.mock("../library/mobileFilePicker", () => picker);
const alertDialog = vi.hoisted(() => vi.fn());
vi.mock("../../../shared/dialog/dialogService", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  alertDialog,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

import type { CueItem } from "../desktopApi";
import { classifyDroppedPaths } from "../library/dragDrop";
import { useApplyCuesStore } from "./applyCuesStore";
import { CueImportDialog } from "./CueImportDialog";
import { pickCueFiles, previewCueFiles, routeCueDrop, type CueDropContext } from "./cueFiles";
import { useCueImportStore, resetCueImportStore } from "./cueImportStore";
import { createCueLibraryHandlers } from "./cueLibraryHandlers";
import { resetCueLibraryStore, useCueLibraryStore } from "./cueLibraryStore";

const item = (id: string): CueItem => ({ id, name: id, group: "", body: { type: "midi", events: [] } }) as never;

function setup() {
  const handlers = createCueLibraryHandlers({
    runAction: async (work) => work(),
    applyPlaybackSnapshot: vi.fn(),
    setStatus: vi.fn(),
    translate: (key) => key,
    refreshSongView: vi.fn(async () => undefined),
    getSong: () => null,
    promptText: async () => null,
  });
  useCueLibraryStore.getState().setHandlers(handlers);
}

function context(over: Partial<CueDropContext> & { at?: Element | null }): CueDropContext {
  const { at, ...rest } = over;
  document.elementFromPoint = () => (at ?? null) as Element | null;
  return {
    paths: ["C:/x/a.mid"],
    position: { x: 10, y: 10 },
    resolveDrop: () => ({ isOverTimeline: true, dropSeconds: 7.25, targetTrackId: "t1" }),
    isMidiTrack: (id) => id === "t1",
    isAutomationTrack: () => false,
    regionAt: () => null,
    ...rest,
  };
}

describe("cue files: drop, import and picker", () => {
  beforeEach(() => {
    Object.values(api).forEach((fn) => fn.mockReset());
    Object.values(picker).forEach((fn) => fn.mockReset());
    mobile.value = false;
    alertDialog.mockReset();
    resetCueLibraryStore();
    resetCueImportStore();
    useApplyCuesStore.setState({ target: null, editing: null });
    setup();
  });
  afterEach(() => cleanup());

  it("C1: .mid/.alc/.ltcues are cues; .als only where cues are wanted; with audio it is mixed", () => {
    for (const file of ["a.mid", "a.midi", "a.alc", "a.ltcues"]) {
      expect(classifyDroppedPaths([`C:/x/${file}`]).kind).toBe("cues");
    }
    expect(classifyDroppedPaths(["C:/x/p.als"]).kind).toBe("external");
    expect(classifyDroppedPaths(["C:/x/p.als"], "cues").kind).toBe("cues");
    expect(classifyDroppedPaths(["C:/x/a.mid", "C:/x/b.wav"]).kind).toBe("mixed");
    expect(classifyDroppedPaths(["C:/x/b.wav"]).kind).toBe("audio");
  });

  it("C2: a .mid over the panel shows the preview; saving calls save_cue_item per item", async () => {
    const panel = document.createElement("div");
    panel.className = "lt-cue-library";
    document.body.appendChild(panel);
    api.readCueFiles.mockResolvedValue({ items: [item("a"), item("b")], rules: [], warnings: [{ code: "sysexSkipped", file: "a.mid", count: 2, detail: "" }] });
    api.saveCueItem.mockResolvedValue({ items: [], packs: [] });
    expect(routeCueDrop(context({ at: panel }))).toBe(true);
    await vi.waitFor(() => expect(useCueImportStore.getState().request).not.toBeNull());
    render(<CueImportDialog />);
    expect(screen.getByRole("note")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByText(/Add to library|Añadir a la biblioteca/));
    });
    expect(api.saveCueItem).toHaveBeenCalledTimes(2);
    panel.remove();
  });

  it("C3: an .alc over a MIDI lane places on that lane at the drop instant", async () => {
    const lane = document.createElement("div");
    lane.className = "lt-track-lane";
    api.readCueFiles.mockResolvedValue({ items: [item("a")], rules: [], warnings: [] });
    api.placeCueItems.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
    });
    expect(routeCueDrop(context({ paths: ["C:/x/a.alc"], at: lane }))).toBe(true);
    await vi.waitFor(() => expect(api.placeCueItems).toHaveBeenCalled());
    const arg = api.placeCueItems.mock.calls[0][0];
    expect(arg.targetTrackId).toBe("t1");
    expect(arg.requests[0].atSeconds).toBe(7.25);
  });

  it("C4: a .ltcues with rules on a song offers both options; Apply opens the apply dialog", async () => {
    const pack = { format: "libretracks-cues", version: 1, id: "p9", name: "Pack", items: [item("a")], rules: [{ id: "r", itemIds: ["a"], anchor: { type: "songStart" }, offset: { unit: "quarters", count: 0 } }], scenes: [] };
    api.readCueFiles.mockResolvedValue({ items: pack.items, rules: pack.rules, warnings: [], packName: "Pack", scenes: [] });
    api.saveCuePack.mockImplementation(async (saved: { id: string }) => ({ items: [], packs: [{ ...pack, ...saved }] }));
    expect(routeCueDrop(context({ paths: ["C:/x/p.ltcues"], regionAt: () => "r1" }))).toBe(true);
    await vi.waitFor(() => expect(useCueImportStore.getState().request?.regionId).toBe("r1"));
    render(<CueImportDialog />);
    expect(screen.getByText(/Add to library|Añadir a la biblioteca/)).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByText(/Apply to this song|Aplicar a esta canción/));
    });
    expect(api.saveCuePack).toHaveBeenCalled();
    expect(useApplyCuesStore.getState().target?.regionIds).toEqual(["r1"]);
  });

  it("D12: an .als on an audio lane stays a project import; on a MIDI lane it is cues", () => {
    const row = (id: string) => {
      const r = document.createElement("div");
      r.setAttribute("data-track-id", id);
      const lane = document.createElement("div");
      lane.className = "lt-track-lane";
      r.appendChild(lane);
      document.body.appendChild(r);
      return { lane, r };
    };
    api.readCueFiles.mockResolvedValue({ items: [item("a")], rules: [], warnings: [] });
    api.placeCueItems.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
    });
    const audio = row("audio1");
    expect(routeCueDrop(context({ paths: ["C:/x/p.als"], at: audio.lane }))).toBe(false);
    const midi = row("t1");
    expect(routeCueDrop(context({ paths: ["C:/x/p.als"], at: midi.lane }))).toBe(true);
    audio.r.remove();
    midi.r.remove();
  });

  it("importing the same .ltcues twice finds each pack by its own id", async () => {
    api.saveCuePack.mockImplementation(async (pack: { id: string; name: string }) => ({
      items: [],
      packs: [{ ...pack, id: "old", name: "Pack" }, pack],
    }));
    const preview = { items: [item("a")], rules: [{ id: "r" } as never], warnings: [] };
    const handlers = useCueLibraryStore.getState().handlers!;
    const first = await handlers.saveImported(preview as never, "Pack");
    expect(first?.id).not.toBe("old");
    expect(first?.id).toBe(api.saveCuePack.mock.calls[0][0].id);
  });

  it("a .ltcues dropped on the timeline asks where: place here on a chosen MIDI track", async () => {
    api.readCueFiles.mockResolvedValue({ items: [item("a")], rules: [], warnings: [] });
    api.placeCueItems.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
    });
    expect(routeCueDrop(context({ paths: ["C:/x/p.ltcues"], resolveDrop: () => ({ isOverTimeline: true, dropSeconds: 12, targetTrackId: null }) }))).toBe(true);
    await vi.waitFor(() => expect(useCueImportStore.getState().request?.dropSeconds).toBe(12));
    render(<CueImportDialog tracks={[{ id: "m1", name: "Keys", kind: "midi" } as never]} />);
    fireEvent.change(screen.getByLabelText(/MIDI track|Pista MIDI/), { target: { value: "m1" } });
    await act(async () => {
      fireEvent.click(screen.getByText(/Place here|Colocar aquí/));
    });
    const arg = api.placeCueItems.mock.calls[0][0];
    expect(arg.targetTrackId).toBe("m1");
    expect(arg.requests[0].atSeconds).toBe(12);
  });

  it("a pack with rules never offers Place here (it would stack every cue at one instant)", async () => {
    api.readCueFiles.mockResolvedValue({
      items: [item("a")],
      rules: [{ id: "r", anchor: { type: "songStart" }, offset: { unit: "quarters", count: 0 }, itemIds: ["a"] }],
      warnings: [],
    });
    routeCueDrop(context({ paths: ["C:/x/p.ltcues"], resolveDrop: () => ({ isOverTimeline: true, dropSeconds: 12, targetTrackId: null }) }));
    await vi.waitFor(() => expect(useCueImportStore.getState().request).not.toBeNull());
    render(<CueImportDialog tracks={[]} />);
    expect(screen.queryByText(/Place here|Colocar aquí/)).toBeNull();
  });

  it("does not take audio drops", () => {
    expect(routeCueDrop(context({ paths: ["C:/x/a.wav"] }))).toBe(false);
    expect(routeCueDrop(context({ paths: ["C:/x/a.mid", "C:/x/a.wav"] }))).toBe(false);
  });

  it("C6: the mobile picker returns the paths of the cue files only", async () => {
    mobile.value = true;
    picker.pickFilesForImport.mockResolvedValue(
      ["a.mid", "notes.txt", "p.ltcues"].map((name) => ({ name, stage: async () => `staged/${name}` })),
    );
    expect(await pickCueFiles()).toEqual(["staged/a.mid", "staged/p.ltcues"]);
    expect(picker.pickFilesForImport).toHaveBeenCalledWith(true);
    expect(alertDialog).toHaveBeenCalledOnce();
    expect(alertDialog.mock.calls[0][0]).toContain("notes.txt");
  });

  it("a damaged file is reported by its name instead of failing in silence", async () => {
    api.readCueFiles.mockRejectedValue("cabecera MIDI inválida");
    await previewCueFiles(["C:/x/broken.mid"]);
    expect(alertDialog.mock.calls[0][0]).toMatch(/broken\.mid/);
    expect(alertDialog.mock.calls[0][0]).not.toMatch(/C:|cabecera/);
  });
});
