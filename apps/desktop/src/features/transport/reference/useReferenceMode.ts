import type { TFunction } from "i18next";

import type { ReferenceInfo } from "@libretracks/shared/models";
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
