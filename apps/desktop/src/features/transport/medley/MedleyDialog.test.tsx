import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  createMedley: vi.fn(async () => ({})),
  getSettings: vi.fn(async () => ({ defaultCrossfadeSeconds: 0 })),
  getSongView: vi.fn(async () => null),
  getSongSectionsPreview: vi.fn(async () => [
    { markerId: "v", name: "Verso", implicit: false, bars: 8 },
    { markerId: "c", name: "Coro", implicit: false, bars: 8 },
  ]),
}));

vi.mock("../desktopApi", async (original) => ({
  ...(await original<typeof import("../desktopApi")>()),
  ...api,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { useSongStore } from "../songStore";
import { MedleyDialogHost } from "./MedleyDialog";
import { medleyOf, openMedleyDialog, useMedleyStore } from "./medleyStore";

const region = (id: string, start: number, key: string, medley?: string) => ({
  id,
  name: id.toUpperCase(),
  startSeconds: start,
  endSeconds: start + 10,
  transposeSemitones: 0,
  key,
  medley,
});

const song = {
  id: "s",
  title: "S",
  bpm: 120,
  timeSignature: "4/4",
  durationSeconds: 100,
  regions: [region("a", 0, "G"), region("b", 10, "A"), region("c", 20, "F")],
  tempoMarkers: [],
  timeSignatureMarkers: [],
  tracks: [],
  clips: [],
  sectionMarkers: [],
} as unknown as SongView;

afterEach(() => {
  act(() => useMedleyStore.getState().close());
  vi.clearAllMocks();
});

describe("asistente de medley", () => {
  it("crea el medley con el orden, los tonos y las secciones elegidas", async () => {
    useSongStore.getState().setSong(song);
    const onStatus = vi.fn();
    render(<MedleyDialogHost onStatus={onStatus} />);
    act(() => openMedleyDialog(["a", "b"]));

    // Añadir la tercera canción y llevarlas al tono de la primera.
    fireEvent.change(screen.getByDisplayValue("transport.medley.chooseSong"), { target: { value: "c" } });
    fireEvent.change(screen.getByDisplayValue("transport.medley.key.keep"), { target: { value: "first" } });
    expect(screen.getByText("A → G (-2)")).toBeTruthy();

    // De «b» solo el coro.
    fireEvent.click(screen.getAllByLabelText("transport.medley.sections")[1]);
    await screen.findByText("Verso");
    fireEvent.click(screen.getByText("Verso"));

    fireEvent.click(screen.getByText("transport.medley.create"));
    await waitFor(() => expect(api.createMedley).toHaveBeenCalled());
    expect(api.createMedley).toHaveBeenCalledWith({
      name: "transport.medley.defaultName",
      songs: [
        { regionId: "a", sectionMarkerIds: null, transposeSemitones: 0 },
        { regionId: "b", sectionMarkerIds: ["c"], transposeSemitones: -2 },
        { regionId: "c", sectionMarkerIds: null, transposeSemitones: 2 },
      ],
      targetBpm: null,
      closeGaps: true,
      crossfadeSeconds: null,
      overlapSeconds: null,
    });
    // Aviso al crearlo: desde la DAW no se veía que hubiera pasado nada.
    await waitFor(() => expect(onStatus).toHaveBeenCalledWith("transport.medley.created"));
  });

  it("propone el fundido de Ajustes y lo manda al crear", async () => {
    api.getSettings.mockResolvedValueOnce({ defaultCrossfadeSeconds: 4 });
    useSongStore.getState().setSong(song);
    render(<MedleyDialogHost />);
    act(() => openMedleyDialog(["a", "b"]));
    await waitFor(() =>
      expect((screen.getByLabelText("transport.medley.crossfade") as HTMLInputElement).value).toBe("4"),
    );
    fireEvent.click(screen.getByText("transport.medley.create"));
    await waitFor(() => expect(api.createMedley).toHaveBeenCalled());
    expect((api.createMedley.mock.calls as unknown[][])[0][0]).toMatchObject({ crossfadeSeconds: 4 });
  });

  it("si el motor rechaza la canción, explica qué pasó y guarda el detalle", async () => {
    useSongStore.getState().setSong(song);
    const raw =
      "audio engine error: song is invalid: region region_1797179541469_2_fragment_1797179541888_1 has invalid bounds";
    api.createMedley.mockRejectedValueOnce(raw as never);
    render(<MedleyDialogHost />);
    act(() => openMedleyDialog(["a", "b"]));
    fireEvent.click(screen.getByText("transport.medley.create"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("transport.medley.errorLayout");
    expect(alert.textContent).toContain("transport.medley.errorDetail");
  });

  it("con una sola canción no deja crearlo", () => {
    useSongStore.getState().setSong(song);
    render(<MedleyDialogHost />);
    act(() => openMedleyDialog(["a"]));
    expect(screen.getByText("transport.medley.needTwo")).toBeTruthy();
    expect((screen.getByText("transport.medley.create") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("medleyOf", () => {
  it("devuelve las canciones seguidas del mismo medley", () => {
    const regions = [
      region("a", 0, "C", "M"),
      region("b", 10, "C", "M"),
      region("c", 20, "C"),
      region("d", 30, "C", "M"),
    ] as unknown as SongView["regions"];
    expect(medleyOf(regions, regions[1]).map((r) => r.id)).toEqual(["a", "b"]);
    expect(medleyOf(regions, regions[3])).toEqual([]);
  });
});
