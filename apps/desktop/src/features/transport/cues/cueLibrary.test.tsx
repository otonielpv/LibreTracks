// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "../../../shared/i18n";

const api = vi.hoisted(() => ({
  listCueLibrary: vi.fn(),
  captureCueItems: vi.fn(),
  captureCuePack: vi.fn(),
  saveCueItem: vi.fn(),
  saveCuePack: vi.fn(),
  placeCueItems: vi.fn(),
  updateCueItemMeta: vi.fn(),
  duplicateCueEntry: vi.fn(),
  deleteCueEntry: vi.fn(),
}));

vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  ...api,
}));

import type { CueItem } from "../desktopApi";
import { CueAssignDialog } from "./CueAssignDialog";
import { CueLibraryPanel } from "./CueLibraryPanel";
import { createCueLibraryHandlers } from "./cueLibraryHandlers";
import { resetCueLibraryStore, useCueLibraryStore } from "./cueLibraryStore";
import { saveItemsToCueLibrary } from "./saveToCueLibrary";

const item: CueItem = {
  id: "i1",
  name: "Entrada",
  group: "Intros",
  body: { type: "midi", events: [] },
} as unknown as CueItem;

function makeHandlers() {
  const setStatus = vi.fn();
  const handlers = createCueLibraryHandlers({
    runAction: async (work) => work(),
    applyPlaybackSnapshot: vi.fn(),
    setStatus,
    translate: (key) => key,
    refreshSongView: vi.fn(async () => undefined),
    getSong: () => null,
    promptText: async () => "Mi pack",
  });
  useCueLibraryStore.getState().setHandlers(handlers);
  return { handlers, setStatus };
}

function pointer(type: string, x: number, y: number) {
  const event = new Event(type, { bubbles: true }) as Event & Record<string, number>;
  Object.assign(event, { clientX: x, clientY: y, button: 0 });
  window.dispatchEvent(event);
}

