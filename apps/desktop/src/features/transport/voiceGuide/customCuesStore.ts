import { create } from "zustand";
import type { CustomVoiceCue } from "@libretracks/shared/models";

import { listCustomVoiceCues, openCustomCuesFolder } from "../desktopApi";

/**
 * Los anuncios personalizados de la voz guía: cada WAV de la carpeta de cues
 * es una instrucción con el nombre del archivo. Los menús de tipo de marca
 * leen la lista de aquí (son síncronos); se refresca al abrir la voz guía o la
 * ventana de anuncios y en segundo plano cada vez que se abre un menú de tipos.
 * Refrescar también pone al día el banco de la voz guía si los archivos han
 * cambiado, así que un WAV recién metido suena sin reiniciar.
 */
type CustomCuesState = {
  cues: CustomVoiceCue[];
  loaded: boolean;
  refresh: () => Promise<CustomVoiceCue[]>;
  openFolder: () => Promise<string | null>;
};

export const useCustomCuesStore = create<CustomCuesState>()((set): CustomCuesState => ({
  cues: [],
  loaded: false,
  refresh: async (): Promise<CustomVoiceCue[]> => {
    try {
      const cues = await listCustomVoiceCues();
      set({ cues, loaded: true });
      return cues;
    } catch {
      // Sin backend (pruebas, modo invitado sin permiso): la lista se queda.
      let current: CustomVoiceCue[] = [];
      set((state) => {
        current = state.cues;
        return { loaded: true };
      });
      return current;
    }
  },
  openFolder: async () => {
    try {
      return await openCustomCuesFolder();
    } catch {
      return null;
    }
  },
}));

/** El texto de un anuncio personalizado por su nombre de archivo, aunque el
 * archivo ya no esté en la carpeta (la marca lo sigue diciendo así). */
export function customCueLabel(name: string | null | undefined): string {
  if (!name) return "";
  const cues: CustomVoiceCue[] = useCustomCuesStore.getState().cues;
  const known = cues.find((cue) => cue.name === name);
  if (known) return known.label;
  const words = name.split(/[_\-\s]+/).filter(Boolean).join(" ");
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : name;
}
