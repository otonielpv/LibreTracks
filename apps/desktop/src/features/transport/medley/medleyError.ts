import type { TFunction } from "i18next";

import type { SongView } from "@libretracks/shared/models";

import { formatTransportError } from "../errors/formatTransportError";

/**
 * Errores de validación de la canción que salen al encajar el medley (una
 * región con inicio ≥ fin, regiones solapadas). No los provoca nada que el
 * usuario haya elegido en el asistente: son un fallo nuestro al recolocar.
 */
const LAYOUT_PATTERN = /has invalid bounds|regions are out of order or overlap/i;

export type MedleyErrorMessage = {
  /** Lo que se le dice al usuario. */
  message: string;
  /** El error crudo, para que una captura de pantalla nos sirva de algo. */
  detail: string | null;
};

/**
 * Mensaje del asistente de medley cuando `create_medley` falla. El backend
 * deshace todo lo que hubiera hecho, así que siempre se puede decir que la
 * sesión está como estaba.
 */
export function medleyErrorMessage(
  cause: unknown,
  t: TFunction,
  song: SongView | null,
): MedleyErrorMessage {
  const raw = cause instanceof Error ? cause.message : String(cause);
  if (LAYOUT_PATTERN.test(raw)) {
    return { message: t("transport.medley.errorLayout"), detail: raw };
  }
  const reason = formatTransportError(cause, t, song);
  return {
    message: t("transport.medley.errorFailed", { reason }),
    // Si el formateador no lo reconoció ya devuelve el texto crudo.
    detail: reason === raw ? null : raw,
  };
}
