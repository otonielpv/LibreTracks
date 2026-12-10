import { create } from "zustand";

import type { CuePack } from "../desktopApi";

/** Qué canciones y qué pack mira el diálogo «Aplicar cues…». */
export type ApplyCuesTarget = {
  regionIds: string[];
  packId?: string | null;
  /** Pista MIDI ya elegida (p. ej. en el diálogo de importar). */
  targetTrackId?: string | null;
};

type ApplyCuesState = {
  target: ApplyCuesTarget | null;
  /** Pack abierto en el editor de reglas (borrador; se guarda con «Guardar»). */
  editing: { pack: CuePack; beatsPerBar: number } | null;
  show: (target: ApplyCuesTarget) => void;
  close: () => void;
  edit: (pack: CuePack, beatsPerBar?: number) => void;
  closeEditor: () => void;
};

export const useApplyCuesStore = create<ApplyCuesState>((set) => ({
  target: null,
  editing: null,
  show: (target) => set({ target }),
  close: () => set({ target: null }),
  edit: (pack, beatsPerBar = 4) => set({ editing: { pack, beatsPerBar } }),
  closeEditor: () => set({ editing: null }),
}));

/**
 * Único punto de entrada de «Aplicar cues…»: los menús de canción de la DAW,
 * Setlist, Live y Compacta, la selección múltiple y el menú del pack llaman a
 * esto (D13), cada uno con sus canciones.
 */
export const openApplyCues = (target: ApplyCuesTarget) =>
  useApplyCuesStore.getState().show(target);

/** Pulsos (negras) por compás de una firma "6/8", "3/4"... */
export function quartersPerBar(timeSignature: string | undefined): number {
  const [num, den] = (timeSignature ?? "4/4").split("/").map(Number);
  if (!num || !den) return 4;
  return (num * 4) / den;
}

/** Nombres de pista MIDI a los que apuntan los items (sin repetir). */
export function destinationNames(items: { destination?: { trackName: string } | null }[]): string[] {
  const names = new Set<string>();
  for (const item of items) {
    const name = item.destination?.trackName?.trim();
    if (name) names.add(name);
  }
  return [...names];
}

export function resetApplyCuesStore() {
  useApplyCuesStore.setState({ target: null, editing: null });
}
