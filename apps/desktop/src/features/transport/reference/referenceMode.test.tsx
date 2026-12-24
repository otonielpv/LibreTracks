import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";
import { REFERENCE_ALLOWED_COMMANDS } from "@libretracks/shared/guestCommandTable";

const api = vi.hoisted(() => ({
  captureCuePack: vi.fn(async () => ({ name: "", items: [] })),
  exportCuePack: vi.fn(async () => true),
  isMobileApp: false,
}));
vi.mock("../desktopApi", () => api);

import { formatTransportError } from "../errors/formatTransportError";
import { useSongStore } from "../songStore";
import { ReferenceBanner } from "./ReferenceBanner";
import { ReferenceChip } from "./ReferenceChip";
import { ReferenceCuesExport } from "./ReferenceCuesExport";
import { isReferenceBlocked, referenceBlockedNow, referenceLock, useReferenceMode } from "./useReferenceMode";
import i18n from "../../../shared/i18n";
import { LOCALES } from "../../../shared/i18n/resources";

function songView(reference: SongView["reference"]): SongView {
  return {
    id: "s", title: "Set", bpm: 120, timeSignature: "4/4", durationSeconds: 60, tempoMarkers: [],
    timeSignatureMarkers: [],
    regions: [
      { id: "a", name: "Primera", startSeconds: 0, endSeconds: 30 },
      { id: "b", name: "Segunda", startSeconds: 30, endSeconds: 60 },
    ],
    sectionMarkers: [], clips: [], midiClips: [
      { id: "m1", trackId: "t", timelineStartSeconds: 40, name: "", events: [] },
    ], tracks: [], automationCues: [], projectRevision: 1, reference,
  } as unknown as SongView;
}

const REFERENCE = { version: 1, sourceTitle: "Mi canción", renderedAt: "1" };

describe("reference mode UI", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useSongStore.setState({ song: null });
  });

  it("the hook follows SongView.reference and is null in a normal session", () => {
    const { result } = renderHook(() => useReferenceMode());
    expect(result.current).toBeNull();
    act(() => useSongStore.getState().setSong(songView(REFERENCE)));
    expect(result.current).toMatchObject({ sourceTitle: "Mi canción" });
    act(() => useSongStore.getState().setSong(songView(null)));
    expect(result.current).toBeNull();
  });

  it("blocks exactly what the generated list does not allow (not a copy)", () => {
    // Familias bloqueadas y permitidas, con la lista real del generador.
    for (const blocked of ["move_clip", "create_section_marker", "update_song_tempo", "update_track_mix_realtime", "render_song_audio", "import_audio_files_from_paths", "upsert_mix_scene"]) {
      expect(isReferenceBlocked(blocked), blocked).toBe(true);
    }
    for (const allowed of ["upsert_midi_clip", "move_midi_clip", "delete_midi_clip", "upsert_automation_cue", "place_cue_items", "apply_cue_pack", "undo_action", "redo_action", "play_transport", "save_project"]) {
      expect(isReferenceBlocked(allowed), allowed).toBe(false);
      expect(REFERENCE_ALLOWED_COMMANDS.has(allowed)).toBe(true);
    }
  });

  it("disables with a reason instead of hiding", () => {
    const t = i18n.t.bind(i18n);
    expect(referenceLock(null, "move_clip", t)).toEqual({ disabled: false });
    const lock = referenceLock(REFERENCE, "move_clip", t);
    expect(lock.disabled).toBe(true);
    expect(lock.title).toBeTruthy();
    expect(referenceLock(REFERENCE, "upsert_midi_clip", t).disabled).toBe(false);
    act(() => useSongStore.getState().setSong(songView(REFERENCE)));
    expect(referenceBlockedNow("render_song_audio")).toBe(true);
    act(() => useSongStore.getState().setSong(songView(null)));
    expect(referenceBlockedNow("render_song_audio")).toBe(false);
  });

  it("shows the banner only in a reference session", () => {
    const { container } = render(<ReferenceBanner />);
    expect(container.innerHTML).toBe("");
    act(() => useSongStore.getState().setSong(songView(REFERENCE)));
    expect(screen.getByRole("status").textContent).toContain("Mi canción");
  });

  for (const size of ["wide", "medium", "short"] as const) {
    it(`renders in the ${size} size class`, () => {
      useSongStore.setState({ song: songView(REFERENCE) });
      render(<ReferenceBanner size={size} />);
      expect(screen.getByRole("status").getAttribute("data-size")).toBe(size);
      expect(screen.getByRole("button", { name: /Exportar cues|Export cues/ })).toBeTruthy();
    });
  }

  it("uses touch targets only inside the mobile app", async () => {
    useSongStore.setState({ song: songView(REFERENCE) });
    const { unmount } = render(<ReferenceBanner />);
    expect(screen.getByRole("status").getAttribute("data-touch")).toBe("false");
    unmount();
    api.isMobileApp = true;
    render(<ReferenceBanner />);
    expect(screen.getByRole("status").getAttribute("data-touch")).toBe("true");
    api.isMobileApp = false;
  });

  it("exports the cues of the chosen song as .ltcues", async () => {
    useSongStore.setState({ song: songView(REFERENCE) });
    render(<ReferenceBanner />);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "b" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Exportar cues|Export cues/ }));
    });
    expect(api.captureCuePack).toHaveBeenCalledWith({ regionId: "b", clipIds: ["m1"], cueIds: [] });
    expect(api.exportCuePack).toHaveBeenCalled();
  });

  it("says so when there is nothing to export", async () => {
    useSongStore.setState({ song: songView(REFERENCE) });
    render(<ReferenceBanner />);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Exportar cues|Export cues/ }));
    });
    expect(api.exportCuePack).not.toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toContain(i18n.t("reference.noCues"));
  });

  it("translates the backend's ReferenceReadOnly error", () => {
    const message = formatTransportError(new Error("reference read only: clips"), i18n.t.bind(i18n), null);
    expect(message).toBe(i18n.t("reference.readOnlyError"));
    expect(message).not.toContain("reference read only");
  });

  it("has the reference texts in every language, without long dashes", () => {
    type Locale = { reference?: Record<string, string> };
    const locales = LOCALES as unknown as Record<string, Locale>;
    // Las formas de plural (_one, _few, _many, _other) cambian de un idioma a otro.
    const base = (list: string[]) => [...new Set(list.map((key) => key.replace(/_(one|few|many|other)$/, "")))].sort();
    const keys = base(Object.keys(locales["en"].reference ?? {}));
    expect(keys.length).toBeGreaterThan(10);
    for (const [code, locale] of Object.entries(locales)) {
      const block = locale.reference ?? {};
      expect(base(Object.keys(block)), code).toEqual(keys);
      for (const value of Object.values(block)) expect(value, code).not.toContain("\u2014");
    }
  });
});

