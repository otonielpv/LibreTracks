import { parseSongKey } from "@libretracks/shared/models";

/**
 * Cómo enlazar los tonos de las canciones de un medley.
 * - keep: cada canción en su tono de ahora.
 * - first: todas en el tono de la primera (o su relativo menor/mayor).
 * - smooth: cada canción entra en un tono vecino de donde acabó la anterior
 *   (el mismo, una quinta arriba o una cuarta arriba: los vecinos de la rueda
 *   Camelot que usan los DJ), con el menor cambio posible de su tono original.
 * - lift: «escalera»; cada canción entra `liftStep` semitonos por encima de
 *   donde acabó la anterior, para que el medley vaya subiendo de energía.
 */
export type MedleyKeyStrategy = "keep" | "first" | "smooth" | "lift";

export type MedleySongKey = {
  /** Nota ORIGINAL con la que arranca la canción (sin transponer). */
  startKey: string | null;
  /** Nota ORIGINAL con la que acaba (la del último cambio de nota, o la
   * misma). */
  endKey: string | null;
  /** Transposición total de ahora. */
  transpose: number;
  /** Lo que su último cambio de tono sube (o baja) sobre esa transposición
   * al acabar: un último coro a +1 acaba un semitono más arriba. Los cambios
   * de tono se mueven con la transposición de la canción. 0 sin cambios. */
  endPitchOffset?: number;
};

const MIN_TRANSPOSE = -12;
const MAX_TRANSPOSE = 12;

const mod12 = (value: number) => ((value % 12) + 12) % 12;

/** El desplazamiento más corto (−6..5) que lleva de una nota a otra. */
export function shortestShift(from: number, to: number): number {
  const up = mod12(to - from);
  return up > 5 ? up - 12 : up;
}

/** Tónica de la tonalidad mayor relativa: Em y G comparten armadura y se
 * enlazan sin cambiar nada. */
function relativeMajor(key: string | null): number | null {
  const parsed = parseSongKey(key);
  if (!parsed) return null;
  return parsed.minor ? mod12(parsed.semitone + 3) : parsed.semitone;
}

const clamp = (value: number) => Math.max(MIN_TRANSPOSE, Math.min(MAX_TRANSPOSE, value));

/**
 * La transposición total que propone cada estrategia para cada canción, en
 * orden. Una canción sin nota conocida se queda como está (y la siguiente se
 * enlaza con la anterior que sí la tenía). La primera canción nunca se toca:
 * es la referencia.
 */
export function planMedleyTransposes(
  songs: readonly MedleySongKey[],
  strategy: MedleyKeyStrategy,
  liftStep = 1,
): number[] {
  const result = songs.map((song) => song.transpose);
  if (strategy === "keep" || songs.length === 0) return result;

  const firstStart = relativeMajor(songs[0].startKey);
  // Dónde acabó (relativo mayor, ya transpuesto) la última canción con nota.
  const firstEnd = relativeMajor(songs[0].endKey ?? songs[0].startKey);
  let previousEnd =
    firstEnd === null ? null : mod12(firstEnd + songs[0].transpose + (songs[0].endPitchOffset ?? 0));

  for (let index = 1; index < songs.length; index += 1) {
    const song = songs[index];
    const start = relativeMajor(song.startKey);
    const end = relativeMajor(song.endKey ?? song.startKey);
    if (start === null) continue;

    let shift: number | null = null;
    if (strategy === "first" && firstStart !== null) {
      shift = shortestShift(start, mod12(firstStart + songs[0].transpose));
    } else if (strategy === "smooth" && previousEnd !== null) {
      // El mismo tono, una quinta arriba o una cuarta arriba; gana el que
      // menos aleja la canción de su tono original (y, a igualdad, el mismo).
      const targets = [previousEnd, mod12(previousEnd + 7), mod12(previousEnd + 5)];
      for (const target of targets) {
        const candidate = shortestShift(start, target);
        if (shift === null || Math.abs(candidate) < Math.abs(shift)) shift = candidate;
      }
    } else if (strategy === "lift" && previousEnd !== null) {
      shift = shortestShift(start, mod12(previousEnd + liftStep));
    }

    if (shift !== null) result[index] = clamp(shift);
    if (end !== null) previousEnd = mod12(end + result[index] + (song.endPitchOffset ?? 0));
  }
  return result;
}
