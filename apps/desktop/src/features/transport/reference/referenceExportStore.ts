import { create } from "zustand";

/** Qué se exporta como versión de referencia: una canción o la sesión entera. */
export type ReferenceExportTarget =
  | { kind: "song"; regionId: string; regionName: string }
  | { kind: "session" };

type ReferenceExportState = {
  target: ReferenceExportTarget | null;
  open: (target: ReferenceExportTarget) => void;
  close: () => void;
};

export const useReferenceExportStore = create<ReferenceExportState>((set) => ({
  target: null,
  open: (target) => set({ target }),
  close: () => set({ target: null }),
}));
