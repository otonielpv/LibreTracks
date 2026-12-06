import { create } from "zustand";
import type { SongRegionSummary } from "@libretracks/shared/models";

/** El asistente de medley: abierto con unas canciones ya elegidas, en orden. */
type MedleyDialogState = {
  regionIds: string[] | null;
  /** Nombre con el que se abre (editar un medley que ya existe). */
  name: string | null;
  open: (regionIds: string[], name?: string | null) => void;
  close: () => void;
};

export const useMedleyStore = create<MedleyDialogState>((set) => ({
  regionIds: null,
  name: null,
  open: (regionIds, name = null) => set({ regionIds, name }),
  close: () => set({ regionIds: null, name: null }),
}));

export const openMedleyDialog = (regionIds: string[], name?: string | null) =>
  useMedleyStore.getState().open(regionIds, name);

/** Las canciones por orden de la lista (el setlist). */
export function songsInOrder(regions: readonly SongRegionSummary[]): SongRegionSummary[] {
  return [...regions].sort((a, b) => a.startSeconds - b.startSeconds);
}

/** Las canciones del medley al que pertenece `region` (seguidas, mismo
 * nombre), en orden. Vacío si la canción no está en un medley. */
export function medleyOf(
  regions: readonly SongRegionSummary[],
  region: SongRegionSummary,
): SongRegionSummary[] {
  if (!region.medley) return [];
  const ordered = songsInOrder(regions);
  const index = ordered.findIndex((candidate) => candidate.id === region.id);
  if (index < 0) return [];
  let first = index;
  while (first > 0 && ordered[first - 1].medley === region.medley) first -= 1;
  let last = index;
  while (last < ordered.length - 1 && ordered[last + 1].medley === region.medley) last += 1;
  const group = ordered.slice(first, last + 1);
  return group.length > 1 ? group : [];
}
