import {
  buildSongTempoRegions,
  getSongTempoRegionAtPosition,
  type SongView,
} from "@libretracks/shared/models";

import { snapToTimelineGrid } from "../timeline/timelineMath";
import { useTimelineUIStore } from "../uiStore";

/**
 * Dónde cae un punto de los carriles de tempo y tono al moverlo o crearlo:
 * en la rejilla que se ve si el imán está encendido, como los clips y las
 * cues. Con Mayúsculas (`free`) queda donde se suelta, como en el resto de
 * arrastres de la app.
 */
export function snapLaneSeconds(
  song: SongView,
  seconds: number,
  pixelsPerSecond: number,
  free: boolean,
): number {
  if (free || !useTimelineUIStore.getState().snapEnabled) return seconds;
  const timing = getSongTempoRegionAtPosition(song, seconds);
  return snapToTimelineGrid(
    seconds,
    timing?.bpm ?? song.bpm,
    timing?.timeSignature ?? song.timeSignature,
    1,
    pixelsPerSecond,
    buildSongTempoRegions(song),
  );
}
