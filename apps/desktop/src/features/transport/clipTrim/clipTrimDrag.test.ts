import { describe, expect, it, vi } from "vitest";
import type { ClipSummary, SongRegionSummary } from "@libretracks/shared/models";

import {
  clipWithTrimPreview,
  consumeClipTrimRepaint,
  createClipTrimDrag,
  hitClipTrimEdge,
  TRIM_TOP_BAND_PX,
} from "./clipTrimDrag";

vi.mock("../desktopApi", () => ({ updateClipWindow: vi.fn() }));

const PPS = 10; // 10 px por segundo, cámara en 0

const clip = {
  id: "c",
  trackId: "t",
  timelineStartSeconds: 10,
  sourceStartSeconds: 0,
  durationSeconds: 20,
  sourceDurationSeconds: 60,
  sourceWindowDurationSeconds: 20,
} as unknown as ClipSummary;

const region = { id: "r", name: "R", startSeconds: 0, endSeconds: 100 } as SongRegionSummary;

function lane(): HTMLElement {
  const element = document.createElement("div");
  Object.defineProperty(element, "offsetWidth", { value: 1000 });
  Object.defineProperty(element, "offsetHeight", { value: 80 });
  element.getBoundingClientRect = () =>
    ({ left: 0, top: 0, width: 1000, height: 80, right: 1000, bottom: 80, x: 0, y: 0 }) as DOMRect;
  return element;
}

function setup() {
  const listeners = new Map<string, EventListener>();
  const target = {
    addEventListener: (type: string, listener: EventListener) => listeners.set(type, listener),
    removeEventListener: (type: string) => listeners.delete(type),
  };
  const updateWindow = vi.fn(async () => ({}) as never);
  const applyPlaybackSnapshot = vi.fn();
  const drag = createClipTrimDrag({
    getCameraX: () => 0,
    getPixelsPerSecond: () => PPS,
    getRegions: () => [region],
    snapSeconds: (seconds) => seconds,
    runAction: async (action) => action(),
    applyPlaybackSnapshot,
    updateWindow,
    target,
  });
  const fire = (type: string, clientX: number) =>
    listeners.get(type)?.({ clientX, clientY: 50, shiftKey: false } as unknown as Event);
  return { drag, fire, updateWindow, listeners };
}

describe("recortar un clip por sus bordes", () => {
  it("los bordes se cogen por debajo de la franja de los fundidos", () => {
    expect(hitClipTrimEdge([clip], 102, 50, 0, PPS)).toEqual({ clip, edge: "start" });
    expect(hitClipTrimEdge([clip], 298, 50, 0, PPS)).toEqual({ clip, edge: "end" });
    // En medio del clip se mueve, no se recorta.
    expect(hitClipTrimEdge([clip], 200, 50, 0, PPS)).toBeNull();
    // Arriba están los tiradores de fundido.
    expect(hitClipTrimEdge([clip], 100, TRIM_TOP_BAND_PX - 1, 0, PPS)).toBeNull();
  });

  it("arrastrar el borde izquierdo quita el principio sin mover lo que suena", async () => {
    const { drag, fire, updateWindow } = setup();
    const began = drag.tryBegin({ clientX: 100, clientY: 50, preventDefault: () => undefined }, lane(), [clip]);
    expect(began).toBe(true);
    fire("pointermove", 140); // +4 s
    expect(consumeClipTrimRepaint()).toBe(true);
    const preview = clipWithTrimPreview(clip);
    expect(preview.timelineStartSeconds).toBe(14);
    expect(preview.sourceStartSeconds).toBe(4);
    expect(preview.durationSeconds).toBe(16);
    fire("pointerup", 140);
    await Promise.resolve();
    expect(updateWindow).toHaveBeenCalledWith("c", 14, 4, 16);
  });

  it("arrastrar el borde derecho acorta el final y no pasa del archivo", async () => {
    const { drag, fire, updateWindow } = setup();
    drag.tryBegin({ clientX: 300, clientY: 50, preventDefault: () => undefined }, lane(), [clip]);
    fire("pointermove", 250); // -5 s
    fire("pointerup", 250);
    await Promise.resolve();
    expect(updateWindow).toHaveBeenLastCalledWith("c", 10, 0, 15);

    drag.tryBegin({ clientX: 300, clientY: 50, preventDefault: () => undefined }, lane(), [clip]);
    fire("pointermove", 2000); // mucho más allá: el archivo solo da 60 s
    fire("pointerup", 2000);
    await Promise.resolve();
    expect(updateWindow).toHaveBeenLastCalledWith("c", 10, 0, 60);
  });

  it("un clic sin mover o cancelar no cambia nada", () => {
    const { drag, fire, updateWindow } = setup();
    drag.tryBegin({ clientX: 100, clientY: 50, preventDefault: () => undefined }, lane(), [clip]);
    fire("pointerup", 100);
    drag.tryBegin({ clientX: 100, clientY: 50, preventDefault: () => undefined }, lane(), [clip]);
    fire("pointermove", 150);
    fire("pointercancel", 150);
    expect(updateWindow).not.toHaveBeenCalled();
    expect(clipWithTrimPreview(clip)).toBe(clip);
  });
});