describe("cue library", () => {
  beforeEach(() => {
    Object.values(api).forEach((fn) => fn.mockReset());
    api.listCueLibrary.mockResolvedValue({ items: [item], packs: [] });
    // Un place() que llega tras acabar el test no debe rechazar sin captura.
    api.placeCueItems.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 0, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 0, needsAssignment: [] },
    });
    resetCueLibraryStore();
  });
  afterEach(() => cleanup());

  it("C1: lists the library grouped", async () => {
    makeHandlers();
    await act(async () => {
      render(<CueLibraryPanel resolveDrop={() => ({ isOverTimeline: false, dropSeconds: 0, targetTrackId: null })} isMidiTrack={() => true} />);
    });
    expect(screen.getByText("Entrada")).toBeTruthy();
    expect(screen.getByText("Intros")).toBeTruthy();
  });

  it("C2: saving one selected clip captures and saves an item", async () => {
    makeHandlers();
    api.captureCueItems.mockResolvedValue([item]);
    api.saveCueItem.mockResolvedValue({ items: [item], packs: [] });
    saveItemsToCueLibrary([{ kind: "midi", id: "c1" }]);
    await vi.waitFor(() => expect(api.saveCueItem).toHaveBeenCalledWith(item));
    expect(api.captureCueItems).toHaveBeenCalledWith({ clipIds: ["c1"], cueIds: [] });
  });

  it("C3: dropping on a MIDI lane places on that track at the drop instant", async () => {
    makeHandlers();
    api.placeCueItems.mockResolvedValue({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 0, needsAssignment: [] },
    });
    await act(async () => {
      render(
        <CueLibraryPanel
          resolveDrop={() => ({ isOverTimeline: true, dropSeconds: 12.5, targetTrackId: "t1" })}
          isMidiTrack={(id) => id === "t1"}
        />,
      );
    });
    const grip = screen.getByLabelText(/Entrada/);
    fireEvent.pointerDown(grip, { button: 0, clientX: 0, clientY: 0 });
    act(() => {
      pointer("pointermove", 50, 50);
      pointer("pointerup", 50, 50);
    });
    await vi.waitFor(() => expect(api.placeCueItems).toHaveBeenCalled());
    const arg = api.placeCueItems.mock.calls[0][0];
    expect(arg.targetTrackId).toBe("t1");
    expect(arg.requests[0].atSeconds).toBe(12.5);
  });

  it("C4: needsAssignment opens the dialog and confirm resends the choices", async () => {
    const { handlers } = makeHandlers();
    const report = { kind: "track", name: "Pad Synth" };
    api.placeCueItems
      .mockResolvedValueOnce({
        snapshot: null,
        outcome: { midiClipsPlaced: 0, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 0, needsAssignment: [report] },
      })
      .mockResolvedValueOnce({
        snapshot: null,
        outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 1, needsAssignment: [] },
      });
    await act(async () => {
      render(<CueAssignDialog tracks={[{ id: "t9", name: "Keys" } as never]} onConfirm={(a) => void handlers.confirmAssignment(a)} onCancel={handlers.cancelAssignment} />);
      await handlers.place([{ item, atSeconds: 1 }], null);
    });
    expect(screen.getByRole("dialog")).toBeTruthy();
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "t9" } });
    await act(async () => {
      fireEvent.click(screen.getByText(/Place|Colocar/));
    });
    const second = api.placeCueItems.mock.calls[1][0];
    expect(second.assignments).toEqual([{ kind: "track", name: "Pad Synth", choice: "t9" }]);
    expect(useCueLibraryStore.getState().pending).toBeNull();
  });

  it("C4b: Omit is sent as a null choice", async () => {
    const { handlers } = makeHandlers();
    api.placeCueItems.mockResolvedValueOnce({
      snapshot: null,
      outcome: { midiClipsPlaced: 0, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 0, needsAssignment: [{ kind: "marker", name: "Coro" }] },
    });
    await act(async () => {
      render(<CueAssignDialog tracks={[]} onConfirm={(a) => void handlers.confirmAssignment(a)} onCancel={handlers.cancelAssignment} />);
      await handlers.place([{ item, atSeconds: 1 }], null);
    });
    api.placeCueItems.mockResolvedValueOnce({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: 0, scenesCreated: 0, aliasesSaved: 0, needsAssignment: [] },
    });
    await act(async () => {
      fireEvent.click(screen.getByText(/Place|Colocar/));
    });
    expect(api.placeCueItems.mock.calls[1][0].assignments).toEqual([{ kind: "marker", name: "Coro", choice: null }]);
  });

  it("C4c: a scene can be chosen among the session's scenes", async () => {
    const { handlers } = makeHandlers();
    api.placeCueItems.mockResolvedValueOnce({
      snapshot: null,
      outcome: { midiClipsPlaced: 0, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [{ itemId: "i1", itemName: "x", kind: "scene", name: "Coro suave" }] },
    });
    await act(async () => {
      render(<CueAssignDialog tracks={[]} scenes={[{ id: "s7", name: "Suave" }]} onConfirm={(a) => void handlers.confirmAssignment(a)} onCancel={handlers.cancelAssignment} />);
      await handlers.place([{ item, atSeconds: 1 }], null);
    });
    api.placeCueItems.mockResolvedValueOnce({
      snapshot: null,
      outcome: { midiClipsPlaced: 1, cuesPlaced: 0, tracksCreated: [], scenesCreated: [], aliasesSaved: 0, needsAssignment: [] },
    });
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "s7" } });
    await act(async () => {
      fireEvent.click(screen.getByText(/Place|Colocar/));
    });
    expect(api.placeCueItems.mock.calls[1][0].assignments).toEqual([{ kind: "scene", name: "Coro suave", choice: "s7" }]);
  });

  it("the drop line never outlives the drag, even a stray one", async () => {
    makeHandlers();
    const stray = document.createElement("div");
    stray.className = "lt-cue-drop-line";
    document.body.appendChild(stray);
    await act(async () => {
      render(<CueLibraryPanel resolveDrop={() => ({ isOverTimeline: true, dropSeconds: 1, targetTrackId: null })} isMidiTrack={() => false} />);
    });
    fireEvent.pointerDown(screen.getByLabelText(/Entrada/), { button: 0, clientX: 0, clientY: 0 });
    act(() => {
      pointer("pointermove", 60, 60);
      pointer("pointerup", 60, 60);
    });
    expect(document.querySelector(".lt-cue-drop-line")).toBeNull();
    expect(document.querySelector(".lt-cue-drag-ghost")).toBeNull();
  });

    it("C5: pointermove does not re-render the panel", async () => {
    makeHandlers();
    let renders = 0;
    const Probe = () => {
      renders += 1;
      return (
        <CueLibraryPanel resolveDrop={() => ({ isOverTimeline: false, dropSeconds: 0, targetTrackId: null })} isMidiTrack={() => false} />
      );
    };
    await act(async () => {
      render(<Probe />);
    });
    const before = renders;
    fireEvent.pointerDown(screen.getByLabelText(/Entrada/), { button: 0, clientX: 0, clientY: 0 });
    act(() => {
      for (let i = 1; i <= 20; i += 1) pointer("pointermove", i * 10, i * 10);
      pointer("pointercancel", 0, 0);
    });
    expect(renders).toBe(before);
  });
});
