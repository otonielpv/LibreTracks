import { AUX_FADER_SCALE, formatGainDb } from "@libretracks/shared/faderScale";
import type { ClipSummary } from "@libretracks/shared/models";

import type { ContextMenuAction } from "../types";
import { useClipVolumeStore } from "./clipVolumeStore";

/** Up to +20 dB: the quiet parts of a multitrack need more than a track fader
 * gives. Same limit as the backend (`MAX_CLIP_GAIN`). */
export const CLIP_VOLUME_SCALE = AUX_FADER_SCALE;

/** `+4 dB`, `-3.5 dB`; `null` at 0 dB, where a clip shows nothing. */
export function clipVolumeBadge(gain: number | undefined): string | null {
  const text = formatGainDb(gain ?? 1);
  return text === "0.0" ? null : `${text.replace(/\.0$/, "")} dB`;
}

/** The volume all the clips share, or `null` when they differ. */
export function sharedClipGain(clips: readonly ClipSummary[]): number | null {
  const first = clips[0]?.gain ?? 1;
  return clips.every((clip) => (clip.gain ?? 1) === first) ? first : null;
}

/** «Clip volume: 0 dB»: opens one fader for the clicked clip or the whole
 * selection (see `ClipVolumePanel`). */
export function clipVolumeMenuAction(
  clips: ClipSummary[],
  { t }: { t: (key: string, options?: Record<string, unknown>) => string },
): ContextMenuAction {
  const current = sharedClipGain(clips);
  return {
    label: t("transport.menu.clipVolume", {
      value: current === null ? t("transport.menu.clipFadeMixed") : (clipVolumeBadge(current) ?? "0 dB"),
    }),
    onSelect: () => useClipVolumeStore.getState().open(clips.map((clip) => clip.id)),
  };
}

/** The clip's volume in its bottom-left corner, only when it is not 0 dB. */
export function drawClipVolumeBadge(
  context: CanvasRenderingContext2D,
  clip: Pick<ClipSummary, "gain">,
  rect: { left: number; width: number; top: number; height: number },
) {
  const text = clipVolumeBadge(clip.gain);
  if (!text || rect.width < 44 || rect.height < 34) return;
  context.save();
  context.font = '600 10px "Space Grotesk", sans-serif';
  context.textBaseline = "middle";
  const width = context.measureText(text).width + 10;
  if (width <= rect.width - 12) {
    const y = rect.top + rect.height - 18;
    context.fillStyle = "rgba(20, 22, 21, 0.78)";
    context.beginPath();
    context.roundRect(rect.left + 6, y, width, 14, 2);
    context.fill();
    context.fillStyle = "rgba(240, 242, 240, 0.95)";
    context.fillText(text, rect.left + 11, y + 7.5);
  }
  context.restore();
}
