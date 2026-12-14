import type {
  SectionMarkerSummary,
  SongRegionSummary,
  SongView,
  TransportSnapshot,
} from "@libretracks/shared/models";

import { promptDialog } from "../../../shared/dialog/dialogService";
import { setSongCrossfade } from "../desktopApi";
import { formatFadeSeconds, parseFadeSeconds } from "../songs/songFades";
import type { ContextMenuAction } from "../types";
import {
  clampCrossfadeSeconds,
  crossfadeWarnings,
  maxCrossfadeSeconds,
  previousSong,
  type CrossfadeWarning,
} from "./crossfadeWindows";

type Translate = (key: string, options?: Record<string, unknown>) => string;

export type OverlapCrossfadeDeps = {
  t: Translate;
  runAction: (action: () => Promise<void>) => Promise<unknown>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setStatus: (message: string) => void;
  /** Todas las canciones, en el estado actual. */
  regions: () => SongRegionSummary[];
  /** La sesión actual (para el tempo efectivo y las marcas), si se tiene. */
  song?: () => SongView | null | undefined;
  /** Crossfade global (ajuste): lo que propone «aplicar a todo el medley». */
  defaultSeconds?: () => number;
};

function warningText(t: Translate, warning: CrossfadeWarning): string {
  switch (warning.kind) {
    case "tempo":
      return t("transport.status.crossfadeWarnTempo", {
        out: Math.round(warning.outgoingBpm),
        in: Math.round(warning.incomingBpm),
      });
    case "markers":
      return t("transport.status.crossfadeWarnMarkers", { count: warning.count });
    case "finalSection":
      return t("transport.status.crossfadeWarnFinalSection");
  }
}

/**
 * Handlers del crossfade con solape (comando `set_song_crossfade`, paso 03).
 * Fábrica con dependencias inyectadas: el monolito solo la invoca. El valor
 * se acota a los topes de D2; los avisos (D8, D9) son informativos y nunca
 * bloquean.
 */
export function createOverlapCrossfadeHandlers(deps: OverlapCrossfadeDeps) {
  /** Pone `seconds` (0 = quitar) en `incoming`; devuelve los avisos que salieron. */
  const set = async (incoming: SongRegionSummary, seconds: number): Promise<CrossfadeWarning[]> => {
    const regions = deps.regions();
    const outgoing = previousSong(incoming, regions);
    if (!outgoing) return [];
    const value = clampCrossfadeSeconds(seconds, maxCrossfadeSeconds(outgoing, incoming));
    // Las marcas solo son de la saliente mientras la unión no está solapada.
    const markers: readonly SectionMarkerSummary[] =
      (incoming.crossfadeSeconds ?? 0) > 0 ? [] : (deps.song?.()?.sectionMarkers ?? []);
    const warnings =
      value > 0 ? crossfadeWarnings(deps.song?.(), outgoing, incoming, value, markers) : [];
    await deps.runAction(async () => {
      const snapshot = await setSongCrossfade(incoming.id, value > 0 ? value : null);
      deps.applyPlaybackSnapshot(snapshot);
      const base =
        value > 0
          ? deps.t("transport.status.crossfadeOverlapSet", {
              name: outgoing.name,
              next: incoming.name,
              seconds: formatFadeSeconds(value),
            })
          : deps.t("transport.status.crossfadeOverlapRemoved", {
              name: outgoing.name,
              next: incoming.name,
            });
      deps.setStatus([base, ...warnings.map((w) => warningText(deps.t, w))].join(" "));
    });
    return warnings;
  };

  const promptAndSet = async (incoming: SongRegionSummary) => {
    const outgoing = previousSong(incoming, deps.regions());
    if (!outgoing) return;
    const max = maxCrossfadeSeconds(outgoing, incoming);
    const input = await promptDialog(
      deps.t("transport.prompt.crossfadeOverlap", { name: outgoing.name, max: formatFadeSeconds(max) }),
      formatFadeSeconds(incoming.crossfadeSeconds ?? deps.defaultSeconds?.() ?? 0),
    );
    if (input === null) return;
    const seconds = parseFadeSeconds(input);
    if (seconds === null) return;
    await set(incoming, seconds);
  };

  /** Las uniones del medley de `region` (cada entrante con su saliente). */
  const medleyJunctions = (region: SongRegionSummary): SongRegionSummary[] => {
    const ordered = [...deps.regions()].sort((a, b) => a.startSeconds - b.startSeconds);
    const result: SongRegionSummary[] = [];
    for (let index = 1; index < ordered.length; index += 1) {
      if (
        ordered[index - 1].flowsIntoNext &&
        region.medley &&
        ordered[index].medley === region.medley
      ) {
        result.push(ordered[index]);
      }
    }
    return result;
  };

  /** «Aplicar a todo el medley»: una llamada por unión. */
  const applyToMedley = async (region: SongRegionSummary, seconds: number) => {
    for (const incoming of medleyJunctions(region)) {
      // Las posiciones cambian tras cada llamada: se releen del estado actual.
      const fresh = deps.regions().find((r) => r.id === incoming.id) ?? incoming;
      await set(fresh, seconds);
    }
  };

  return { set, promptAndSet, applyToMedley, medleyJunctions };
}

/** Entradas del submenú «Crossfade ▸» para la unión `outgoing` → `incoming`. */
export function overlapMenuActions(
  outgoing: SongRegionSummary,
  incoming: SongRegionSummary,
  deps: OverlapCrossfadeDeps,
): ContextMenuAction[] {
  const handlers = createOverlapCrossfadeHandlers(deps);
  const current = incoming.crossfadeSeconds ?? 0;
  const actions: ContextMenuAction[] = [
    {
      label: deps.t("transport.menu.crossfadeOverlapSet", { seconds: formatFadeSeconds(current) }),
      onSelect: async () => {
        await handlers.promptAndSet(incoming);
      },
    },
    {
      label: deps.t("transport.menu.crossfadeOverlapRemove"),
      disabled: current === 0,
      onSelect: async () => {
        await handlers.set(incoming, 0);
      },
    },
  ];
  if (handlers.medleyJunctions(outgoing).length > 1) {
    actions.push({
      label: deps.t("transport.menu.crossfadeOverlapApplyAll", {
        seconds: formatFadeSeconds(current || deps.defaultSeconds?.() || 0),
      }),
      disabled: (current || deps.defaultSeconds?.() || 0) <= 0,
      onSelect: async () => {
        await handlers.applyToMedley(outgoing, current || deps.defaultSeconds?.() || 0);
      },
    });
  }
  return actions;
}
