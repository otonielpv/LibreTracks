import type { SongRegionSummary } from "@libretracks/shared/models";

import { formatCrossfadeSeconds } from "./crossfadeWindows";
import { songDropOutcome } from "./songDropOutcome";

type Translate = (key: string, options?: Record<string, unknown>) => string;

/**
 * El aviso de un arrastre de canción en la DAW que toca un crossfade, o null
 * (ver `songDropOutcome`, que anticipa la decisión del backend).
 */
export function crossfadeMoveStatus(
  t: Translate,
  regions: readonly SongRegionSummary[],
  regionId: string,
  deltaSeconds: number,
): string | null {
  const region = regions.find((entry) => entry.id === regionId);
  if (!region) return null;
  const outcome = songDropOutcome(regions, regionId, region.startSeconds + deltaSeconds);
  if (!outcome.outgoing) return null;
  const names = { name: outcome.outgoing.name, next: region.name };
  const seconds = formatCrossfadeSeconds(outcome.seconds);
  switch (outcome.kind) {
    case "crossfade":
      return t("transport.status.crossfadeOverlapSet", { ...names, seconds });
    case "join":
      return t("transport.status.crossfadeMedleyJoined", { ...names, seconds });
    default:
      return outcome.hadCrossfade ? t("transport.status.crossfadeOverlapRemoved", names) : null;
  }
}

/**
 * El aviso de reordenar canciones: un crossfade es de la unión entre dos
 * canciones concretas y se quita si la anterior de la entrante cambia (igual
 * que `reconcile_crossfades`). null si no se quita ninguno.
 */
export function crossfadeReorderStatus(
  t: Translate,
  regions: readonly SongRegionSummary[],
  regionId: string,
  targetIndex: number,
): string | null {
  const before = [...regions].sort((a, b) => a.startSeconds - b.startSeconds);
  const from = before.findIndex((entry) => entry.id === regionId);
  if (from < 0) return null;
  const after = [...before];
  const [moved] = after.splice(from, 1);
  after.splice(Math.max(0, Math.min(targetIndex, after.length)), 0, moved);
  const removed: string[] = [];
  before.forEach((region, index) => {
    if (index === 0 || !((region.crossfadeSeconds ?? 0) > 0) || !before[index - 1].flowsIntoNext) return;
    const newIndex = after.findIndex((entry) => entry.id === region.id);
    if (newIndex === 0 || after[newIndex - 1].id !== before[index - 1].id) {
      removed.push(`«${before[index - 1].name}» → «${region.name}»`);
    }
  });
  if (removed.length === 0) return null;
  return t("transport.status.crossfadeReorderDropped", {
    count: removed.length,
    joins: removed.join(", "),
  });
}
