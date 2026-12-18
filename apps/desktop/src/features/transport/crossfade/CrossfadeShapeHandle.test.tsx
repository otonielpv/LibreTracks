import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

const renders = vi.hoisted(() => ({ count: 0 }));
vi.mock("react-i18next", () => ({
  useTranslation: () => {
    renders.count += 1;
    return { t: (key: string) => key.split(".").pop() };
  },
}));
const api = vi.hoisted(() => ({
  setSongCrossfadeShape: vi.fn(async () => ({ projectRevision: 2 })),
}));
vi.mock("../desktopApi", () => api);

import { CrossfadeShapeHandles, crossingAfterDrag } from "./CrossfadeShapeHandle";

const region = (id: string, start: number, end: number, extra: Partial<SongRegionSummary> = {}) =>
  ({ id, name: id, startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

// Ventana de 10 s a 10 px/s = 100 px de ancho.
const regions = (extra: Partial<SongRegionSummary> = {}) => [
  region("a", 0, 40, { flowsIntoNext: true }),
  region("b", 30, 80, { crossfadeSeconds: 10, ...extra }),
];

function mount(list = regions()) {
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 100 });
  const view = render(<CrossfadeShapeHandles regions={list} pixelsPerSecond={10} top={0} height={22} />);
  const handle = view.getByRole("slider") as HTMLElement;
  handle.setPointerCapture = () => {};
  const win = handle.parentElement as HTMLElement;
  win.getBoundingClientRect = () => ({ width: 100, height: 22, left: 0, top: 0, right: 100, bottom: 22, x: 0, y: 0, toJSON() {} });
  return { handle, win };
}

const pointer = (type: string, clientX: number) =>
  new MouseEvent(type, { clientX, button: 0, bubbles: true, cancelable: true });

beforeEach(() => {
  api.setSongCrossfadeShape.mockClear();
  renders.count = 0;
});

describe("crossingAfterDrag", () => {
  it("mueve la fracción recorrida, acota a 0,25..0,75 y redondea a 0,01", () => {
    expect(crossingAfterDrag(0.5, 10, 100)).toBe(0.6);
    expect(crossingAfterDrag(0.5, 500, 100)).toBe(0.75);
    expect(crossingAfterDrag(0.5, -500, 100)).toBe(0.25);
    expect(crossingAfterDrag(0.5, 3.337, 100)).toBe(0.53);
    expect(crossingAfterDrag(0.4, 10, 0)).toBe(0.4);
  });
});

describe("tirador del cruce", () => {
  it("sin crossfade no hay tirador", () => {
    const view = render(
      <CrossfadeShapeHandles
        regions={[region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 80)]}
        pixelsPerSecond={10}
        top={0}
        height={22}
      />,
    );
    expect(view.queryByRole("slider")).toBeNull();
  });

  it("20 pointermove no re-renderizan y soltar llama una vez con el cruce redondeado", () => {
    const { handle } = mount();
    const before = renders.count;
    fireEvent(handle, pointer("pointerdown", 50));
    for (let i = 1; i <= 20; i += 1) fireEvent(handle, pointer("pointermove", 50 + i * 0.5));
    expect(renders.count).toBe(before);
    expect(handle.style.left).toBe("60%");
    fireEvent(handle, pointer("pointerup", 60));
    expect(api.setSongCrossfadeShape).toHaveBeenCalledTimes(1);
    expect(api.setSongCrossfadeShape).toHaveBeenCalledWith("b", "equalPower", 0.6);
  });

  it("Escape durante el arrastre no llama al backend y devuelve el tirador", () => {
    const { handle } = mount();
    fireEvent(handle, pointer("pointerdown", 50));
    fireEvent(handle, pointer("pointermove", 70));
    expect(handle.style.left).toBe("70%");
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(handle.style.left).toBe("50%");
    fireEvent(handle, pointer("pointerup", 70));
    expect(api.setSongCrossfadeShape).not.toHaveBeenCalled();
  });

  it("doble clic vuelve al centro conservando la curva", () => {
    const { handle } = mount(regions({ crossfadeShape: { curve: "linear", crossing: 0.65 } }));
    fireEvent.doubleClick(handle);
    expect(api.setSongCrossfadeShape).toHaveBeenCalledWith("b", "linear", 0.5);
  });

  it("soltar sin mover no llama", () => {
    const { handle } = mount();
    fireEvent(handle, pointer("pointerdown", 50));
    fireEvent(handle, pointer("pointerup", 50));
    expect(api.setSongCrossfadeShape).not.toHaveBeenCalled();
  });
});

describe("vista previa en los clips", () => {
  it("el arrastre escribe la forma en vuelo, soltar la mantiene y Escape la quita", async () => {
    const preview = await import("./crossfadeShapePreview");
    const { handle } = mount();
    const v0 = preview.crossfadeShapePreviewVersion();
    fireEvent(handle, pointer("pointerdown", 50));
    fireEvent(handle, pointer("pointermove", 60));
    expect(preview.crossfadeShapePreview("b")).toEqual({ curve: "equalPower", crossing: 0.6 });
    expect(preview.crossfadeShapePreviewVersion()).toBeGreaterThan(v0);
    fireEvent.keyDown(handle, { key: "Escape" });
    expect(preview.crossfadeShapePreview("b")).toBeUndefined();
  });
  it("crossfadeWindows aplica la vista previa", async () => {
    const preview = await import("./crossfadeShapePreview");
    const { crossfadeWindows } = await import("./crossfadeWindows");
    preview.setCrossfadeShapePreview("b", { curve: "linear", crossing: 0.4 });
    expect(crossfadeWindows(regions())[0].shape).toEqual({ curve: "linear", crossing: 0.4 });
    preview.setCrossfadeShapePreview("b", null);
  });
});
