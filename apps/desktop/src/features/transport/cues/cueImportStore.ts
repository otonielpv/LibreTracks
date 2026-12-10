import { create } from "zustand";

import type { CueImportPreview } from "../desktopApi";

/** Lo leído de unos ficheros de cues, a la espera de que el usuario decida. */
export type CueImportRequest = {
  preview: CueImportPreview;
  /** Nombre por defecto del pack (el del fichero). */
  defaultName: string;
  /** Si se soltó sobre una canción: también se ofrece «Aplicar a esta canción». */
  regionId?: string | null;
  /** Si se soltó en el timeline: el instante (tiempo de vista) donde colocar. */
  dropSeconds?: number | null;
};

type CueImportState = {
  request: CueImportRequest | null;
  show: (request: CueImportRequest) => void;
  close: () => void;
};

export const useCueImportStore = create<CueImportState>((set) => ({
  request: null,
  show: (request) => set({ request }),
  close: () => set({ request: null }),
}));

export function resetCueImportStore() {
  useCueImportStore.setState({ request: null });
}
