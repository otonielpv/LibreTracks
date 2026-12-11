import { create } from "zustand";

import type { CommunityPackDetail, CommunityPackInfo, CommunityUpload } from "../../desktopApi";

export const COMMUNITY_NOTICE_KEY = "lt.cueCommunity.noticeAccepted";

function noticeAlreadyAccepted(): boolean {
  try {
    return localStorage.getItem(COMMUNITY_NOTICE_KEY) === "1";
  } catch {
    return false;
  }
}

type CommunityState = {
  browserOpen: boolean;
  /** Pack local que se está compartiendo, o null. */
  shareTarget: string | null;
  noticeAccepted: boolean;
  query: string;
  tag: string;
  page: number;
  packs: CommunityPackInfo[];
  hasMore: boolean;
  loading: boolean;
  /** Código del último error de red o del servicio, para traducirlo. */
  error: { code: string; message: string } | null;
  /** Confirmación de la última acción (instalado, denunciado...). */
  message: string | null;
  detail: { info: CommunityPackInfo; data: CommunityPackDetail | null; loading: boolean } | null;
  uploads: CommunityUpload[];
  /** Ids ya denunciados desde esta instalación en esta ejecución. */
  reported: string[];
  set: (patch: Partial<Omit<CommunityState, "set">>) => void;
  acceptNotice: () => void;
};

export const useCommunityStore = create<CommunityState>((set) => ({
  browserOpen: false,
  shareTarget: null,
  noticeAccepted: noticeAlreadyAccepted(),
  query: "",
  tag: "",
  page: 0,
  packs: [],
  hasMore: false,
  loading: false,
  error: null,
  message: null,
  detail: null,
  uploads: [],
  reported: [],
  set: (patch) => set(patch),
  acceptNotice: () => {
    try {
      localStorage.setItem(COMMUNITY_NOTICE_KEY, "1");
    } catch {
      /* sin almacenamiento: el aviso vuelve a salir */
    }
    set({ noticeAccepted: true });
  },
}));

/** Para `testUtils.tsx`: un store sobrevive al desmontaje. */
export function resetCommunityStore() {
  try {
    localStorage.removeItem(COMMUNITY_NOTICE_KEY);
  } catch {
    /* nada que limpiar */
  }
  useCommunityStore.setState({
    browserOpen: false,
    shareTarget: null,
    noticeAccepted: false,
    query: "",
    tag: "",
    page: 0,
    packs: [],
    hasMore: false,
    loading: false,
    error: null,
    message: null,
    detail: null,
    uploads: [],
    reported: [],
  });
}
