import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ClipSummary, SongView, TransportSnapshot } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({ updateClipGain: vi.fn(), updateLiveClipGain: vi.fn() }));
vi.mock("../desktopApi", async (original) => ({ ...(await original<object>()), ...api }));

import "../../../shared/i18n";
import { setSong } from "../songStore";
import { ClipVolumePanel } from "./ClipVolumePanel";
import { clipWithGainDraft, consumeClipVolumeRepaint, useClipVolumeStore } from "./clipVolumeStore";

const snapshot = { projectRevision: 2 } as TransportSnapshot;
const song = (gain: number) =>
  ({ clips: [{ id: "a", gain }, { id: "b", gain }], tracks: [], regions: [] }) as unknown as SongView;

function open(applyPlaybackSnapshot = vi.fn()) {
  render(
    <ClipVolumePanel
      runAction={(work) => work().catch(() => undefined)}
      applyPlaybackSnapshot={applyPlaybackSnapshot}
    />,
  );
  act(() => useClipVolumeStore.getState().open(["a", "b"]));
  return screen.getByRole("slider");
}

describe("ClipVolumePanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.updateClipGain.mockResolvedValue(snapshot);
    api.updateLiveClipGain.mockResolvedValue(undefined);
    useClipVolumeStore.setState({ clipIds: [], draft: null });
    setSong(song(1));
  });

  it("is heard on every move and saved once, on release", async () => {
    const apply = vi.fn();
    const fader = open(apply);
    fireEvent.change(fader, { target: { value: "0.5" } });
    fireEvent.change(fader, { target: { value: "0.4" } });
    await waitFor(() => expect(api.updateLiveClipGain).toHaveBeenCalledTimes(2));
    expect(api.updateClipGain).not.toHaveBeenCalled();
    // The waveforms follow the fader before anything is saved.
    const heard = api.updateLiveClipGain.mock.calls[1][1];
    expect(clipWithGainDraft({ id: "a", gain: 1 } as ClipSummary).gain).toBe(heard);
    expect(clipWithGainDraft({ id: "other", gain: 1 } as ClipSummary).gain).toBe(1);
    expect(consumeClipVolumeRepaint()).toBe(true);
    expect(consumeClipVolumeRepaint()).toBe(false);

    fireEvent.pointerUp(fader);
    await waitFor(() => expect(apply).toHaveBeenCalledWith(snapshot));
    expect(api.updateClipGain).toHaveBeenCalledTimes(1);
    expect(api.updateClipGain.mock.calls[0]).toEqual([["a", "b"], api.updateLiveClipGain.mock.calls[1][1]]);
  });

  it("does not save a click that moves nothing", () => {
    fireEvent.pointerUp(open());
    expect(api.updateClipGain).not.toHaveBeenCalled();
  });

  it("puts back what is heard when saving fails", async () => {
    api.updateClipGain.mockRejectedValue(new Error("locked"));
    const fader = open();
    const start = (fader as HTMLInputElement).value;
    fireEvent.change(fader, { target: { value: "0.3" } });
    fireEvent.pointerUp(fader);
    await waitFor(() => expect(api.updateLiveClipGain).toHaveBeenLastCalledWith(["b"], 1));
    expect((fader as HTMLInputElement).value).toBe(start);
  });

  it("closes with Escape and when its clips are gone", () => {
    open();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("slider")).toBeNull();
    act(() => useClipVolumeStore.getState().open(["a"]));
    act(() => setSong({ ...song(1), clips: [] } as SongView));
    expect(screen.queryByRole("slider")).toBeNull();
  });
});
