import { act, fireEvent, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SectionMarkerSummary, SongView } from "@libretracks/shared/models";

import { testRegion } from "../setlist/testBindings";
import { useTimelineKeyboardShortcuts } from "../timeline/TimelineKeyboardShortcuts";
import { useKeybindingStore } from "./keybindingStore";
import { useNumberKeySong } from "./numberKeySong";

/** The number keys through the real dispatcher (the window listener). */

const marker = (id: string, startSeconds: number, kind = "verse") =>
  ({ id, name: id, startSeconds, kind }) as SectionMarkerSummary;

const song = {
  regions: [
    testRegion("song-1", { name: "One", startSeconds: 0, endSeconds: 60 }),
    testRegion("song-2", { name: "Two", startSeconds: 60, endSeconds: 120 }),
  ],
  sectionMarkers: [
    marker("one-verse", 0),
    marker("one-chorus", 30, "chorus"),
    marker("two-build", 60, "build"),
    marker("two-verse", 70),
    marker("two-chorus", 90, "chorus"),
  ],
} as unknown as SongView;

function mountShortcuts(activeRegionId: string | null) {
  const jumpToMarker = vi.fn();
  const jumpToSong = vi.fn();
  const props = {
    runAction: async (work: () => Promise<void>) => work(),
    snapshotRef: { current: null },
    song,
    activeRegionId,
    selectedClipIds: [],
    selectedTrackIds: [],
    setStatus: vi.fn(),
    scheduleMarkerJumpWithGlobalMode: jumpToMarker,
    scheduleRegionJumpWithOptions: jumpToSong,
    t: (key: string) => key,
  } as unknown as Parameters<typeof useTimelineKeyboardShortcuts>[0];
  renderHook(() => useTimelineKeyboardShortcuts(props));
  return { jumpToMarker, jumpToSong };
}

const press = (digit: number, shiftKey = false) =>
  act(() => {
    fireEvent.keyDown(window, { key: String(digit), code: `Digit${digit}`, shiftKey });
  });

beforeEach(() => {
  useKeybindingStore.setState({ overrides: {} });
});

describe("number keys", () => {
  it("jump to the sections of the song under the playhead, skipping cues", () => {
    const { jumpToMarker } = mountShortcuts("song-2");
    press(1);
    expect(jumpToMarker).toHaveBeenLastCalledWith("two-verse", "two-verse");
    press(2);
    expect(jumpToMarker).toHaveBeenLastCalledWith("two-chorus", "two-chorus");
  });

  it("do nothing past the last section instead of reaching the next song", () => {
    const { jumpToMarker } = mountShortcuts("song-1");
    press(3);
    expect(jumpToMarker).not.toHaveBeenCalled();
  });

  it("reach the songs with Shift, the first one on 1", () => {
    const { jumpToSong } = mountShortcuts("song-1");
    press(2, true);
    expect(jumpToSong).toHaveBeenLastCalledWith("song-2", "Two");
  });

  it("follow the song a view shows, and go back to the playhead's when it closes", () => {
    const { jumpToMarker } = mountShortcuts("song-1");
    const view = renderHook(({ id }) => useNumberKeySong(id), {
      initialProps: { id: "song-2" },
    });
    press(1);
    expect(jumpToMarker).toHaveBeenLastCalledWith("two-verse", "two-verse");
    view.unmount();
    press(1);
    expect(jumpToMarker).toHaveBeenLastCalledWith("one-verse", "one-verse");
  });
});
