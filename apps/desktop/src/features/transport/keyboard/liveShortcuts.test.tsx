import { act, fireEvent, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useTimelineKeyboardShortcuts } from "../timeline/TimelineKeyboardShortcuts";
import { SHORTCUT_ACTIONS, SHORTCUT_GROUP_ORDER } from "./actions";
import { useKeybindingStore } from "./keybindingStore";
import { createLiveShortcutHandlers, type LiveControls } from "./liveShortcuts";

const makeControls = () =>
  ({
    previousSong: vi.fn(),
    nextSong: vi.fn(),
    toggleVamp: vi.fn(),
    toggleMetronome: vi.fn(),
    toggleVoiceGuide: vi.fn(),
    setMarkerJumpMode: vi.fn(),
    createMarkerAtPlayhead: vi.fn(),
  }) satisfies LiveControls;

function mountShortcuts(liveControls: LiveControls) {
  const props = {
    liveControls,
    snapshotRef: { current: null },
    song: null,
    selectedClipIds: [],
    selectedTrackIds: [],
    setStatus: vi.fn(),
    t: (key: string) => key,
  } as unknown as Parameters<typeof useTimelineKeyboardShortcuts>[0];
  renderHook(() => useTimelineKeyboardShortcuts(props));
}

const press = (key: string, init: KeyboardEventInit = {}) =>
  act(() => {
    fireEvent.keyDown(window, { key, ...init });
  });

beforeEach(() => {
  useKeybindingStore.setState({ overrides: {} });
});

describe("live shortcuts", () => {
  it("are listed in the panel and ship without a key", () => {
    const ids = Object.keys(createLiveShortcutHandlers(() => undefined));
    const defs = SHORTCUT_ACTIONS.filter((action) => ids.includes(action.id));
    expect(defs).toHaveLength(ids.length);
    for (const def of defs) {
      expect(def.defaultBinding).toBeNull();
      expect(SHORTCUT_GROUP_ORDER).toContain(def.group);
    }
  });

  it.each([
    ["live.previousSong", "previousSong", []],
    ["live.nextSong", "nextSong", []],
    ["live.toggleVamp", "toggleVamp", []],
    ["live.toggleMetronome", "toggleMetronome", []],
    ["live.toggleVoiceGuide", "toggleVoiceGuide", []],
    ["live.markerJumpImmediate", "setMarkerJumpMode", ["immediate"]],
    ["live.markerJumpAfterBars", "setMarkerJumpMode", ["after_bars"]],
    ["live.markerJumpNextMarker", "setMarkerJumpMode", ["next_marker"]],
    ["live.markerJumpNextSection", "setMarkerJumpMode", ["next_section"]],
    ["live.markerJumpNextCue", "setMarkerJumpMode", ["next_cue"]],
    ["edit.createMarker", "createMarkerAtPlayhead", []],
  ] as const)("%s runs once the user gives it a key", (id, control, args) => {
    useKeybindingStore.setState({ overrides: { [id]: "V" } });
    const controls = makeControls();
    mountShortcuts(controls);
    press("v");
    expect(controls[control]).toHaveBeenCalledTimes(1);
    expect(controls[control]).toHaveBeenCalledWith(...args);
  });

  it("holding the key does not flip a toggle back and forth", () => {
    useKeybindingStore.setState({ overrides: { "live.toggleVamp": "V" } });
    const controls = makeControls();
    mountShortcuts(controls);
    press("v");
    press("v", { repeat: true });
    expect(controls.toggleVamp).toHaveBeenCalledTimes(1);
  });
});
