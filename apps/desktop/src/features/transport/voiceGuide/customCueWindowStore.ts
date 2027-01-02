import { create } from "zustand";
import type { CustomVoiceCue } from "@libretracks/shared/models";

/**
 * La ventana de anuncios personalizados. Es la misma para las dos cosas que se
 * hacen con ellos: gestionarlos (desde el panel de la guía) y elegir uno para
 * una marca (desde los menús de tipo). En un store para que los menús, que no
 * son componentes, la abran con una llamada.
 */
export type CustomCuePick = {
  /** El que ya tiene la marca, para señalarlo. */
  current: string | null;
  onPick: (cue: CustomVoiceCue) => void;
};

type CustomCueWindowState = {
  open: boolean;
  /** `null` = solo gestionar. */
  pick: CustomCuePick | null;
  close: () => void;
};

export const useCustomCueWindowStore = create<CustomCueWindowState>()((set) => ({
  open: false,
  pick: null,
  close: () => set({ open: false, pick: null }),
}));

export const openCustomCueManager = () =>
  useCustomCueWindowStore.setState({ open: true, pick: null });

export const pickCustomCue = (
  onPick: (cue: CustomVoiceCue) => void,
  current: string | null = null,
) => useCustomCueWindowStore.setState({ open: true, pick: { current, onPick } });

const RECENT_KEY = "libretracks.recentCustomCues";
const RECENT_MAX = 5;

/** Los últimos que se pusieron en una marca, del más reciente al más antiguo. */
export function recentCustomCueNames(): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(stored) ? stored.filter((name) => typeof name === "string") : [];
  } catch {
    return [];
  }
}

export function rememberCustomCue(name: string) {
  const names = [name, ...recentCustomCueNames().filter((other) => other !== name)];
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(names.slice(0, RECENT_MAX)));
  } catch {
    // Sin almacenamiento no hay recientes; elegir funciona igual.
  }
}
