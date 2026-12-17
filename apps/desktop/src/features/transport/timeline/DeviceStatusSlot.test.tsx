// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DEVICE_STATUS_RESERVE_VAR, DeviceStatusSlot } from "./DeviceStatusSlot";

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
      () => ({ width }) as DOMRect,
    );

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
});
