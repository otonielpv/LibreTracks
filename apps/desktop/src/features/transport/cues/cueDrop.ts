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

/** Pulsación larga que arma el arrastre con el dedo, y lo que se puede mover mientras. */
const TOUCH_HOLD_MS = 280;
const TOUCH_HOLD_SLOP_PX = 10;

export function startCuePointerDrag({ event, label, onDrop, onHover, onEnd }: CueDragStart) {
  // jsdom no lleva `button` en los eventos de puntero (undefined = principal).
  if (event.button != null && event.button !== 0) return;
  const origin = { x: event.clientX, y: event.clientY };
  // Con el dedo la lista tiene que poder hacer scroll: el arrastre solo empieza
  // tras una pulsación larga sin moverse; si el dedo se mueve antes, es scroll.
  const isTouch = event.pointerType === "touch";
  let armed = !isTouch;
  let holdTimer: number | null = null;
  let latest = { x: origin.x, y: origin.y };
  let ghost: HTMLDivElement | null = null;
  let frame: number | null = null;

  // Con el dedo el fantasma va encima: debajo lo taparía la mano.
  const ghostTransform = () =>
    isTouch ? `translate(${latest.x - 20}px, ${latest.y - 56}px)` : `translate(${latest.x + 14}px, ${latest.y + 14}px)`;

  const place = () => {
    frame = null;
    if (ghost) ghost.style.transform = ghostTransform();
    onHover?.(latest.x, latest.y);
  };

  const preventScroll = (touchEvent: TouchEvent) => {
    if (touchEvent.cancelable) touchEvent.preventDefault();
  };

  const move = (moveEvent: PointerEvent) => {
    latest = { x: moveEvent.clientX, y: moveEvent.clientY };
    if (!armed) {
      if (Math.hypot(latest.x - origin.x, latest.y - origin.y) > TOUCH_HOLD_SLOP_PX) finish(false, 0, 0);
      return;
    }
    if (!ghost) {
      if (!isTouch && Math.hypot(latest.x - origin.x, latest.y - origin.y) < DRAG_THRESHOLD_PX) return;
      ghost = document.createElement("div");
      ghost.className = "lt-cue-drag-ghost";
      ghost.setAttribute("aria-hidden", "true");
      ghost.textContent = label;
      ghost.style.transform = ghostTransform();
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
    if (holdTimer !== null) window.clearTimeout(holdTimer);
    window.removeEventListener("touchmove", preventScroll);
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
  if (isTouch) {
    holdTimer = window.setTimeout(() => {
      holdTimer = null;
      armed = true;
      window.addEventListener("touchmove", preventScroll, { passive: false });
      navigator.vibrate?.(15);
      move({ clientX: latest.x, clientY: latest.y } as PointerEvent);
    }, TOUCH_HOLD_MS);
  }
}
