import { reviewTimingForSong } from "@libretracks/shared/charts/chartImportReview";
import { chartMarkersForRegion } from "@libretracks/shared/charts/chartSync";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import type { SongChart, SongRegionSummary, TransportSnapshot } from "@libretracks/shared/models";

import { useNetworkSessionStore } from "../../network/networkSessionStore";
import { isGuestMirrorMode, setSongRegionChart } from "../desktopApi";
import { referenceBlockedNow } from "../reference/useReferenceMode";
import { getSong } from "../songStore";
import { barSecondsAtFor } from "../setlist/songMapModel";
import { useChartEditorStore } from "./chartEditorStore";

/** Same rule as `useNetworkPermissions().canEdit`, read once for a menu. */
function canEditNow(): boolean {
  if (!isGuestMirrorMode()) return true;
  const guest = useNetworkSessionStore.getState().guest;
  return guest.state === "connected" && guest.role === "editor";
}

/**
 * The song menu's "Edit lyrics and chords…" entry (LIB-13), shared by every
 * view (the DAW, Setlist and Compact song menus all build from
 * `songRegionContextMenu`). Before it, the editor only opened from the lyrics
 * panel of Live and Setlist, so a DAW or Compact user had to switch views to
 * write a song's lyrics.
 *
 * Opens the same editor (`ChartEditorHost`) the panel opens, and saves with the
 * same command, `set_song_region_chart`, so there is one way to edit a chart.
 * The region and markers are read fresh: the menu may have been built from a
 * summary older than the last edit.
 */
export function chartEditSongMenuItems(
  region: SongRegionSummary,
  t: (key: string) => string,
  applySnapshot: (snapshot: TransportSnapshot) => void,
) {
  if (!FEATURE_FLAGS.lyrics || !canEditNow()) return [];
  return [
    {
      label: t("liveChart.editFromSongMenu"),
      disabled: referenceBlockedNow("set_song_region_chart"),
      onSelect: () => {
        const song = getSong();
        const current = song?.regions.find((candidate) => candidate.id === region.id) ?? region;
        const timing = reviewTimingForSong(song, current);
        useChartEditorStore.getState().open({
          region: current,
          markers: chartMarkersForRegion(song?.sectionMarkers ?? [], current),
          chart: current.chart ?? null,
          secondsPerBeatAt: timing.secondsPerBeatAt!,
          ...(song ? { barSecondsAt: barSecondsAtFor(song) } : {}),
          onSave: async (chart: SongChart | null) => {
            applySnapshot(await setSongRegionChart(current.id, chart));
          },
        });
      },
    },
  ];
}
