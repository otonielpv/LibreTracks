import { create } from "zustand";

import type {
  CueAssignment,
  CueLibraryData,
  CuePlacementRequest,
  CueUnresolvedReport,
} from "../desktopApi";
import type { CueLibraryHandlers } from "./cueLibraryHandlers";

/** Una colocación a medias: el backend pidió asignar referencias (D5). */
export type PendingAssignment = {
  requests: CuePlacementRequest[];
  targetTrackId: string | null;
  unresolved: CueUnresolvedReport[];
};

type CueLibraryState = {
  data: CueLibraryData;
  isLoading: boolean;
  search: string;
  /** Packs desplegados en la lista. */
  expandedPackIds: string[];
  pending: PendingAssignment | null;
  /** Lo monta el anfitrión del panel; los menús lo usan sin pasar por React. */
  handlers: CueLibraryHandlers | null;
  setData: (data: CueLibraryData) => void;
  setLoading: (isLoading: boolean) => void;
  setSearch: (search: string) => void;
  togglePack: (packId: string) => void;
  setPending: (pending: PendingAssignment | null) => void;
  setHandlers: (handlers: CueLibraryHandlers | null) => void;
};

export const EMPTY_CUE_LIBRARY: CueLibraryData = { items: [], packs: [] };

export const useCueLibraryStore = create<CueLibraryState>((set) => ({
  data: EMPTY_CUE_LIBRARY,
  isLoading: false,
  search: "",
  expandedPackIds: [],
  pending: null,
  handlers: null,
  setData: (data) => set({ data }),
  setLoading: (isLoading) => set({ isLoading }),
  setSearch: (search) => set({ search }),
  togglePack: (packId) =>
    set((state) => ({
      expandedPackIds: state.expandedPackIds.includes(packId)
        ? state.expandedPackIds.filter((id) => id !== packId)
        : [...state.expandedPackIds, packId],
    })),
  setPending: (pending) => set({ pending }),
  setHandlers: (handlers) => set({ handlers }),
}));

/** Para `testUtils.tsx`: un store sobrevive al desmontaje. */
export function resetCueLibraryStore() {
  useCueLibraryStore.setState({
    data: EMPTY_CUE_LIBRARY,
    isLoading: false,
    search: "",
    expandedPackIds: [],
    pending: null,
    handlers: null,
  });
}

export type { CueAssignment };
