import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SongChart, SongRegionSummary, SongView } from "@libretracks/shared/models";

const flags = vi.hoisted(() => ({ lyrics: true }));
vi.mock("@libretracks/shared/featureFlags", () => ({ FEATURE_FLAGS: flags }));

const api = vi.hoisted(() => ({
  setSongRegionChart: vi.fn(),
  isGuestMirrorMode: vi.fn(() => false),
}));
vi.mock("../desktopApi", () => api);

import { useNetworkSessionStore } from "../../network/networkSessionStore";
import { useSongStore } from "../songStore";
import { chartEditSongMenuItems } from "./chartEditSongMenu";
import { useChartEditorStore } from "./chartEditorStore";

/**
 * LIB-13: lyrics and chords could only be edited from the lyrics panel of
 * Live and Setlist. The song menu, which the DAW and Compact share, now opens
 * the same editor and saves with the same command.
 */
const chart: SongChart = { text: "{section: Coro}\n[C]Luz\n", links: [] };
const stale = { id: "r1", name: "Canción", startSeconds: 0, endSeconds: 60, chart: null } as unknown as SongRegionSummary;
const t = (key: string) => key;

beforeEach(() => {
  flags.lyrics = true;
  api.setSongRegionChart.mockReset();
  api.isGuestMirrorMode.mockReset().mockReturnValue(false);
  useChartEditorStore.setState({ session: null });
  useSongStore.setState({
    song: {
      bpm: 120,
      regions: [{ ...stale, chart }],
      sectionMarkers: [{ id: "c", name: "Coro", startSeconds: 0, kind: "chorus" }],
      tempoMarkers: [],
      timeSignatureMarkers: [],
    } as unknown as SongView,
  });
});

describe("Editar letra y acordes desde el menú de la canción", () => {
  it("abre el editor con la canción al día y guarda con el comando de siempre", async () => {
    const applySnapshot = vi.fn();
    const [item] = chartEditSongMenuItems(stale, t, applySnapshot);
    expect(item?.label).toBe("liveChart.editFromSongMenu");

    item!.onSelect();
    const session = useChartEditorStore.getState().session;
    // The menu was built from an older summary: the editor gets the chart
    // the song has now, not `null`.
    expect(session?.chart).toEqual(chart);
    expect(session?.markers.map((marker) => marker.id)).toEqual(["c"]);

    api.setSongRegionChart.mockResolvedValue({ snapshot: true });
    await session!.onSave(null);
    expect(api.setSongRegionChart).toHaveBeenCalledWith("r1", null);
    expect(applySnapshot).toHaveBeenCalledWith({ snapshot: true });
  });

  it("no aparece sin la función de letra ni para un invitado sin permiso de edición", () => {
    flags.lyrics = false;
    expect(chartEditSongMenuItems(stale, t, vi.fn())).toEqual([]);

    flags.lyrics = true;
    api.isGuestMirrorMode.mockReturnValue(true);
    useNetworkSessionStore.setState({
      guest: { ...useNetworkSessionStore.getState().guest, state: "connected", role: "controller" },
    });
    expect(chartEditSongMenuItems(stale, t, vi.fn())).toEqual([]);
  });
});
