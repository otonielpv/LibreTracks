import { fireEvent, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { testRegion } from "./testBindings";
import { SongChangesSection } from "./SongChangesSection";

vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

// Una canción de 0 a 100 s a 120 BPM con un punto de velocidad a 40 s y un
// cambio de tono a +2 a 60 s; otra canción después, que no sale.
const region = {
  ...testRegion("r", { startSeconds: 0, endSeconds: 100 }),
  key: "D",
  pitchChanges: [{ id: "up2", startSeconds: 60, semitones: 2 }],
};
const other = testRegion("o", { startSeconds: 120, endSeconds: 200 });
const song = {
  bpm: 120,
  timeSignature: "4/4",
  tempoMarkers: [
    { id: "fast", startSeconds: 40, bpm: 130, sourceBpm: 120 },
    { id: "other", startSeconds: 150, bpm: 90, sourceBpm: 90 },
  ],
  timeSignatureMarkers: [],
  regions: [region, other],
  sectionMarkers: [],
  tracks: [],
  clips: [],
} as unknown as SongView;

function menus() {
  return {
    openMenu: vi.fn(),
    tempoLaneSetBpm: vi.fn(),
    tempoLanePointMenu: vi.fn(() => [{ label: "point" }]),
    addTempoChangeItems: vi.fn(() => [{ label: "Coro" }]),
    pitchLaneSetSemitones: vi.fn(),
    pitchLanePointMenu: vi.fn(() => [{ label: "pitch" }]),
    addPitchChangeItems: vi.fn(() => [{ label: "Puente" }]),
  };
}

function mount(menuMock = menus()) {
  const view = render(
    <SongChangesSection
      song={song}
      region={region as never}
      menus={menuMock as unknown as ComponentProps<typeof SongChangesSection>["menus"]}
    />,
  );
  return { ...view, menuMock };
}

describe("Edit → Canción: cambios de tempo y tono", () => {
  it("lista los puntos de ESTA canción: el tempo de arranque y los cambios, y solo los cambios de tono", () => {
    const { container } = mount();
    expect(container.querySelectorAll("[data-tempo-point]")).toHaveLength(2);
    expect(container.querySelector('[data-tempo-point="other"]')).toBeNull();
    expect(Array.from(container.querySelectorAll("[data-pitch-point]")).map((row) => row.getAttribute("data-pitch-point"))).toEqual(["up2"]);
    expect(container.querySelector('[data-pitch-point="up2"] output')?.textContent).toContain("(E)");
  });

  it("el tempo se escribe y se aplica con Intro; un texto que no es tempo no hace nada", () => {
    const { container, menuMock } = mount();
    const input = container.querySelector<HTMLInputElement>('[data-tempo-point="fast"] input')!;
    fireEvent.change(input, { target: { value: "136" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(menuMock.tempoLaneSetBpm).toHaveBeenCalledWith(expect.objectContaining({ key: "fast" }), 136);
    fireEvent.change(input, { target: { value: "abc" } });
    fireEvent.blur(input);
    expect(menuMock.tempoLaneSetBpm).toHaveBeenCalledTimes(1);
  });

  it("− / + cambian los semitonos del cambio; añadir abre el menú de sitios de ESTA canción", () => {
    const { menuMock } = mount();
    fireEvent.click(screen.getByRole("button", { name: "setlistView.changes.up" }));
    expect(menuMock.pitchLaneSetSemitones).toHaveBeenCalledWith(expect.objectContaining({ changeId: "up2" }), 3);
    fireEvent.click(screen.getByRole("button", { name: "setlistView.changes.down" }));
    expect(menuMock.pitchLaneSetSemitones).toHaveBeenLastCalledWith(expect.objectContaining({ changeId: "up2" }), 1);
    fireEvent.click(screen.getByRole("button", { name: /setlistView.changes.addTempo/ }));
    expect(menuMock.addTempoChangeItems).toHaveBeenCalledWith("r");
    expect(menuMock.openMenu).toHaveBeenLastCalledWith(expect.anything(), "setlistView.changes.addTempo", [{ label: "Coro" }]);
    fireEvent.click(screen.getByRole("button", { name: /setlistView.changes.addPitch/ }));
    expect(menuMock.addPitchChangeItems).toHaveBeenCalledWith("r");
    expect(menuMock.openMenu).toHaveBeenLastCalledWith(expect.anything(), "setlistView.changes.addPitch", [{ label: "Puente" }]);
  });
});
