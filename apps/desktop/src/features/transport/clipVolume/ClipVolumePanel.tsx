import { useCallback, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { TransportSnapshot } from "@libretracks/shared/models";

import { VolumeDbField } from "../../../shared/VolumeDbField";
import { updateClipGain, updateLiveClipGain } from "../desktopApi";
import { markFrameActivity } from "../frameGate";
import { createLatestWinsStream } from "../latestWinsStream";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useSongStore } from "../songStore";
import { CLIP_VOLUME_SCALE, sharedClipGain } from "./clipVolume";
import { useClipVolumeStore } from "./clipVolumeStore";

type ClipVolumePanelProps = {
  runAction: (action: () => Promise<void>) => Promise<unknown>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
};

/**
 * The clip volume fader, floating over the app without blocking it: the music
 * keeps playing, the transport still answers and every move is heard. Letting
 * the fader go saves it as one undo step.
 */
export function ClipVolumePanel(props: ClipVolumePanelProps) {
  const clipIds = useClipVolumeStore((state) => state.clipIds);
  return clipIds.length > 0 ? <OpenPanel key={clipIds.join()} clipIds={clipIds} {...props} /> : null;
}

function OpenPanel({ clipIds, runAction, applyPlaybackSnapshot }: ClipVolumePanelProps & { clipIds: string[] }) {
  const { t } = useTranslation();
  const close = useClipVolumeStore((state) => state.close);
  const allClips = useSongStore((state) => state.song?.clips);
  const clips = useMemo(() => (allClips ?? []).filter((clip) => clipIds.includes(clip.id)), [allClips, clipIds]);
  const saved = sharedClipGain(clips);
  const draft = useClipVolumeStore((state) => state.draft);
  const setDraft = useClipVolumeStore((state) => state.setDraft);
  const gain = draft ?? saved ?? 1;
  const live = useMemo(
    () => createLatestWinsStream<number>((value) => updateLiveClipGain(clipIds, value)),
    [clipIds],
  );

  useDismissOnBack(close);
  useEffect(() => setDraft(null), [saved, setDraft]);
  useEffect(() => {
    if (clips.length === 0) close();
  }, [clips.length, close]);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // Mid-drag the release has yet to save what is being heard.
      if (event.key === "Escape" && useClipVolumeStore.getState().draft === null) close();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [close]);

  const change = useCallback(
    (value: number) => {
      setDraft(value);
      markFrameActivity();
      // A failed step is not worth a message: the release reports it.
      void live(value).catch(() => undefined);
    },
    [live, setDraft],
  );
  const commit = (value: number) => {
    if (value === saved) return;
    void runAction(async () => {
      try {
        applyPlaybackSnapshot(await updateClipGain(clipIds, value));
      } catch (error) {
        // Not saved: what is heard goes back to what the song says.
        for (const clip of clips) void updateLiveClipGain([clip.id], clip.gain ?? 1).catch(() => undefined);
        setDraft(null);
        throw error;
      }
    });
  };

  const label = t("transport.prompt.clipVolume", { count: clipIds.length });
  return (
    <div className="lt-dialog-layer">
      <div className="lt-dialog-card lt-clip-volume-panel" role="dialog" aria-label={label}>
        <div className="lt-clip-volume-panel__head">
          <p className="lt-dialog-message">{label}</p>
          <button type="button" className="lt-dialog-button" onClick={close}>
            {t("common.close")}
          </button>
        </div>
        <VolumeDbField
          gain={gain}
          scale={CLIP_VOLUME_SCALE}
          ariaLabel={label}
          onChange={change}
          onCommit={commit}
        />
      </div>
    </div>
  );
}
