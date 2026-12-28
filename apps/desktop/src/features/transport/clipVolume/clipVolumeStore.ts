import { create } from "zustand";
import type { ClipSummary } from "@libretracks/shared/models";

type ClipVolumeStore = {
  /** Clips whose volume fader is open; empty = closed. */
  clipIds: string[];
  /** Where the fader is until the song comes back with it saved. The
   * waveforms are painted with it, so the drag is seen as well as heard. */
  draft: number | null;
  open: (clipIds: string[]) => void;
  setDraft: (draft: number | null) => void;
  close: () => void;
};

export const useClipVolumeStore = create<ClipVolumeStore>()((set) => ({
  clipIds: [],
  draft: null,
  open: (clipIds) => set({ clipIds, draft: null }),
  setDraft: (draft) => set({ draft }),
  close: () => set({ clipIds: [], draft: null }),
}));

/** The volume the fader is giving this clip right now; `null` when it is not
 * being moved. */
export function clipGainDraft(clipId: string, { clipIds, draft } = useClipVolumeStore.getState()): number | null {
  return draft !== null && clipIds.includes(clipId) ? draft : null;
}

/** The clip as it must be painted: with the fader's volume while it moves. */
export function clipWithGainDraft<T extends ClipSummary>(clip: T): T {
  const gain = clipGainDraft(clip.id);
  return gain === null ? clip : { ...clip, gain };
}

let paintedDraft: number | null = null;

/** True when the fader moved since the last call: the timeline canvas paints
 * from refs and has to be told. Wired into the renderer's work hook. */
export function consumeClipVolumeRepaint(): boolean {
  const { draft } = useClipVolumeStore.getState();
  const changed = draft !== paintedDraft;
  paintedDraft = draft;
  return changed;
}
