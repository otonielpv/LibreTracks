import type { SongRegionSummary, TransportSnapshot } from "@libretracks/shared/models";

import { promptDialog } from "../../../shared/dialog/dialogService";
import { setSongTransitionFade } from "../desktopApi";
import { formatFadeSeconds, parseFadeSeconds } from "../songs/songFades";
import type { ContextMenuAction } from "../types";

type Translate = (key: string, options?: Record<string, unknown>) => string;

/** Tope del fundido entre canciones (el mismo que valida el backend). */
export const MAX_TRANSITION_FADE_SECONDS = 30;

export type CrossfadeDeps = {
  t: Translate;
  runAction: (action: () => Promise<void>) => Promise<unknown>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setStatus: (message: string) => void;
};

/** La canción que sigue a `region` (por posición), o null si no hay. */
export function nextSong(
  region: SongRegionSummary,
  regions: SongRegionSummary[],
): SongRegionSummary | null {
  let best: SongRegionSummary | null = null;
  for (const other of regions) {
    if (other.id === region.id || other.startSeconds <= region.startSeconds) continue;
    if (!best || other.startSeconds < best.startSeconds) best = other;
  }
  return best;
}

/** La canción anterior a `region` si fluye hacia ella (es quien tiene el crossfade con `region`), o null. */
export function previousSong(
  region: SongRegionSummary,
  regions: SongRegionSummary[],
): SongRegionSummary | null {
  let best: SongRegionSummary | null = null;
  for (const other of regions) {
    if (other.id === region.id || other.startSeconds >= region.startSeconds) continue;
    if (!best || other.startSeconds > best.startSeconds) best = other;
  }
  return best && best.flowsIntoNext ? best : null;
}

/**
 * Fundido actual entre `region` y la siguiente: la duración si las dos puntas
 * coinciden, 0 si no hay o si no coinciden (fundidos puestos a mano por
 * separado).
 */
export function transitionFadeSeconds(
  region: SongRegionSummary,
  next: SongRegionSummary,
): number {
  const out = region.master?.fadeOutSeconds ?? 0;
  const into = next.master?.fadeInSeconds ?? 0;
  return out > 0 && Math.abs(out - into) < 1e-6 ? out : 0;
}

/**
 * Handlers del fundido entre canciones. Fábrica con dependencias inyectadas
 * (como `colors/colorHandlers.ts`): el monolito del transporte solo la invoca.
 */
export function createCrossfadeHandlers(deps: CrossfadeDeps) {
  const apply = (from: SongRegionSummary, to: SongRegionSummary, seconds: number) =>
    deps.runAction(async () => {
      const snapshot = await setSongTransitionFade(from.id, to.id, seconds);
      deps.applyPlaybackSnapshot(snapshot);
      deps.setStatus(
        seconds > 0
          ? deps.t("transport.status.crossfadeSet", {
              name: from.name,
              next: to.name,
              seconds: formatFadeSeconds(seconds),
            })
          : deps.t("transport.status.crossfadeRemoved", { name: from.name, next: to.name }),
      );
    });

  const promptAndApply = async (from: SongRegionSummary, to: SongRegionSummary) => {
    const input = await promptDialog(
      deps.t("transport.prompt.crossfade", { next: to.name }),
      formatFadeSeconds(transitionFadeSeconds(from, to)),
    );
    if (input === null) return;
    const seconds = parseFadeSeconds(input);
    if (seconds === null) return;
    await apply(from, to, Math.min(seconds, MAX_TRANSITION_FADE_SECONDS));
  };

  return { apply, promptAndApply };
}

/** Elementos del submenú «Crossfade ▸» de una canción que sigue en un medley. */
export function crossfadeMenuActions(
  region: SongRegionSummary,
  next: SongRegionSummary,
  deps: CrossfadeDeps,
): ContextMenuAction[] {
  const handlers = createCrossfadeHandlers(deps);
  const current = transitionFadeSeconds(region, next);
  return [
    {
      label: deps.t("transport.menu.crossfadeSet", { seconds: formatFadeSeconds(current) }),
      onSelect: async () => {
        await handlers.promptAndApply(region, next);
      },
    },
    {
      label: deps.t("transport.menu.crossfadeRemove"),
      disabled: current === 0,
      onSelect: async () => {
        await handlers.apply(region, next, 0);
      },
    },
  ];
}
