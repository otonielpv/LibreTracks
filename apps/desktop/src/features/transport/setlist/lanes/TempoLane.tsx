import {
  getEffectiveBpmAt,
  type SongRegionSummary,
  type SongView,
  type TempoMarkerSummary,
  type TimeSignatureMarkerSummary,
} from "@libretracks/shared/models";


type SongBounds = Pick<SongRegionSummary, "startSeconds" | "endSeconds">;

export type TempoPoint = { seconds: number; bpm: number; marker: TempoMarkerSummary | null; ramp: boolean };

/**
 * The song's tempo as points in time: the tempo in force at its start, then
 * every tempo marker inside it. A `ramp` point glides to the next one (the
 * same `TempoMarker.ramp` the engine reads); the last point holds to the end.
 */
export function songTempoPoints(song: SongView, region: SongBounds): TempoPoint[] {
  const inside = (song.tempoMarkers ?? [])
    .filter((marker) => marker.startSeconds >= region.startSeconds && marker.startSeconds < region.endSeconds)
    .sort((left, right) => left.startSeconds - right.startSeconds);
  const points: TempoPoint[] = [];
  const atStart = inside[0] && Math.abs(inside[0].startSeconds - region.startSeconds) < 1e-3 ? inside[0] : null;
  if (!atStart) {
    // The tempo coming in from before the song (or the session's base).
    const before = (song.tempoMarkers ?? [])
      .filter((marker) => marker.startSeconds < region.startSeconds)
      .sort((left, right) => right.startSeconds - left.startSeconds)[0];
    points.push({
      seconds: region.startSeconds,
      bpm: getEffectiveBpmAt(song, region.startSeconds),
      marker: null,
      ramp: Boolean(before?.ramp),
    });
  }
  for (const marker of inside) {
    points.push({ seconds: marker.startSeconds, bpm: marker.bpm, marker, ramp: Boolean(marker.ramp) });
  }
  return points;
}

/** The song's meter changes (the one in force at its start is the region's
 * own and is shown by the song settings, not here). */
export function songMeterChanges(song: SongView, region: SongBounds): TimeSignatureMarkerSummary[] {
  return (song.timeSignatureMarkers ?? [])
    .filter((marker) => marker.startSeconds > region.startSeconds + 1e-3 && marker.startSeconds < region.endSeconds)
    .sort((left, right) => left.startSeconds - right.startSeconds);
}
