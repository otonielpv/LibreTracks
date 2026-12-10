import type { PointerEvent as ReactPointerEvent } from "react";

import { DRAG_THRESHOLD_PX } from "../constants";

/**
 * Arrastre con puntero desde la biblioteca de cues al timeline.
 *
 * Mismo criterio que `useDragListeners`: durante el movimiento NO hay
 * `setState`; el fantasma es un nodo del DOM que se coloca con `transform` en
 * un `requestAnimationFrame`. Solo al soltar se llama a `onDrop`.
 */
export type CueDragStart = {
  event: ReactPointerEvent<HTMLElement>;
  label: string;
  onDrop: (clientX: number, clientY: number) => void;
  /** Mientras se arrastra, una vez por cuadro (sin setState): pinta el destino. */
  onHover?: (clientX: number, clientY: number) => void;
  /** Al terminar o cancelar: quita lo que pintó `onHover`. */
  onEnd?: () => void;
};

export function startCuePointerDrag({ event, label, onDrop, onHover, onEnd }: CueDragStart) {
  // jsdom no lleva `button` en los eventos de puntero (undefined = principal).
  if (event.button != null && event.button !== 0) return;
  const origin = { x: event.clientX, y: event.clientY };
  let latest = { x: origin.x, y: origin.y };
  let ghost: HTMLDivElement | null = null;
  let frame: number | null = null;

  const place = () => {
    frame = null;
    if (ghost) ghost.style.transform = `translate(${latest.x + 14}px, ${latest.y + 14}px)`;
    onHover?.(latest.x, latest.y);
  };

  const move = (moveEvent: PointerEvent) => {
    latest = { x: moveEvent.clientX, y: moveEvent.clientY };
    if (!ghost) {
      if (Math.hypot(latest.x - origin.x, latest.y - origin.y) < DRAG_THRESHOLD_PX) return;
      ghost = document.createElement("div");
      ghost.className = "lt-cue-drag-ghost";
      ghost.setAttribute("aria-hidden", "true");
      ghost.textContent = label;
      ghost.style.transform = `translate(${latest.x + 14}px, ${latest.y + 14}px)`;
      document.body.appendChild(ghost);
      document.body.classList.add("lt-cue-dragging");
    }
    if (frame === null) frame = window.requestAnimationFrame(place);
  };

  const finish = (commit: boolean, x: number, y: number) => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    window.removeEventListener("keydown", key);
    window.removeEventListener("blur", cancel);
    if (frame !== null) window.cancelAnimationFrame(frame);
    const dragged = ghost !== null;
    ghost?.remove();
    ghost = null;
    document.body.classList.remove("lt-cue-dragging");
    onEnd?.();
    if (commit && dragged) onDrop(x, y);
  };
  const up = (upEvent: PointerEvent) => finish(true, upEvent.clientX, upEvent.clientY);
  const cancel = () => finish(false, 0, 0);
  const key = (keyEvent: KeyboardEvent) => {
    if (keyEvent.key === "Escape") finish(false, 0, 0);
  };

  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", cancel);
  window.addEventListener("keydown", key);
  window.addEventListener("blur", cancel);
}
