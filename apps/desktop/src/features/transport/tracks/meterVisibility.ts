/**
 * Visibilidad de los medidores, con UN IntersectionObserver para todos.
 *
 * Un medidor fuera de pantalla no tiene por qué animarse: en la Tab A7
 * (2026-12-05) una sesión de 41 pistas tenía 82 canales montados (el overscan
 * de filas monta casi todas) y solo 14 a la vista, y repintarlos todos cada
 * frame era la mayor parte del coste del frame. `TrackMeter` deja de pintar
 * mientras está oculto y, al volver, se recoloca en el nivel actual.
 *
 * Donde no hay IntersectionObserver (jsdom) todo cuenta como visible.
 */

type VisibilityListener = (visible: boolean) => void;

let observer: IntersectionObserver | null = null;
const listeners = new Map<Element, VisibilityListener>();

export function observeMeterVisibility(
  element: Element,
  listener: VisibilityListener,
): () => void {
  if (typeof IntersectionObserver === "undefined") {
    return () => {};
  }
  if (observer === null) {
    observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        listeners.get(entry.target)?.(entry.isIntersecting);
      }
    });
  }
  listeners.set(element, listener);
  observer.observe(element);
  return () => {
    listeners.delete(element);
    observer?.unobserve(element);
    if (listeners.size === 0) {
      observer?.disconnect();
      observer = null;
    }
  };
}
