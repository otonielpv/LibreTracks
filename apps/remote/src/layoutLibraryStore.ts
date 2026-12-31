/**
 * LibreTracks' layout library, as its server sends it. Apart from
 * `layoutLibrary.ts` because it loads before `App`, together with the
 * downloaded languages: nothing here may read a text (see `main.tsx`).
 */
import type { LibraryLayout } from "@libretracks/shared/remoteLayouts";
import { create } from "zustand";

type LibraryState = {
  /** Null until LibreTracks answers (an app from before never does). */
  layouts: LibraryLayout[] | null;
  receive: (payload: unknown) => void;
};

export const useLayoutLibraryStore = create<LibraryState>()((set) => ({
  layouts: null,
  receive: (payload) => {
    const raw = (payload as { layouts?: unknown } | null)?.layouts;
    if (!Array.isArray(raw)) return;
    set({
      layouts: raw.filter(
        (entry): entry is LibraryLayout =>
          typeof entry?.id === "string" && typeof entry.name === "string" && typeof entry.updatedAt === "number",
      ),
    });
  },
}));

/** Asked for before the first render, so a link to a layout opens on it
 * instead of flashing another one. Never waits long. */
export async function loadLayoutLibrary(timeoutMs = 1500): Promise<void> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch("/api/layouts", { signal: controller.signal });
    if (response.ok) useLayoutLibraryStore.getState().receive(await response.json());
  } catch {
    // An older app, or no answer: the socket brings it later, if ever.
  } finally {
    clearTimeout(timer);
  }
}
