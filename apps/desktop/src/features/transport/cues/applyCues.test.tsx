// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "../../../shared/i18n";

const api = vi.hoisted(() => ({
  previewCuePack: vi.fn(),
  applyCuePack: vi.fn(),
  captureCuePack: vi.fn(),
  saveCuePack: vi.fn(),
  listCueLibrary: vi.fn(),
}));
vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  ...api,
}));

import type { CuePack } from "../desktopApi";
import { useSongStore } from "../songStore";
import { ApplyCuesDialog } from "./ApplyCuesDialog";
import { CuePackEditor, offsetToQuarters } from "./CuePackEditor";
import { openApplyCuesToAll, saveSongCuesAsPack } from "./applyCuesActions";
import { quartersPerBar, resetApplyCuesStore, useApplyCuesStore } from "./applyCuesStore";
import { createCueLibraryHandlers } from "./cueLibraryHandlers";
import { resetCueLibraryStore, useCueLibraryStore } from "./cueLibraryStore";

const pack: CuePack = {
  format: "libretracks-cues",
  version: 1,
  id: "p1",
  name: "ProPresenter",
  items: [{ id: "i1", name: "Cambio", group: "", body: { type: "midi", events: [] } } as never],
  rules: [
    { id: "r1", itemIds: ["i1"], anchor: { type: "songStart" }, offset: { unit: "quarters", count: 6 } },
  ],
  scenes: [],
};

function setup() {
  const handlers = createCueLibraryHandlers({
    runAction: async (work) => work(),
    applyPlaybackSnapshot: vi.fn(),
    setStatus: vi.fn(),
    translate: (key) => key,
    refreshSongView: vi.fn(async () => undefined),
    getSong: () => useSongStore.getState().song,
    promptText: async () => null,
  });
  useCueLibraryStore.getState().setHandlers(handlers);
  useCueLibraryStore.getState().setData({ items: [], packs: [pack] });
  return handlers;
}

describe("apply cues and pack editor", () => {
  beforeEach(() => {
    Object.values(api).forEach((fn) => fn.mockReset());
    api.listCueLibrary.mockResolvedValue({ items: [], packs: [pack] });
    resetCueLibraryStore();
    resetApplyCuesStore();
  });
  afterEach(() => {
    cleanup();
    useSongStore.setState({ song: null });
  });

  it("C1: a bar of 3/4 is 3 beats; the editor saves offsets in beats", async () => {
    expect(quartersPerBar("3/4")).toBe(3);
    expect(quartersPerBar("6/8")).toBe(3);
    expect(offsetToQuarters(2, "bars", 3)).toBe(6);
    setup();
    api.saveCuePack.mockResolvedValue({ items: [], packs: [pack] });
    act(() => useApplyCuesStore.getState().edit(pack, 3));
    render(<CuePackEditor />);
    // 6 beats in 3/4 shows as 2 bars; change it to 1 bar = 3 beats.
    const offset = screen.getByLabelText(/Offset|Desplazamiento/) as HTMLInputElement;
    expect(offset.value).toBe("2");
    fireEvent.change(offset, { target: { value: "1" } });
    await act(async () => {
      fireEvent.click(screen.getByText(/^(Save|Guardar)$/));
    });
    const saved = api.saveCuePack.mock.calls[0][0] as CuePack;
    expect(saved.rules[0].offset).toEqual({ unit: "quarters", count: 3 });
  });

  it("C2: «Aplicar a todo el setlist» opens the dialog with every song", () => {
    useSongStore.setState({ song: { regions: [{ id: "a" }, { id: "b" }] } as never });
    openApplyCuesToAll("p1");
    expect(useApplyCuesStore.getState().target).toEqual({ regionIds: ["a", "b"], packId: "p1" });
  });

  it("C3: dialog shows the counters and a no-markers warning; confirm applies", async () => {
    setup();
    api.previewCuePack.mockResolvedValue({
      songs: [
        { regionId: "a", regionName: "Uno", toPlace: [{}, {}], toReplace: [{}], kept: [{}, {}, {}], noMatch: false },
        { regionId: "b", regionName: "Dos", toPlace: [], toReplace: [], kept: [], noMatch: true },
      ],
      unresolved: [],
    });
    api.applyCuePack.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 2, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
      songsWithoutMatch: [],
      kept: 3,
      replaced: 1,
    });
    act(() => useApplyCuesStore.getState().show({ regionIds: ["a", "b"], packId: "p1" }));
    await act(async () => {
      render(<ApplyCuesDialog tracks={[]} />);
    });
    expect(screen.getByText(/2.*1.*3/)).toBeTruthy();
    expect(screen.getByRole("alert")).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByText(/^(Apply|Aplicar)$/));
    });
    expect(api.applyCuePack).toHaveBeenCalledWith({ pack, regionIds: ["a", "b"], assignments: undefined, targetTrackId: null });
  });

  it("the chosen MIDI track is sent when applying", async () => {
    setup();
    api.previewCuePack.mockResolvedValue({ songs: [{ regionId: "a", regionName: "Uno", toPlace: [{}], toReplace: [], kept: [], noMatch: false }], unresolved: [] });
    api.applyCuePack.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
      songsWithoutMatch: [], kept: 0, replaced: 0,
    });
    act(() => useApplyCuesStore.getState().show({ regionIds: ["a"], packId: "p1" }));
    await act(async () => {
      render(<ApplyCuesDialog tracks={[{ id: "m1", name: "Luces", kind: "midi" } as never, { id: "a1", name: "Bajo", kind: "audio" } as never]} />);
    });
    expect(screen.queryByText("Bajo")).toBeNull();
    fireEvent.change(screen.getByLabelText(/MIDI track|Pista MIDI/), { target: { value: "m1" } });
    await act(async () => {
      fireEvent.click(screen.getByText(/^(Apply|Aplicar)$/));
    });
    expect(api.applyCuePack.mock.calls[0][0].targetTrackId).toBe("m1");
  });

    it("C4: saving a song's cues as a pack opens the editor with the deduced rules", async () => {
    setup();
    useSongStore.setState({ song: { timeSignature: "3/4", regions: [{ id: "a", startSeconds: 0, endSeconds: 60 }], midiClips: [], automationCues: [] } as never });
    api.captureCuePack.mockResolvedValue(pack);
    await saveSongCuesAsPack("a");
    const editing = useApplyCuesStore.getState().editing;
    expect(editing?.pack.rules).toEqual(pack.rules);
    expect(editing?.beatsPerBar).toBe(3);
  });
});
