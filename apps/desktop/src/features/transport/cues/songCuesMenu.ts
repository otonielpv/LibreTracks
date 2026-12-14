import type { SongRegionSummary } from "@libretracks/shared/models";
import type { ContextMenuAction } from "../types";
import { openApplyCues } from "./applyCuesStore";
import { exportSongCues, saveSongCuesAsPack } from "./applyCuesActions";

/** The cue entries of a song's menu (shown under its "Cues ▸" submenu). */
export function songCuesMenuItems(
  region: SongRegionSummary,
  t: (key: string) => string,
): ContextMenuAction[] {
  return [
    { label: t("cues.apply.menu"), onSelect: () => openApplyCues({ regionIds: [region.id] }) },
    { label: t("cues.apply.saveSongPack"), onSelect: () => void saveSongCuesAsPack(region.id) },
    { label: t("cues.export.song"), onSelect: () => void exportSongCues(region.id) },
  ];
}