describe("a reference song inside a normal session", () => {
  const withRegions = () => {
    const song = songView(null);
    return { ...song, referenceRegions: [{ regionId: "a", sourceTitle: "Mi canción", renderedAt: "1" }] } as SongView;
  };

  beforeEach(() => {
    vi.clearAllMocks();
    useSongStore.setState({ song: null });
  });

  it("marks only the locked song with the chip", () => {
    act(() => useSongStore.getState().setSong(withRegions()));
    render(
      <>
        <div data-testid="a"><ReferenceChip regionId="a" /></div>
        <div data-testid="b"><ReferenceChip regionId="b" /></div>
      </>,
    );
    expect(screen.getByTestId("a").textContent).toBe("REF");
    expect(screen.getByTestId("b").textContent).toBe("");
  });

  it("every song is marked when the whole session is a reference", () => {
    act(() => useSongStore.getState().setSong(songView(REFERENCE)));
    render(<ReferenceChip regionId="b" />);
    expect(screen.getByText("REF")).toBeTruthy();
  });

  it("the banner names the locked songs and exports cues only for them", () => {
    act(() => useSongStore.getState().setSong(withRegions()));
    render(<ReferenceBanner size="wide" />);
    expect(screen.getByRole("status").textContent).toContain("Primera");
    expect(screen.getByRole("status").textContent).not.toContain("Segunda");
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("the banner can be closed and the export stays in the Cues panel", () => {
    act(() => useSongStore.getState().setSong(songView(REFERENCE)));
    const { container } = render(
      <>
        <ReferenceBanner size="wide" />
        <ReferenceCuesExport />
      </>,
    );
    expect(screen.getAllByRole("button", { name: /Exportar cues|Export cues/ })).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: /Ocultar el aviso|Hide the notice/ }));
    expect(container.querySelector(".lt-reference-banner")).toBeNull();
    expect(screen.getAllByRole("button", { name: /Exportar cues|Export cues/ })).toHaveLength(1);
  });

  it("no banner and no chip in a plain session", () => {
    act(() => useSongStore.getState().setSong(songView(null)));
    const { container } = render(
      <>
        <ReferenceBanner size="wide" />
        <ReferenceChip regionId="a" />
      </>,
    );
    expect(container.textContent).toBe("");
  });
});
