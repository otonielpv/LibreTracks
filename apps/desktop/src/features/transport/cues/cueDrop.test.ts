import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { startCuePointerDrag } from "./cueDrop";

function touchStart(onDrop: () => void) {
  startCuePointerDrag({
    event: { button: 0, clientX: 10, clientY: 10, pointerType: "touch" } as never,
    label: "Cue",
    onDrop,
  });
}

function moveTo(x: number, y: number) {
  const event = new Event("pointermove") as Event & { clientX: number; clientY: number };
  event.clientX = x;
  event.clientY = y;
  window.dispatchEvent(event);
}

describe("cue drag with a finger", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    window.dispatchEvent(new Event("pointercancel"));
    vi.useRealTimers();
  });

  it("moving before the long press is a scroll, not a drag", () => {
    const onDrop = vi.fn();
    touchStart(onDrop);
    moveTo(10, 60);
    vi.advanceTimersByTime(400);
    moveTo(10, 90);
    vi.advanceTimersByTime(50);
    expect(document.querySelector(".lt-cue-drag-ghost")).toBeNull();
    expect(onDrop).not.toHaveBeenCalled();
  });

  it("a long press arms the drag and shows the ghost", () => {
    touchStart(vi.fn());
    vi.advanceTimersByTime(300);
    expect(document.querySelector(".lt-cue-drag-ghost")).not.toBeNull();
    window.dispatchEvent(new Event("pointercancel"));
    expect(document.querySelector(".lt-cue-drag-ghost")).toBeNull();
  });
});
