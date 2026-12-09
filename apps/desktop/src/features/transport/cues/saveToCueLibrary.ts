import { useCueLibraryStore } from "./cueLibraryStore";

/** Lo que el timeline entiende por un elemento seleccionado. */
type TimelineItemRef = { kind: string; id: string };

/**
 * «Guardar en la biblioteca de cues» desde el menú de un clip MIDI o de un cue:
 * uno suelto se guarda como elemento; varios, como pack con sus reglas.
 */
export function saveItemsToCueLibrary(items: TimelineItemRef[]) {
  const handlers = useCueLibraryStore.getState().handlers;
  if (!handlers) return;
  void handlers.saveSelection({
    clipIds: items.filter((item) => item.kind === "midi").map((item) => item.id),
    cueIds: items.filter((item) => item.kind === "cue").map((item) => item.id),
  });
}
