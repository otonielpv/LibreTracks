/**
 * Densidad del relleno directo de la onda (el que se pinta mientras falta un
 * tile), calibrada con lo que cuesta DE VERDAD en este dispositivo.
 *
 * Medido a pantalla llena con 16 pistas, una columna cada 2 px cuesta ~1,9 ms
 * en un PC y ~12 ms en una Galaxy Tab A7 (~7 veces más). Un valor fijo o es
 * tosco en los equipos rápidos o se come el frame en los lentos, y una lista
 * de modelos envejece mal. En su lugar se mide el coste por columna de cada
 * frame que dibuja relleno y se elige cuántos px van por columna para que un
 * relleno de pantalla ENTERA (el peor caso: un zoom rápido sin ningún tile)
 * quepa en `BUDGET_MS`.
 */

/** Lo que puede gastar un frame en relleno. Los tiles tienen otros 4 ms. */
export const SKETCH_BUDGET_MS = 3;
export const SKETCH_MIN_COLUMN_PX = 1;
export const SKETCH_MAX_COLUMN_PX = 8;
/** Por debajo de esto la medida es casi toda ruido del reloj (~0,1 ms). */
const MIN_COLUMNS_TO_LEARN = 2000;
const SMOOTHING = 0.25;

/** Puntos de partida (ms por columna) medidos; se corrigen solos en pocos frames. */
export const DESKTOP_INITIAL_MS_PER_COLUMN = 1.25e-4;
export const MOBILE_INITIAL_MS_PER_COLUMN = 1.15e-3;
/** iOS (iPhone/iPad con iOS 15+, todos de gama media o alta): entre los dos.
 *  Basta para empezar en directo con pocos carriles; si el equipo resulta más
 *  lento, lo medido en directo lo devuelve a tiles en unos frames. */
export const IOS_INITIAL_MS_PER_COLUMN = 3e-4;

/**
 * Pintado directo EN LUGAR de tiles (como LMMS): una columna por px, a la
 * resolución real de la pantalla y sin memoria de tiles. Los tiles se
 * rasterizan a DPR <= 2 y alto <= 256 px físicos para no reventar la caché, y
 * en un iPhone (DPR 3, carriles altos) eso se ve borroso: se estiran 1,5x en
 * horizontal y hasta 2x en vertical. Se entra cuando una pantalla entera a
 * 1 col/px cuesta menos de `DIRECT_ENTER` del presupuesto y se sale por encima
 * de `DIRECT_EXIT`; la banda evita alternar de modo frame a frame.
 */
const DIRECT_ENTER = 0.6;
const DIRECT_EXIT = 1;

export function createSketchDensity(initialMsPerColumn: number) {
  let msPerColumn = initialMsPerColumn;
  let frameMs = 0;
  let frameColumns = 0;
  let direct = false;

  return {
    /** ¿Pintar la onda en directo este frame, sin tiles? */
    prefersDirect(screenColumns: number): boolean {
      const fullScreenMs = msPerColumn * Math.max(0, screenColumns);
      if (direct && fullScreenMs > SKETCH_BUDGET_MS * DIRECT_EXIT) direct = false;
      else if (!direct && fullScreenMs <= SKETCH_BUDGET_MS * DIRECT_ENTER) direct = true;
      return direct;
    },
    /** Px de pantalla por columna para un frame con `screenColumns` px de
     *  carril visibles (ancho x pistas visibles). */
    columnPx(screenColumns: number): number {
      const fullScreenMs = msPerColumn * Math.max(0, screenColumns);
      const px = Math.ceil(fullScreenMs / SKETCH_BUDGET_MS);
      return Math.min(SKETCH_MAX_COLUMN_PX, Math.max(SKETCH_MIN_COLUMN_PX, px));
    },
    /** Una llamada de relleno de este frame: cuánto tardó y cuántas columnas. */
    record(ms: number, columns: number) {
      frameMs += ms;
      frameColumns += columns;
    },
    /** Cierra el frame: aprende de él si dibujó bastante relleno. */
    endFrame() {
      if (frameColumns >= MIN_COLUMNS_TO_LEARN && frameMs >= 0) {
        const sample = frameMs / frameColumns;
        msPerColumn += (sample - msPerColumn) * SMOOTHING;
      }
      frameMs = 0;
      frameColumns = 0;
    },
    msPerColumn: () => msPerColumn,
  };
}

export type SketchDensity = ReturnType<typeof createSketchDensity>;
