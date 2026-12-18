import type { CrossfadeShapeValue } from "./crossfadeCurve";

/**
 * Forma de crossfade «en vuelo» mientras se arrastra el tirador, por id de la
 * canción entrante. Vive fuera de React: el arrastre solo escribe aquí y el
 * renderer del canvas (que ya pinta por rAF) la lee, así que los clips siguen
 * al puntero sin un solo render. Se quita cuando la forma guardada la alcanza
 * (o el guardado falla). `crossfadeWindows` la aplica; es la única lectora.
 */
const overrides = new Map<string, CrossfadeShapeValue>();
let version = 0;

export function setCrossfadeShapePreview(incomingId: string, shape: CrossfadeShapeValue | null): void {
  if (shape === null) {
    if (!overrides.delete(incomingId)) return;
  } else {
    overrides.set(incomingId, shape);
  }
  version += 1;
}

export function crossfadeShapePreview(incomingId: string): CrossfadeShapeValue | undefined {
  return overrides.get(incomingId);
}

/** Cambia cada vez que se escribe o quita una vista previa: el renderer lo compara para repintar. */
export function crossfadeShapePreviewVersion(): number {
  return version;
}
