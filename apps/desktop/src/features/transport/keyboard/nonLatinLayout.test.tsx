import { act, fireEvent, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useTimelineKeyboardShortcuts } from "../timeline/TimelineKeyboardShortcuts";
import { useTimelineUIStore } from "../uiStore";
import { eventToBinding } from "./keybinding";
import { useKeybindingStore } from "./keybindingStore";

const binding = (init: KeyboardEventInit) =>
  eventToBinding(new KeyboardEvent("keydown", init));

describe("eventToBinding on a non-Latin layout", () => {
  it.each([
    ["Cyrillic", { key: "в", code: "KeyD" }, "D"],
    ["Greek", { key: "σ", code: "KeyS" }, "S"],
    ["Hebrew", { key: "ד", code: "KeyS" }, "S"],
    ["with Ctrl", { key: "я", code: "KeyZ", ctrlKey: true }, "Ctrl+Z"],
    ["with Cmd", { key: "я", code: "KeyZ", metaKey: true }, "Ctrl+Z"],
    ["with Shift", { key: "В", code: "KeyD", shiftKey: true }, "Shift+D"],
    ["on a punctuation key", { key: "б", code: "Comma", ctrlKey: true }, "Ctrl+,"],
    ["on a shifted punctuation key", { key: "Б", code: "Comma", shiftKey: true }, "Shift+<"],
  ])("names the key by its position: %s", (_name, init, expected) => {
    expect(binding(init)).toBe(expected);
  });

  it.each([
    ["AZERTY A", { key: "a", code: "KeyQ" }, "A"],
    ["QWERTZ Z", { key: "z", code: "KeyY", ctrlKey: true }, "Ctrl+Z"],
    ["Dvorak S", { key: "s", code: "Semicolon" }, "S"],
    ["Spanish Ñ", { key: "ñ", code: "Semicolon" }, "Ñ"],
    ["a digit", { key: "1", code: "Digit1" }, "1"],
  ])("keeps the character on a Latin layout: %s", (_name, init, expected) => {
    expect(binding(init)).toBe(expected);
  });

  it("keeps the character when the event has no key position", () => {
    expect(binding({ key: "в" })).toBe("В");
  });
});

describe("shortcuts on a non-Latin layout", () => {
  const press = (init: KeyboardEventInit) =>
    act(() => {
      fireEvent.keyDown(window, init);
    });
  const midiMap = () => useTimelineUIStore.getState().midiLearnMode;

  beforeEach(() => {
    useKeybindingStore.setState({ overrides: {} });
    useTimelineUIStore.getState().setMidiLearnMode(null);
    renderHook(() =>
      useTimelineKeyboardShortcuts({
        snapshotRef: { current: null },
        song: null,
        selectedClipIds: [],
        selectedTrackIds: [],
        setStatus: vi.fn(),
        t: (key: string) => key,
      } as unknown as Parameters<typeof useTimelineKeyboardShortcuts>[0]),
    );
  });

  it("run without switching the layout", () => {
    press({ key: "ь", code: "KeyM", ctrlKey: true });
    expect(midiMap()).toBe("");
  });

  it("a key assigned as a non-Latin letter by an earlier version still works", () => {
    act(() =>
      useKeybindingStore.setState({ overrides: { "view.toggleMidiMap": "В" } }),
    );
    press({ key: "в", code: "KeyD" });
    expect(midiMap()).toBe("");
  });
});
