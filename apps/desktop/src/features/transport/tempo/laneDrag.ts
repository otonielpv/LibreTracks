/**
 * Cuánto se mueve el valor de un punto (tempo o tono) por cada píxel que baja
 * o sube el puntero. El carril mide ~70 px y abarca todo el rango, así que a
 * 1:1 cualquier temblor del dedo eran decenas de BPM: con el ratón va a la
 * mitad, con el dedo a menos de un tercio, y con Mayúsculas (afinar) a una
 * décima. Para un valor exacto, el menú del punto lo deja escribir.
 */
export function laneDragScale(pointerType: string | undefined, fine: boolean): number {
  if (fine) return 0.1;
  return pointerType === "touch" || pointerType === "pen" ? 0.3 : 0.5;
}

/** Alto que ocupa la etiqueta del arrastre encima del punto (24 px de
 * desplazamiento y su caja). Más cerca del borde de arriba, el carril (que
 * recorta) la tapaba bajo la regla: entonces va debajo del punto. */
export const DRAG_LABEL_ROOM_PX = 28;

export function dragGhostClass(y: number, extra = ""): string {
  return `lt-tempo-drag-ghost${extra ? ` ${extra}` : ""}${y < DRAG_LABEL_ROOM_PX ? " is-label-below" : ""}`;
}
