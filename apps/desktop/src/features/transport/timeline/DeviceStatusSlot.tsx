import { useLayoutEffect, useRef } from "react";
import type { ReactNode } from "react";

/** CSS variable with the room the status badges take at the right of the
 * screen, gap included, in CSS pixels; `0px` when none is showing. */
export const DEVICE_STATUS_RESERVE_VAR = "--lt-device-status-reserve";

/** Gap kept between the badges and whatever a view moves out of their way. */
const RESERVE_GAP_PX = 8;

/**
 * From the badges' left edge to the right edge of the screen, in CSS pixels.
 *
 * Not just their width: on the phone the slot does not reach the screen's
 * right edge (the top bar ends before it), so reserving only the width left
 * the "Letra" button under the pill on an iPhone 13. And not raw rect pixels:
 * with the interface zoom a rect is in viewport pixels while the margin that
 * uses this is in the zoomed CSS pixels, so it is divided by the slot's own
 * rect-to-layout scale, whatever the engine reports.
 *
 * @param rect the slot's `getBoundingClientRect()`
 * @param layoutWidth the slot's `offsetWidth` (CSS pixels)
 * @param viewportWidth the screen's width in viewport pixels
 */
export function deviceStatusReserve(
  rect: { left: number; width: number },
  layoutWidth: number,
  viewportWidth: number,
): string {
  if (!(rect.width > 0)) return "0px";
  const scale = layoutWidth > 0 ? rect.width / layoutWidth : 1;
  const room = Math.max(rect.width, viewportWidth - rect.left) / (scale > 0 ? scale : 1);
  return `${Math.ceil(room) + RESERVE_GAP_PX}px`;
}

/**
 * The top bar's status badges (audio device, MIDI, network, backup, lyrics
 * projection, video output). The slot floats under the top bar's right edge,
 * over whatever the view puts there, and the badges in it take clicks.
 *
 * LIB-13: in Live that is the header's "Letra" button, and in Setlist the
 * song toolbar: with projection on its pill covered the button, so lyrics
 * closed there could not be opened again. The slot publishes its width as
 * {@link DEVICE_STATUS_RESERVE_VAR} so those views make room for it instead of
 * hiding under it; empty, it reserves nothing.
 */
export function DeviceStatusSlot({ children }: { children: ReactNode }) {
  const slotRef = useRef<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    const slot = slotRef.current;
    const root = document.documentElement;
    if (!slot) return;
    const publish = () => {
      root.style.setProperty(
        DEVICE_STATUS_RESERVE_VAR,
        deviceStatusReserve(slot.getBoundingClientRect(), slot.offsetWidth, root.clientWidth),
      );
    };
    publish();
    // Turning the phone or changing the zoom moves the slot without resizing
    // it, so the window is watched too.
    window.addEventListener("resize", publish);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(publish);
    observer?.observe(slot);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", publish);
      root.style.removeProperty(DEVICE_STATUS_RESERVE_VAR);
    };
  }, []);

  return (
    <div className="lt-device-status-slot" ref={slotRef}>
      {children}
    </div>
  );
}
