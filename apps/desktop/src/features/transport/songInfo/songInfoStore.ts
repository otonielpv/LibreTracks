import { create } from "zustand";
import type { SongRegionSummary, SongView } from "@libretracks/shared/models";

/**
 * Cuándo sale el diálogo «Datos de la canción»: al cargar una canción que
 * aún no tiene escala (la que dice desde dónde se transpone). Recuerda en
 * este equipo las canciones a las que se dijo «Ahora no» y si no hay que
 * volver a preguntar; desde el menú de la canción se abre siempre.
 */
const DISMISSED_KEY = "lt-song-info-dismissed";
const NEVER_KEY = "lt-song-info-never";

function readDismissed(): string[] {
  try {
    const raw = window.localStorage.getItem(DISMISSED_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

function readNever(): boolean {
  // Under WebDriver the automatic prompt would pop over every spec that loads
  // audio and intercept its clicks; the one opened from the song's menu still
  // shows (forcedRegionId), which is what the guide screenshots use.
  if (typeof navigator !== "undefined" && navigator.webdriver === true) return true;
  try {
    return window.localStorage.getItem(NEVER_KEY) === "true";
  } catch {
    return false;
  }
}

type SongInfoState = {
  /** Sesión (id) y canciones que ya tenía al abrirse: solo se pregunta por
   * las que se cargan después. */
  baselineSongId: string | null;
  baselineRegionIds: string[];
  dismissed: string[];
  never: boolean;
  /** Canción abierta a mano (menú), aunque ya tenga escala. */
  forcedRegionId: string | null;
  dismiss: (regionId: string) => void;
  setNever: (never: boolean) => void;
  open: (regionId: string) => void;
  closeForced: () => void;
  /** Al ver una sesión nueva, sus canciones de entonces no preguntan. */
  noteSession: (song: SongView | null) => void;
};

export const useSongInfoStore = create<SongInfoState>()((set, get) => ({
  baselineSongId: null,
  baselineRegionIds: [],
  noteSession: (song) => {
    if (!song || song.id === get().baselineSongId) return;
    set({ baselineSongId: song.id, baselineRegionIds: (song.regions ?? []).map((region) => region.id) });
  },
  dismissed: readDismissed(),
  never: readNever(),
  forcedRegionId: null,
  dismiss: (regionId) => {
    const dismissed = [...new Set([...get().dismissed, regionId])].slice(-500);
    set({ dismissed });
    try {
      window.localStorage.setItem(DISMISSED_KEY, JSON.stringify(dismissed));
    } catch {
      // Sin almacenamiento: vale para esta sesión.
    }
  },
  setNever: (never) => {
    set({ never });
    try {
      window.localStorage.setItem(NEVER_KEY, String(never));
    } catch {
      // Igual.
    }
  },
  open: (regionId) => set({ forcedRegionId: regionId }),
  closeForced: () => set({ forcedRegionId: null }),
}));

/** Abre el diálogo para una canción (desde su menú). */
export function openSongInfo(regionId: string) {
  useSongInfoStore.getState().open(regionId);
}

/** La canción por la que preguntar ahora: la forzada o la primera, en orden,
 * cargada después de abrir la sesión, sin escala y sin «Ahora no». */
export function songInfoTarget(
  song: SongView | null,
  state: Pick<
    SongInfoState,
    "dismissed" | "never" | "forcedRegionId" | "baselineSongId" | "baselineRegionIds"
  >,
): SongRegionSummary | null {
  if (!song) return null;
  const regions = [...(song.regions ?? [])].sort((a, b) => a.startSeconds - b.startSeconds);
  if (state.forcedRegionId) {
    return regions.find((region) => region.id === state.forcedRegionId) ?? null;
  }
  if (state.never || state.baselineSongId !== song.id) return null;
  return (
    regions.find(
      (region) =>
        !region.key &&
        !state.dismissed.includes(region.id) &&
        !state.baselineRegionIds.includes(region.id),
    ) ?? null
  );
}

const SOLFEGE: Record<string, string> = {
  C: "Do",
  "C#": "Do#",
  D: "Re",
  "D#": "Re#",
  E: "Mi",
  F: "Fa",
  "F#": "Fa#",
  G: "Sol",
  "G#": "Sol#",
  A: "La",
  "A#": "La#",
  B: "Si",
};

/** «C» → «Do», «Am» → «La»: la nota en solfeo, sin el modo. */
export function solfegeOf(key: string): string {
  const note = key.endsWith("m") ? key.slice(0, -1) : key;
  return SOLFEGE[note] ?? note;
}
