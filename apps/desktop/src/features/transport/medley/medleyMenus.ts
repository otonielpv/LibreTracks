import type { SongRegionSummary } from "@libretracks/shared/models";

import { getSongView, setSongsMedley } from "../desktopApi";
import { useSongStore } from "../songStore";
import { medleyOf, openMedleyDialog, songsInOrder } from "./medleyStore";

type Translate = (key: string, options?: Record<string, unknown>) => string;

type MenuItem = { label: string; onSelect: () => void | Promise<void>; disabled?: boolean };

/** Entradas de medley del menú de una canción. */
export function medleyMenuItems(
  region: SongRegionSummary,
  regions: readonly SongRegionSummary[],
  t: Translate,
): MenuItem[] {
  const group = medleyOf(regions, region);
  if (group.length > 0) {
    const name = region.medley ?? "";
    return [
      {
        label: t("transport.medley.menuEdit", { name }),
        onSelect: () => openMedleyDialog(group.map((song) => song.id), name),
      },
      {
        label: t("transport.medley.menuDissolve", { name }),
        onSelect: async () => {
          await setSongsMedley(
            group.map((song) => song.id),
            null,
          );
          useSongStore.getState().setSong(await getSongView());
        },
      },
    ];
  }
  // Por defecto: esta canción y la siguiente de la lista.
  const ordered = songsInOrder(regions);
  const index = ordered.findIndex((song) => song.id === region.id);
  const next = index >= 0 ? ordered[index + 1] : undefined;
  return [
    {
      label: t("transport.medley.menuCreate"),
      disabled: ordered.length < 2,
      onSelect: () => openMedleyDialog(next ? [region.id, next.id] : [region.id]),
    },
  ];
}
