// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  DEVICE_STATUS_RESERVE_VAR,
  DeviceStatusSlot,
  deviceStatusReserve,
} from "./DeviceStatusSlot";

/**
 * LIB-13: the status badges float over the top-right corner of Live and
 * Setlist, and the projection pill hid the "Letra" button. The slot publishes
 * the room it takes so those views move their buttons out from under it.
 */
let observed: (() => void) | null = null;
class FakeResizeObserver {
  constructor(callback: () => void) {
    observed = callback;
  }
  observe() {}
  disconnect() {
    observed = null;
  }
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const reserve = () => document.documentElement.style.getPropertyValue(DEVICE_STATUS_RESERVE_VAR);

describe("DeviceStatusSlot", () => {
  it("publica su ancho mientras haya insignias y nada cuando no", () => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    let width = 0;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      () => ({ width, left: 1024 - width }) as DOMRect,
    );
    vi.spyOn(document.documentElement, "clientWidth", "get").mockReturnValue(1024);

    const { unmount } = render(<DeviceStatusSlot>{null}</DeviceStatusSlot>);
    expect(reserve()).toBe("0px");

    width = 120.4;
    observed?.();
    expect(reserve()).toBe("129px");

    width = 0;
    observed?.();
    expect(reserve()).toBe("0px");

    unmount();
    expect(reserve()).toBe("");
  });

  it("en el iPhone reserva hasta el borde de la pantalla, en píxeles CSS (LIB-13)", () => {
    // Pill 150 px wide ending 77 px before the right edge, zoom 1: the button
    // must clear 227 px, not 150.
    expect(deviceStatusReserve({ left: 1103, width: 150 }, 150, 1330)).toBe("235px");
    // Same pill under a 0.75 interface zoom (rects in viewport pixels): back
    // to the header's CSS pixels.
    expect(deviceStatusReserve({ left: 1103, width: 112.5 }, 150, 1330)).toBe("311px");
    expect(deviceStatusReserve({ left: 0, width: 0 }, 0, 1330)).toBe("0px");
  });
});
