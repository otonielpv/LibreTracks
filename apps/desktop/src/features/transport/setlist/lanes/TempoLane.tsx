import {
  getEffectiveBpmAt,
  type SongRegionSummary,
  type SongView,
  type TempoMarkerSummary,
  type TimeSignatureMarkerSummary,
} from "@libretracks/shared/models";


type SongBounds = Pick<SongRegionSummary, "startSeconds" | "endSeconds">;

const REGION_EPS = 1e-4;

export type TempoPoint = { seconds: number; bpm: number; marker: TempoMarkerSummary | null; ramp: boolean };

/**
 * The song's tempo as points in time: the tempo in force at its start, then
 * every tempo marker inside it. A `ramp` point glides to the next one (the
 * same `TempoMarker.ramp` the engine reads); the last point holds to the end.
 */
export function songTempoPoints(song: SongView, region: SongBounds): TempoPoint[] {
  // Same tolerance as the backend (`EPS` in libretracks-core tempo_automation):
  // a marker a hair before the song's start is that song's start, not the last
  // point of the song before (canciones pegadas: 373.33625 vs 373.3362500000003).
  const inside = (song.tempoMarkers ?? [])
    .filter(
      (marker) =>
        marker.startSeconds >= region.startSeconds - REGION_EPS &&
        marker.startSeconds < region.endSeconds - REGION_EPS,
    )
    .sort((left, right) => left.startSeconds - right.startSeconds);
  const points: TempoPoint[] = [];
  const atStart = inside[0] && Math.abs(inside[0].startSeconds - region.startSeconds) < 1e-3 ? inside[0] : null;
  if (!atStart) {
    // The tempo coming in from before the song (or the session's base).
    const before = (song.tempoMarkers ?? [])
      .filter((marker) => marker.startSeconds < region.startSeconds - REGION_EPS)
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
