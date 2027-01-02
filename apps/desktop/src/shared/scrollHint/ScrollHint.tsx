import { useEffect, useRef, type PointerEvent, type SyntheticEvent } from "react";

import { isMobileApp } from "@libretracks/shared/desktopApi";

import { useThemeId } from "../theme";
import { opaqueBackground, readScrollEnds, scrollAxis } from "./scrollHintGeometry";
import "./scrollHint.css";

/** Share of the visible part that one tap on an arrow moves. */
const TAP_STEP = 0.75;
/** Finger travel from which a press on an arrow is a swipe, not a tap. */
const SWIPE_THRESHOLD_PX = 5;

const stop = (event: SyntheticEvent) => event.stopPropagation();

/**
 * "There is more this way" for a bar or menu that scrolls: a fade and an arrow
 * over the edge with hidden content, gone once that end is reached. On touch
 * screens the scrollbars are hidden to save room, and a bar cut exactly
 * between two buttons looked complete.
 *
 * Render it RIGHT AFTER the scrolling element: it decorates its previous
 * sibling. It is out of the flow, so it takes no space and changes no layout.
 * Everything is written to the DOM directly: no render while scrolling.
 */
export function ScrollHint() {
  return isMobileApp ? <ScrollHintOverlay /> : null;
}

function ScrollHintOverlay() {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const pressRef = useRef<{ x: number; y: number; left: number; top: number; swiped: boolean } | null>(null);

  // The fade takes the colour of what is behind it: a new theme, a new one.
  const themeId = useThemeId();

  useEffect(() => {
    const host = hostRef.current;
    const target = host?.previousElementSibling;
    if (!host || !(target instanceof HTMLElement) || typeof ResizeObserver === "undefined") return;
    return attachScrollHint(host, target);
  }, [themeId]);

  const target = () => hostRef.current?.previousElementSibling as HTMLElement | null;

  const onPointerDown = (event: PointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    // No compatibility mouse events either: the popovers close on a mousedown
    // outside them, and this arrow is their sibling, not their child.
    event.preventDefault();
    const el = target();
    if (!el) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    pressRef.current = { x: event.clientX, y: event.clientY, left: el.scrollLeft, top: el.scrollTop, swiped: false };
  };
  // A swipe that starts on the arrow scrolls the bar as anywhere else on it.
  const onPointerMove = (event: PointerEvent) => {
    const press = pressRef.current;
    const el = target();
    if (!press || !el) return;
    const dx = event.clientX - press.x;
    const dy = event.clientY - press.y;
    if (!press.swiped && Math.hypot(dx, dy) < SWIPE_THRESHOLD_PX) return;
    press.swiped = true;
    if (hostRef.current?.dataset.axis === "x") el.scrollLeft = press.left - dx;
    else el.scrollTop = press.top - dy;
  };
  const scrollBy = (direction: 1 | -1) => {
    const swiped = pressRef.current?.swiped;
    pressRef.current = null;
    const el = target();
    if (swiped || !el) return;
    if (hostRef.current?.dataset.axis === "x") {
      el.scrollBy({ left: direction * el.clientWidth * TAP_STEP, behavior: "smooth" });
    } else {
      el.scrollBy({ top: direction * el.clientHeight * TAP_STEP, behavior: "smooth" });
    }
  };

  const arrow = (side: "start" | "end") => (
    <div className={`lt-scroll-hint-edge is-${side}`}>
      <button
        type="button"
        tabIndex={-1}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerCancel={() => { pressRef.current = null; }}
        onMouseDown={stop}
        onTouchStart={stop}
        onClick={(event) => {
          event.stopPropagation();
          scrollBy(side === "end" ? 1 : -1);
        }}
      >
        <span className="material-symbols-outlined">chevron_right</span>
      </button>
    </div>
  );

  // Hidden from screen readers: they reach the buttons past the edge anyway.
  return (
    <div ref={hostRef} className="lt-scroll-hint" aria-hidden="true">
      {arrow("start")}
      {arrow("end")}
    </div>
  );
}

/** Keeps `host` over `target` and its edges up to date; returns the cleanup. */
function attachScrollHint(host: HTMLElement, target: HTMLElement): () => void {
  let frame = 0;

  const updateEnds = () => {
    const axis = host.dataset.axis;
    const ends = axis === "x" || axis === "y" ? readScrollEnds(target, axis) : { start: false, end: false };
    host.classList.toggle("has-start", ends.start);
    host.classList.toggle("has-end", ends.end);
  };

  const measure = () => {
    frame = 0;
    const style = getComputedStyle(target);
    const axis = scrollAxis(target, style);
    host.dataset.axis = axis ?? "";
    if (axis) {
      const fixed = style.position === "fixed";
      host.style.position = fixed ? "fixed" : "absolute";
      // Not fixed: left/top stay `auto`, so the overlay starts from its place
      // in the flow and follows whatever moves the bar.
      host.style.left = fixed ? "0" : "";
      host.style.top = fixed ? "0" : "";
      host.style.zIndex = style.zIndex === "auto" ? "1" : style.zIndex;
      host.style.transform = "none";
      host.style.width = "100px";
      // The interface zoom scales the rects but not the lengths written here.
      const scale = host.getBoundingClientRect().width / 100 || 1;
      const box = target.getBoundingClientRect();
      host.style.width = `${box.width / scale}px`;
      host.style.height = `${box.height / scale}px`;
      const from = host.getBoundingClientRect();
      host.style.transform = `translate(${(box.left - from.left) / scale}px, ${(box.top - from.top) / scale}px)`;
      const [r, g, b] = opaqueBackground(target);
      host.style.setProperty("--lt-scroll-hint-bg", `rgb(${r}, ${g}, ${b})`);
      host.style.setProperty("--lt-scroll-hint-clear", `rgba(${r}, ${g}, ${b}, 0)`);
    }
    updateEnds();
  };
  const schedule = () => {
    if (!frame) frame = requestAnimationFrame(measure);
  };

  const resize = new ResizeObserver(schedule);
  const observeSizes = () => {
    resize.disconnect();
    resize.observe(target);
    for (const child of target.children) resize.observe(child);
    for (const sibling of target.parentElement?.children ?? []) {
      if (sibling !== host && sibling !== target) resize.observe(sibling);
    }
  };
  const mutation = new MutationObserver((records) => {
    if (records.some((record) => record.type === "childList")) observeSizes();
    schedule();
  });
  mutation.observe(target, { childList: true, attributes: true, attributeFilter: ["class", "style"] });
  target.addEventListener("scroll", updateEnds, { passive: true });
  observeSizes();
  schedule();

  return () => {
    cancelAnimationFrame(frame);
    resize.disconnect();
    mutation.disconnect();
    target.removeEventListener("scroll", updateEnds);
  };
}
