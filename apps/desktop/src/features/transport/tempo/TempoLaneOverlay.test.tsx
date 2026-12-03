import { fireEvent, render } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { TempoLaneOverlay, type TempoLaneActions } from "./TempoLaneOverlay";
import { bpmToLaneY, tempoEnvelopePoints, tempoEnvelopeRange } from "./tempoEnvelope";
import { useTimelineUIStore } from "../uiStore";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

// jsdom no trae PointerEvent: uno mínimo sobre MouseEvent, con su pointerId.
beforeAll(() => {
  if (typeof window.PointerEvent === "function") return;
  class TestPointerEvent extends MouseEvent {
    pointerId: number;
    pointerType: string;
    constructor(type: string, init: PointerEventInit = {}) {
      super(type, init);
      this.pointerId = init.pointerId ?? 1;
      this.pointerType = init.pointerType ?? "mouse";
    }
  }
  Object.defineProperty(window, "PointerEvent", { configurable: true, value: TestPointerEvent });
});

const LANE_HEIGHT = 80;
const PPS = 10; // 10 px por segundo, cámara en 0

const song = {
  id: "s",
  title: "S",
  bpm: 120,
  timeSignature: "4/4",
  durationSeconds: 100,
  regions: [{ id: "a", name: "A", startSeconds: 0, endSeconds: 60 }],
  tempoMarkers: [{ id: "speed", startSeconds: 30, bpm: 120, sourceBpm: 120 }],
  timeSignatureMarkers: [],
  tracks: [],
  clips: [],
  sectionMarkers: [],
} as unknown as SongView;

const range = tempoEnvelopeRange(tempoEnvelopePoints(song));

function actions() {
  return {
    setPointBpm: vi.fn(),
    movePoint: vi.fn(),
    insertPoint: vi.fn(),
    openPointMenu: vi.fn(),
    openLaneMenu: vi.fn(),
  };
}

function mount(laneActions: ReturnType<typeof actions>) {
  const onEmptyMouseDown = vi.fn();
  const view = render(
    <div style={{ position: "relative", width: 1000, height: LANE_HEIGHT }}>
      <TempoLaneOverlay
        song={song}
        laneHeight={LANE_HEIGHT}
        getCameraX={() => 0}
        getPixelsPerSecond={() => PPS}
        actions={laneActions as unknown as TempoLaneActions}
        onEmptyMouseDown={onEmptyMouseDown}
      />
    </div>,
  );
  const overlay = view.container.querySelector(".lt-tempo-lane-overlay") as HTMLElement;
  // jsdom no mide: el carril ocupa 1000×80 desde (0, 0).
  overlay.getBoundingClientRect = () =>
    ({ left: 0, top: 0, width: 1000, height: LANE_HEIGHT, right: 1000, bottom: LANE_HEIGHT, x: 0, y: 0 }) as DOMRect;
  return { overlay, onEmptyMouseDown, unmount: view.unmount };
}

const pointY = bpmToLaneY(120, LANE_HEIGHT, range);


