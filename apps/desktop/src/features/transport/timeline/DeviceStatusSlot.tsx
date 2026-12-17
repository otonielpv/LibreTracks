import { useLayoutEffect, useRef } from "react";
import type { ReactNode } from "react";

/** CSS variable with the width the status badges take, gap included; `0px`
 * when none is showing. */
export const DEVICE_STATUS_RESERVE_VAR = "--lt-device-status-reserve";

/** Gap kept between the badges and whatever a view moves out of their way. */
const RESERVE_GAP_PX = 8;

export function deviceStatusReserve(width: number): string {
  return width > 0 ? `${Math.ceil(width) + RESERVE_GAP_PX}px` : "0px";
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
        deviceStatusReserve(slot.getBoundingClientRect().width),
      );
    };
    publish();
    if (typeof ResizeObserver === "undefined") {
      return () => root.style.removeProperty(DEVICE_STATUS_RESERVE_VAR);
    }
    const observer = new ResizeObserver(publish);
    observer.observe(slot);
    return () => {
      observer.disconnect();
      root.style.removeProperty(DEVICE_STATUS_RESERVE_VAR);
    };
  }, []);

  return (
    <div className="lt-device-status-slot" ref={slotRef}>
      {children}
    </div>
  );
}
