import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { ChangesFromHere } from "./ChangesFromHere";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const song = {
  id: "s",
  title: "S",
  bpm: 120,
  timeSignature: "4/4",
  durationSeconds: 100,
  regions: [
    {
      id: "a",
      name: "A",
      startSeconds: 0,
      endSeconds: 60,
      transposeSemitones: 0,
      key: "D",
      pitchChanges: [{ id: "p1", startSeconds: 40, semitones: 2 }],
    },
  ],
  tempoMarkers: [],
  timeSignatureMarkers: [],
  tracks: [],
  clips: [],
  sectionMarkers: [],
} as unknown as SongView;

function mount(cursor: number) {
  const actions = { apply: vi.fn(), deletePitchChange: vi.fn() };
  render(<ChangesFromHere song={song} getCursorSeconds={() => cursor} actions={actions} />);
  fireEvent.click(screen.getByRole("button", { name: "transport.changesFromHere.buttonAria" }));
  return actions;
}

describe("«Desde aquí»", () => {
  it("rellena el tempo y el tono que suenan en el cabezal", () => {
    mount(45);
    expect((screen.getByLabelText("transport.changesFromHere.tempo") as HTMLInputElement).value).toBe("120");
    expect((screen.getByLabelText("transport.changesFromHere.pitch") as HTMLSelectElement).value).toBe("2");
  });

  it("aplica el tempo, el tono o los dos desde el cabezal", () => {
    const actions = mount(10);
    fireEvent.change(screen.getByLabelText("transport.changesFromHere.tempo"), { target: { value: "96" } });
    fireEvent.click(screen.getByText("transport.changesFromHere.applyTempo"));
    expect(actions.apply).toHaveBeenLastCalledWith({ bpm: 96 });
  });

  it("enseña los cambios de tono de la canción y deja quitarlos", () => {
    const actions = mount(10);
    const item = document.querySelector(".lt-changes-from-here-item");
    expect(item?.textContent).toMatch(/\+2 \(E\)/);
    fireEvent.click(screen.getByLabelText("transport.changesFromHere.deletePitch"));
    expect(actions.deletePitchChange).toHaveBeenCalledWith("p1");
  });

  it("fuera de una canción no ofrece nada que aplicar", () => {
    mount(80);
    expect(screen.getByText("transport.changesFromHere.outsideSong")).toBeTruthy();
    expect(screen.queryByText("transport.changesFromHere.applyTempo")).toBeNull();
  });
});