describe("el carril de tempo", () => {
  it("arrastrar un punto hacia abajo baja su tempo al soltar", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 20 });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 20 });
    expect(laneActions.setPointBpm).toHaveBeenCalledTimes(1);
    const [point, bpm] = laneActions.setPointBpm.mock.calls[0];
    expect(point.key).toBe("speed");
    expect(bpm).toBeLessThan(120);
    expect(laneActions.movePoint).not.toHaveBeenCalled();
  });

  it("arrastrarlo a un lado lo mueve dentro de su canción", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 400, clientY: pointY });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 400, clientY: pointY });
    expect(laneActions.movePoint).toHaveBeenCalledTimes(1);
    const [point, seconds, bpm] = laneActions.movePoint.mock.calls[0];
    expect(point.key).toBe("speed");
    expect(seconds).toBeCloseTo(40);
    expect(bpm).toBeNull();
  });

  it("el tempo de la altura sale a BPM entero salvo con Mayúsculas", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 17 });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 17 });
    const bpm = laneActions.setPointBpm.mock.calls[0][1] as number;
    expect(Number.isInteger(bpm)).toBe(true);
    // Doble clic a una altura cualquiera: entero; con Mayúsculas, centésimas.
    fireEvent.doubleClick(overlay, { clientX: 150, clientY: pointY - 3 });
    expect(Number.isInteger(laneActions.insertPoint.mock.calls[0][1])).toBe(true);
    fireEvent.doubleClick(overlay, { clientX: 150, clientY: pointY - 3, shiftKey: true });
    const fine = laneActions.insertPoint.mock.calls[1][1] as number;
    expect(Math.round(fine * 100) / 100).toBe(fine);
  });

  it("con el dedo el arrastre va más despacio que con el ratón", () => {
    const moved = (pointerType: string) => {
      const laneActions = actions();
      const { overlay, unmount } = mount(laneActions);
      fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, pointerType, clientX: 300, clientY: pointY });
      fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 30 });
      fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 30 });
      unmount();
      return 120 - (laneActions.setPointBpm.mock.calls[0][1] as number);
    };
    const mouse = moved("mouse");
    const touch = moved("touch");
    expect(touch).toBeGreaterThan(0);
    expect(touch).toBeLessThan(mouse);
  });

  it("con el dedo, tocar un punto sin moverlo abre su menú", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, pointerType: "touch", clientX: 300, clientY: pointY });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 300, clientY: pointY });
    expect(laneActions.openPointMenu).toHaveBeenCalledTimes(1);
    expect(laneActions.openPointMenu.mock.calls[0][1].key).toBe("speed");
    expect(laneActions.setPointBpm).not.toHaveBeenCalled();
  });

  it("arrastrado hasta arriba, la etiqueta pasa debajo del punto para no quedar bajo la regla", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    const ghost = () => overlay.querySelector(".lt-tempo-drag-ghost");
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 300, clientY: pointY + 10 });
    expect(ghost()?.classList.contains("is-label-below")).toBe(false);
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 300, clientY: pointY - 400 });
    expect(ghost()?.classList.contains("is-label-below")).toBe(true);
  });

  it("un clic sin mover no cambia nada", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 300, clientY: pointY });
    expect(laneActions.setPointBpm).not.toHaveBeenCalled();
    expect(laneActions.movePoint).not.toHaveBeenCalled();
  });

  it("doble clic en la curva añade un punto en la rejilla, con el tempo de esa altura", () => {
    useTimelineUIStore.getState().setSnapEnabled(true);
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    // A 10 px/s solo se ve el compás (2 s a 120 BPM): 15 s cae en 16.
    fireEvent.doubleClick(overlay, { clientX: 150, clientY: pointY });
    expect(laneActions.insertPoint).toHaveBeenCalledTimes(1);
    const [seconds, bpm] = laneActions.insertPoint.mock.calls[0];
    expect(seconds).toBeCloseTo(16);
    expect(bpm).toBeCloseTo(120, 0);
    // Con Mayúsculas, donde se hace el doble clic.
    fireEvent.doubleClick(overlay, { clientX: 150, clientY: pointY, shiftKey: true });
    expect(laneActions.insertPoint.mock.calls[1][0]).toBeCloseTo(15);
    // Fuera de las canciones no hay curva.
    fireEvent.doubleClick(overlay, { clientX: 800, clientY: pointY });
    expect(laneActions.insertPoint).toHaveBeenCalledTimes(2);
  });

  it("al moverlo a un lado se ajusta a la rejilla salvo con Mayúsculas", () => {
    useTimelineUIStore.getState().setSnapEnabled(true);
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 1, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 1, clientX: 413, clientY: pointY });
    fireEvent.pointerUp(overlay, { pointerId: 1, clientX: 413, clientY: pointY });
    expect(laneActions.movePoint.mock.calls[0][1]).toBeCloseTo(42);
    fireEvent.pointerDown(overlay, { button: 0, pointerId: 2, clientX: 300, clientY: pointY });
    fireEvent.pointerMove(overlay, { pointerId: 2, clientX: 413, clientY: pointY, shiftKey: true });
    fireEvent.pointerUp(overlay, { pointerId: 2, clientX: 413, clientY: pointY, shiftKey: true });
    expect(laneActions.movePoint.mock.calls[1][1]).toBeCloseTo(41.3);
  });

  it("el clic derecho abre el menú del punto o el del carril", () => {
    const laneActions = actions();
    const { overlay } = mount(laneActions);
    fireEvent.contextMenu(overlay, { clientX: 301, clientY: pointY });
    expect(laneActions.openPointMenu).toHaveBeenCalledTimes(1);
    fireEvent.contextMenu(overlay, { clientX: 500, clientY: 5 });
    expect(laneActions.openLaneMenu).toHaveBeenCalledTimes(1);
    expect(laneActions.openLaneMenu.mock.calls[0][1]).toBeCloseTo(50);
  });

  it("un clic en vacío mueve el cabezal como cualquier carril", () => {
    const laneActions = actions();
    const { overlay, onEmptyMouseDown } = mount(laneActions);
    fireEvent.mouseDown(overlay, { button: 0, clientX: 500, clientY: 5 });
    expect(onEmptyMouseDown).toHaveBeenCalledTimes(1);
  });
});
