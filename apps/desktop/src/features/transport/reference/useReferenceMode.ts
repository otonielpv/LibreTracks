import type { TFunction } from "i18next";

import type { ReferenceInfo, ReferenceRegionInfo } from "@libretracks/shared/models";
import { REFERENCE_ALLOWED_COMMANDS } from "@libretracks/shared/guestCommandTable";

import { useSongStore } from "../songStore";

/**
 * Modo de versión de referencia (plan reference-mode). El estado vive en
 * `SongView.reference` (lo pone el backend desde `reference.json`): no hay un
 * segundo store que pueda desincronizarse. Selector estrecho: solo re-renderiza
 * cuando cambia la propia referencia.
 */
export function useReferenceMode(): ReferenceInfo | null {
  return useSongStore((state) => state.song?.reference ?? null);
}

/** Las canciones de referencia de una sesión normal (vacío si no hay). */
export function useReferenceRegions(): ReferenceRegionInfo[] {
  return useSongStore((state) => state.song?.referenceRegions ?? EMPTY_REGIONS);
}

const EMPTY_REGIONS: ReferenceRegionInfo[] = [];

/**
 * ¿Esta canción es de solo lectura? Sí si toda la sesión es de referencia o si
 * es una de las canciones de referencia importadas en una sesión normal.
 */
export function useIsReferenceRegion(regionId: string): boolean {
  return useSongStore(
    (state) =>
      Boolean(state.song?.reference) ||
      (state.song?.referenceRegions?.some((entry) => entry.regionId === regionId) ?? false),
  );
}

/** Lo que el backend rechazaría en modo referencia. Misma lista que él. */
export function isReferenceBlocked(command: string): boolean {
  return !REFERENCE_ALLOWED_COMMANDS.has(command);
}

/** Para un botón o entrada de menú: deshabilitado con motivo, no oculto. */
export function referenceLock(
  reference: ReferenceInfo | null,
  command: string,
  t: TFunction,
): { disabled: boolean; title?: string } {
  if (reference && isReferenceBlocked(command)) {
    return { disabled: true, title: t("reference.blockedTitle") };
  }
  return { disabled: false };
}

/** Para menús, que se construyen fuera de un componente: lee el estado ahora. */
export function referenceBlockedNow(command: string): boolean {
  return Boolean(useSongStore.getState().song?.reference) && isReferenceBlocked(command);
}
