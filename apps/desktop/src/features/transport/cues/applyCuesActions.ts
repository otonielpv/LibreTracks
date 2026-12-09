import { useSongStore } from "../songStore";
import { openApplyCues, quartersPerBar, useApplyCuesStore } from "./applyCuesStore";
import { useCueLibraryStore } from "./cueLibraryStore";

/** «Aplicar cues…» a todas las canciones del setlist. */
export function openApplyCuesToAll(packId?: string | null) {
  const regions = useSongStore.getState().song?.regions ?? [];
  openApplyCues({ regionIds: regions.map((region) => region.id), packId });
}

/** «Guardar cues de esta canción como pack…»: abre el editor con las reglas deducidas. */
export async function saveSongCuesAsPack(regionId: string) {
  const pack = await useCueLibraryStore.getState().handlers?.capturePackForSong(regionId);
  if (!pack) return;
  const song = useSongStore.getState().song;
  useApplyCuesStore.getState().edit(pack, quartersPerBar(song?.timeSignature));
}

/** «Exportar cues de esta canción…»: `capture_cue_pack` y guardar como `.ltcues`. */
export async function exportSongCues(regionId: string) {
  const handlers = useCueLibraryStore.getState().handlers;
  const pack = await handlers?.capturePackForSong(regionId);
  if (pack) await handlers?.exportPackFile(pack);
}

/** «Editar reglas» de un pack de la biblioteca. */
export function editPackRules(packId: string) {
  const pack = useCueLibraryStore.getState().data.packs.find((p) => p.id === packId);
  if (!pack) return;
  useApplyCuesStore.getState().edit(pack, quartersPerBar(useSongStore.getState().song?.timeSignature));
}
