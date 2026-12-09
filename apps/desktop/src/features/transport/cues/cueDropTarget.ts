import type { CueItem, CuePlacementRequest } from "../desktopApi";
import { AUTOMATION_TRACK_ID } from "../library/pendingAudioImports";

/** Lo que el timeline dice de un punto de la pantalla. */
export type TimelineDrop = {
  isOverTimeline: boolean;
  /** Tiempo de vista. */
  dropSeconds: number;
  targetTrackId: string | null;
  /** X de pantalla del instante de caída (con snap), si se conoce. */
  previewClientX?: number | null;
};

/**
 * A qué pista MIDI manda soltar un elemento (D6). Un clip MIDI soltado sobre un
 * carril MIDI va a ese carril; en cualquier otro sitio, `null` = casar por el
 * nombre del destino o crear la pista. Las automatizaciones no van ligadas a
 * una pista: caen en el instante, sobre el carril de automatización o en otro.
 */
export function resolveCueDropTarget(
  item: CueItem,
  drop: TimelineDrop,
  isMidiTrack: (trackId: string) => boolean,
): { request: CuePlacementRequest; targetTrackId: string | null } | null {
  if (!drop.isOverTimeline) return null;
  const isMidi = item.body.type === "midi";
  const onMidiLane =
    drop.targetTrackId != null &&
    drop.targetTrackId !== AUTOMATION_TRACK_ID &&
    isMidiTrack(drop.targetTrackId);
  return {
    request: { item, atSeconds: Math.max(0, drop.dropSeconds) },
    targetTrackId: isMidi && onMidiLane ? drop.targetTrackId : null,
  };
}
