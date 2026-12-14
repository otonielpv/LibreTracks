import type { SongRegionSummary } from "@libretracks/shared/models";
import { alertDialog } from "../../../shared/dialog/dialogService";
import { isGuestMirrorMode, setSongRegionCover } from "../desktopApi";
import type { ContextMenuAction } from "../types";
import { normalizeCoverImage, pickCoverFile } from "./songCover";

type CoverMenuDeps = {
  runAction: (action: () => Promise<void>) => Promise<void> | void;
  applyPlaybackSnapshot: (snapshot: Awaited<ReturnType<typeof setSongRegionCover>>) => void;
  refreshSongView: (options: { sync: boolean }) => Promise<unknown>;
};

/** "Choose cover…" and, when there is one, "Remove cover" in a song's menu. */
export function songCoverMenuItems(
  region: SongRegionSummary,
  t: (key: string) => string,
  d: CoverMenuDeps,
): ContextMenuAction[] {
  return [
    {
      label: t("songCover.choose"),
      disabled: isGuestMirrorMode(),
      onSelect: () => pickCoverFile((file) => {
        void d.runAction(async () => {
          let image: string;
          try { image = await normalizeCoverImage(file); }
          catch { await alertDialog(t("songCover.error")); return; }
          d.applyPlaybackSnapshot(await setSongRegionCover(region.id, image));
          await d.refreshSongView({ sync: true });
        });
      }),
    },
    ...(region.coverImage ? [{
      label: t("songCover.remove"),
      disabled: isGuestMirrorMode(),
      onSelect: () => d.runAction(async () => {
        d.applyPlaybackSnapshot(await setSongRegionCover(region.id, null));
        await d.refreshSongView({ sync: true });
      }),
    }] : []),
  ];
}
