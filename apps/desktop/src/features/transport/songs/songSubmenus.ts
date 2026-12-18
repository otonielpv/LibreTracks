import { submenuAction } from "../menus/menuSections";
import type { ContextMenuAction, ContextMenuState } from "../types";
import {
  songCountStyleMenuActions,
  type SongCountStyleMenuDeps,
} from "./songCountStyle";
import { crossfadeMenuActions, nextSong, previousSong } from "../crossfade/crossfadeHandlers";
import { overlapMenuActions } from "../crossfade/crossfadeOverlapHandlers";
import { songFadeMenuActions } from "./songFades";

import type { SongRegionSummary, SongView } from "@libretracks/shared/models";

export type SongSubmenuDeps = SongCountStyleMenuDeps & {
  setContextMenu: (menu: ContextMenuState) => void;
  /** Where the submenu opens (offset from the parent menu). */
  nextPosition: () => { x: number; y: number };
  /** Todas las canciones: para saber cuál sigue a esta en el medley. */
  regions?: SongRegionSummary[];
  /** La sesión actual (avisos de tempo y marcas del crossfade). */
  song?: SongView | null;
  /** Crossfade global de Ajustes (lo que propone «aplicar a todo el medley»). */
  defaultCrossfadeSeconds?: number;
};

/**
 * The song menu's per-song settings that open a submenu: "Fades ▸" and
 * "Voice guide count-in ▸". Kept out of timelineMenus.ts so the song menu
 * only lists them.
 */
export function songSettingsSubmenus(
  region: SongRegionSummary,
  deps: SongSubmenuDeps,
): ContextMenuAction[] {
  const { t } = deps;
  const submenu = (title: string, actions: () => ContextMenuAction[]) =>
    submenuAction(title, actions(), () => {
      const { x, y } = deps.nextPosition();
      deps.setContextMenu({ x, y, title, actions: actions() });
    });
  const following = region.flowsIntoNext ? nextSong(region, deps.regions ?? []) : null;
  const previous = previousSong(region, deps.regions ?? []);
  return [
    ...(following
      ? [
          submenu(t("transport.menu.crossfade"), () =>
            [
              ...overlapMenuActions(region, following, {
                ...deps,
                regions: () => deps.regions ?? [],
                song: () => deps.song,
                defaultSeconds: () => deps.defaultCrossfadeSeconds ?? 0,
                openMenu: (menuTitle, menuActions) => {
                  const { x, y } = deps.nextPosition();
                  deps.setContextMenu({ x, y, title: menuTitle, actions: menuActions });
                },
              }),
              ...crossfadeMenuActions(region, following, deps),
            ],
          ),
        ]
      : []),
    ...(previous
      ? [
          submenu(t("transport.menu.crossfadePrevious"), () =>
            overlapMenuActions(previous, region, {
              ...deps,
              regions: () => deps.regions ?? [],
              song: () => deps.song,
              defaultSeconds: () => deps.defaultCrossfadeSeconds ?? 0,
              openMenu: (menuTitle, menuActions) => {
                const { x, y } = deps.nextPosition();
                deps.setContextMenu({ x, y, title: menuTitle, actions: menuActions });
              },
            }),
          ),
        ]
      : []),
    submenu(t("transport.menu.songFades"), () => songFadeMenuActions(region, deps)),
    submenu(t("transport.menu.songCountStyle"), () =>
      songCountStyleMenuActions(region, deps),
    ),
  ];
}
