import { render } from "@testing-library/react";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key.split(".").pop() }),
}));

import { CrossfadeDragPreview, applyCrossfadeDragPreview } from "./CrossfadeDragPreview";
import { songDropOutcome } from "./songDropOutcome";

const region = (
  id: string,
  start: number,
  end: number,
  extra: Partial<SongRegionSummary> = {},
): SongRegionSummary =>
  ({ id, name: id.toUpperCase(), startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

describe("qué pasará al soltar una canción", () => {
  const loose = [region("a", 0, 40), region("b", 44, 84)];
  const medley = [region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 48)];

  it("encima de una suelta: unir al medley; en un medley: crossfade con tope", () => {
    expect(songDropOutcome(loose, "b", 37)).toMatchObject({ kind: "join", seconds: 3, atMax: false });
    expect(songDropOutcome(medley, "b", 37)).toMatchObject({ kind: "crossfade", seconds: 3 });
    expect(songDropOutcome(medley, "b", 30)).toMatchObject({ kind: "crossfade", seconds: 4, atMax: true });
  });

  it("al borde o por debajo del mínimo se pegan; lejos no pasa nada", () => {
    expect(songDropOutcome(medley, "b", 40).kind).toBe("glue");
    expect(songDropOutcome(loose, "b", 39.8).kind).toBe("glue");
    expect(songDropOutcome(loose, "b", 50).kind).toBe("none");
    expect(songDropOutcome(loose, "a", 0).kind).toBe("none");
  });
});

describe("vista previa en el ruler", () => {
  it("se coloca en la ventana, rellena los segundos y se oculta", () => {
    const ref = createRef<HTMLDivElement>();
    render(<CrossfadeDragPreview elementRef={ref} top={0} height={22} />);
    const element = ref.current!;
    expect(element.dataset.kind).toBe("none");

    const medley = [region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 48)];
    applyCrossfadeDragPreview(element, songDropOutcome(medley, "b", 37), 37, 10);
    expect(element.dataset.kind).toBe("crossfade");
    expect(element.style.left).toBe("370px");
    expect(element.style.width).toBe("30px");
    expect(element.querySelector(".lt-xf-drag-preview-seconds")?.textContent).toBe("3 s");

    applyCrossfadeDragPreview(element, songDropOutcome(medley, "b", 30), 30, 10);
    expect(element.classList.contains("is-at-max")).toBe(true);

    applyCrossfadeDragPreview(element, null, 0, 10);
    expect(element.dataset.kind).toBe("none");
  });
});

describe("la forma en la vista previa", () => {
  it("dibuja la forma de la unión y solo reescribe las curvas cuando cambia", () => {
    const ref = createRef<HTMLDivElement>();
    render(<CrossfadeDragPreview elementRef={ref} top={0} height={22} />);
    const element = ref.current!;
    const outgoing = element.querySelector(".is-outgoing")!;
    const initial = outgoing.getAttribute("d");

    const shaped = [
      region("a", 0, 40, { flowsIntoNext: true }),
      region("b", 40, 48, { crossfadeSeconds: 3, crossfadeShape: { curve: "linear", crossing: 0.5 } }),
    ];
    const spy = vi.spyOn(Element.prototype, "setAttribute");
    applyCrossfadeDragPreview(element, songDropOutcome(shaped, "b", 37), 37, 10);
    const first = outgoing.getAttribute("d");
    expect(first).not.toBe(initial);
    const writes = spy.mock.calls.filter(([name]) => name === "d").length;
    expect(writes).toBe(2);

    applyCrossfadeDragPreview(element, songDropOutcome(shaped, "b", 36), 36, 10);
    expect(spy.mock.calls.filter(([name]) => name === "d").length).toBe(writes);
    spy.mockRestore();

    // Una unión nueva (sin crossfade previo) vuelve a la forma de por defecto.
    const plain = [region("a", 0, 40, { flowsIntoNext: true }), region("b", 40, 48)];
    applyCrossfadeDragPreview(element, songDropOutcome(plain, "b", 37), 37, 10);
    expect(outgoing.getAttribute("d")).toBe(initial);
  });
});
