/**
 * La rejilla de edición, como el menú de rejilla de Ableton:
 *
 * - adaptable (de «la más ancha» a «la más estrecha»): el paso depende del
 *   zoom, siempre con líneas a una separación cómoda en pantalla;
 * - fija (8 compases … 1/32): el paso es una figura, haga el zoom que haga;
 * - off: sin ajuste, los clips se mueven libremente;
 * - tresillos: el paso se multiplica por 2/3.
 *
 * El paso se mide en TIEMPOS (beats) de la canción, así que sigue los cambios
 * de tempo y de compás: mover un clip «ligado al tempo» lo deja en la
 * cuadrícula real aunque el tempo cambie a mitad de canción.
 *
 * El ajuste vive aquí (y no en cada llamada) para que TODAS las ediciones —
 * DAW, Setlist, móvil— usen la misma rejilla: `snapToTimelineGrid` lo lee.
 */

export type AdaptiveGridWidth = "widest" | "wide" | "medium" | "narrow" | "narrowest";
export type FixedGridValue = "8bars" | "4bars" | "2bars" | "1bar" | "1/2" | "1/4" | "1/8" | "1/16" | "1/32";

export type GridSetting =
  | { mode: "adaptive"; width: AdaptiveGridWidth; triplet: boolean }
  | { mode: "fixed"; value: FixedGridValue; triplet: boolean }
  | { mode: "off"; triplet: boolean };

export const ADAPTIVE_GRID_WIDTHS: AdaptiveGridWidth[] = ["widest", "wide", "medium", "narrow", "narrowest"];
export const FIXED_GRID_VALUES: FixedGridValue[] = [
  "8bars",
  "4bars",
  "2bars",
  "1bar",
  "1/2",
  "1/4",
  "1/8",
  "1/16",
  "1/32",
];

/** Lo de siempre: el beat cuando se ve, si no el compás. */
export const DEFAULT_GRID_SETTING: GridSetting = { mode: "adaptive", width: "medium", triplet: false };

/** Separación mínima en píxeles y el paso más fino que permite cada anchura. */
const ADAPTIVE: Record<AdaptiveGridWidth, { minPixels: number; finestBeats: number }> = {
  widest: { minPixels: 64, finestBeats: 1 },
  wide: { minPixels: 32, finestBeats: 1 },
  // = MIN_BEAT_GRID_PIXELS: el comportamiento de antes del menú.
  medium: { minPixels: 16, finestBeats: 1 },
  narrow: { minPixels: 12, finestBeats: 1 / 4 },
  narrowest: { minPixels: 6, finestBeats: 1 / 8 },
};

let current: GridSetting = DEFAULT_GRID_SETTING;

export function getGridSetting(): GridSetting {
  return current;
}

export function setGridSetting(setting: GridSetting): void {
  current = setting;
}

/**
 * El paso de la rejilla en tiempos (beats) de la canción, o `null` sin ajuste
 * (off). `beatsPerBar` y `beatUnit` son el compás (6/8 → 6 y 8); `beatPixels`
 * lo que mide un tiempo en pantalla.
 */
export function gridStepBeats(
  setting: GridSetting,
  beatsPerBar: number,
  beatUnit: number,
  beatPixels: number,
): number | null {
  if (setting.mode === "off") return null;
  const triplet = setting.triplet ? 2 / 3 : 1;
  if (setting.mode === "fixed") {
    return fixedStepBeats(setting.value, beatsPerBar, beatUnit) * triplet;
  }
  const { minPixels, finestBeats } = ADAPTIVE[setting.width];
  const candidates: number[] = [];
  for (let fraction = finestBeats; fraction < 1; fraction *= 2) candidates.push(fraction);
  candidates.push(1);
  // Compases enteros, de 1 en adelante (de 2 en 2, de 4 en 4…).
  for (let bars = 1; bars <= 1024; bars *= 2) {
    if (bars * beatsPerBar > 1) candidates.push(bars * beatsPerBar);
  }
  const pixels = Number.isFinite(beatPixels) && beatPixels > 0 ? beatPixels : minPixels;
  const step = candidates.find((beats) => beats * triplet * pixels >= minPixels) ?? candidates[candidates.length - 1];
  return step * triplet;
}

/** Una figura en tiempos: 1/4 en 4/4 es 1 tiempo; 1/8 en 6/8 también. */
function fixedStepBeats(value: FixedGridValue, beatsPerBar: number, beatUnit: number): number {
  switch (value) {
    case "8bars":
      return 8 * beatsPerBar;
    case "4bars":
      return 4 * beatsPerBar;
    case "2bars":
      return 2 * beatsPerBar;
    case "1bar":
      return beatsPerBar;
    default: {
      const denominator = Number(value.split("/")[1]);
      return beatUnit / denominator;
    }
  }
}

/** Etiqueta corta del ajuste («1/16», «Estrecha», «Off»…), para el botón. */
export function gridSettingKey(setting: GridSetting): string {
  const base = setting.mode === "adaptive" ? setting.width : setting.mode === "fixed" ? setting.value : "off";
  return setting.triplet ? `${base}T` : base;
}

const STORAGE_KEY = "lt-grid-setting";

export function readStoredGridSetting(): GridSetting {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_GRID_SETTING;
    const parsed = JSON.parse(raw) as Partial<GridSetting> & { width?: string; value?: string };
    const triplet = parsed.triplet === true;
    if (parsed.mode === "off") return { mode: "off", triplet };
    if (parsed.mode === "fixed" && FIXED_GRID_VALUES.includes(parsed.value as FixedGridValue)) {
      return { mode: "fixed", value: parsed.value as FixedGridValue, triplet };
    }
    if (parsed.mode === "adaptive" && ADAPTIVE_GRID_WIDTHS.includes(parsed.width as AdaptiveGridWidth)) {
      return { mode: "adaptive", width: parsed.width as AdaptiveGridWidth, triplet };
    }
  } catch {
    // sin almacenamiento: el de siempre
  }
  return DEFAULT_GRID_SETTING;
}

export function storeGridSetting(setting: GridSetting): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(setting));
  } catch {
    // sin almacenamiento: dura esta sesión
  }
}
