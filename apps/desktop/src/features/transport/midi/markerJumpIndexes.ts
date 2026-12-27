import { useMemo } from "react";

import {
  markerCategory,
  type SectionMarkerSummary,
  type SongRegionSummary,
  type SongView,
} from "@libretracks/shared/models";

import { useMidiMappingsStore } from "./MidiMappable";

type RegionSpan = Pick<SongRegionSummary, "startSeconds" | "endSeconds">;

/**
 * The 1-based `jump_marker_N` index of each section, as the MIDI dispatch
 * counts them (`nth_section` in midi/dispatch.rs): sections only (cues are not
 * jump targets), in time order. With `regions`, each song starts again at 1.
 */
export function markerJumpIndexes(
  markers: readonly SectionMarkerSummary[],
  regions: readonly RegionSpan[] | null,
): Map<string, number> {
  const sections = markers
    .filter((marker) => markerCategory(marker) === "section")
    .sort((left, right) => left.startSeconds - right.startSeconds);
  const spans = regions?.length ? regions : [{ startSeconds: -Infinity, endSeconds: Infinity }];
  return new Map(
    spans.flatMap((span) =>
      sections
        .filter(
          (marker) =>
            marker.startSeconds >= span.startSeconds && marker.startSeconds < span.endSeconds,
        )
        .map((marker, index) => [marker.id, index + 1] as const),
    ),
  );
}

/** The indexes for the numbering chosen in Settings › MIDI. A view that shows
 * a single song passes it: two crossfaded songs share the markers between. */
export function useMarkerJumpIndexes(
  song: Pick<SongView, "sectionMarkers" | "regions"> | null | undefined,
  shownRegion?: RegionSpan | null,
): Map<string, number> {
  const followSong = useMidiMappingsStore((state) => state.markerJumpsFollowSong);
  const markers = song?.sectionMarkers;
  const regions = song?.regions;
  return useMemo(() => {
    const perSong = shownRegion ? [shownRegion] : (regions ?? null);
    return markerJumpIndexes(markers ?? [], followSong ? perSong : null);
  }, [markers, regions, shownRegion, followSong]);
}
