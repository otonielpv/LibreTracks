import {
  SAME_LYRICS,
  lyricSimilarity,
  lyricsOfMarkers,
  matchSlidesByLyrics,
} from "@libretracks/shared/charts/projection";
import type { SectionMarkerSummary, SongChart } from "@libretracks/shared/models";

import type { MarkerReport, RegionReport } from "./lyricsApi";

export type ByText = {
  /** Markers whose lyrics are in other slides than the ones they show. */
  changes: Array<{ markerId: string; markerName: string; indexes: number[] }>;
  /** Names of the parts whose lyrics are nowhere in the presentation. */
  missing: string[];
};

/** What the user chose by hand is theirs: not even looked at. */
function isAutomatic(marker: MarkerReport): boolean {
  if (marker.customSlides) return false;
  if (marker.status === "unmatched") return true;
  return (marker.status === "matched" || marker.status === "clearText") && marker.automatic;
}

/** A linked presentation against the song's own lyrics, by what they say. */
export function compareByText(report: RegionReport, chart: SongChart | null | undefined): ByText {
  const result: ByText = { changes: [], missing: [] };
  const slides = report.slides ?? [];
  if (report.linkState.state !== "linked" || slides.length === 0) return result;
  const sung = lyricsOfMarkers(chart, report.markers.map((marker) => marker.markerId));
  const textOf = new Map(slides.map((slide) => [slide.index, slide.text]));
  const found = matchSlidesByLyrics(
    report.markers.map(({ markerId }) => ({ markerId, lyrics: sung.get(markerId) ?? "" })),
    slides,
  );
  for (const marker of report.markers) {
    const lyrics = sung.get(marker.markerId);
    if (!lyrics || !isAutomatic(marker)) continue;
    const shown = marker.slides.map((index) => textOf.get(index) ?? "").join("\n");
    if (lyricSimilarity(lyrics, shown) >= SAME_LYRICS) continue;
    const indexes = found.get(marker.markerId);
    if (indexes) result.changes.push({ markerId: marker.markerId, markerName: marker.markerName, indexes });
    else if (!result.missing.includes(marker.markerName)) result.missing.push(marker.markerName);
  }
  return result;
}

type Song = {
  regions: ReadonlyArray<{ id: string; startSeconds: number; endSeconds: number; chart?: SongChart | null }>;
  sectionMarkers: readonly SectionMarkerSummary[];
};

/** A song's lyrics and its markers, as `projectionText` takes them. */
export function songLyrics(song: Song | null, regionId: string) {
  const region = song?.regions.find((candidate) => candidate.id === regionId);
  return {
    chart: region?.chart ?? null,
    markers: region
      ? (song?.sectionMarkers ?? []).filter(
          (marker) => marker.startSeconds >= region.startSeconds && marker.startSeconds < region.endSeconds,
        )
      : [],
  };
}
