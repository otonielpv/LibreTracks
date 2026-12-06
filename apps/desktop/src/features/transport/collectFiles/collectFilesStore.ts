import { create } from "zustand";

/**
 * Whether the "Recopilar archivos en la sesión" modal is open. A store, like
 * Nivelar canciones, so the File menu opens it with one call and nothing is
 * threaded through TransportPanelContent.
 */
type CollectFilesStore = {
  open: boolean;
  show: () => void;
  close: () => void;
};

export const useCollectFilesStore = create<CollectFilesStore>()((set) => ({
  open: false,
  show: () => set({ open: true }),
  close: () => set({ open: false }),
}));

export const openCollectFiles = () => useCollectFilesStore.getState().show();
