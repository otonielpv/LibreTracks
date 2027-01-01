import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { LyricsConfig, RegionLyrics, SongView } from "@libretracks/shared/models";

import i18n from "../../shared/i18n";
import { useSongStore } from "../transport/songStore";
import type { FoundProgram, LyricsConfigView, LyricsFile, RegionReport } from "./lyricsApi";
import { DEFAULT_LYRICS_CONFIG } from "./lyricsEdits";
import type { LyricsApi } from "./lyricsHandlers";
import { LyricsSetlistLinker } from "./LyricsSetlistLinker";
import { LyricsSongPanel } from "./LyricsSongPanel";
import { lyricsSongMenuItems } from "./lyricsSongMenu";
import { INITIAL_LYRICS_STATE, useLyricsStore } from "./lyricsStore";

const LINKED: RegionLyrics = {
  enabled: true,
  links: [{ software: "holyrics", presentationId: "812", presentationName: "Way Maker", overrides: [] }],
  steps: [],
  stepMode: "auto",
  lead: null,
};

function setSong(lyrics: Record<string, RegionLyrics | null>) {
  const regions = Object.entries(lyrics).map(([id, regionLyrics], index) => ({
    id,
    name: id === "r1" ? "Way Maker" : `Song ${index}`,
    startSeconds: index * 100,
    endSeconds: index * 100 + 90,
    transposeSemitones: 0,
    key: null,
    warpEnabled: false,
    warpSourceBpm: null,
    lyrics: regionLyrics,
  }));
  useSongStore.getState().setSong({ regions, sectionMarkers: [] } as unknown as SongView);
}

function report(partial: Partial<RegionReport>): RegionReport {
  return {
    regionId: "r1",
    regionName: "Way Maker",
    linkState: { state: "linked" },
    link: { software: "holyrics", presentationId: "812", presentationName: "Way Maker", overrides: [] },
    stored: true,
    groups: [
      { label: "Verso 1", slideCount: 2 },
      { label: "Coro", slideCount: 2 },
      { label: "Coro 2", slideCount: 1 },
    ],
    markers: [
      { markerId: "v1", markerName: "Verso 1", occurrence: 0, startSeconds: 4, status: "matched", groupLabel: "Verso 1", automatic: true, slideCount: 2, slides: [1, 2], customSlides: false, endSeconds: 20, countInSeconds: 2, timing: { type: "auto" }, lead: null, changePoints: [{ bar: 5, beat: 1 }] },
      { markerId: "c", markerName: "Coro", occurrence: 0, startSeconds: 20, status: "matched", groupLabel: "Coro", automatic: true, slideCount: 2, slides: [1, 2], customSlides: false, endSeconds: 20, countInSeconds: 2, timing: { type: "auto" }, lead: null, changePoints: [{ bar: 5, beat: 1 }] },
      { markerId: "c~1", markerName: "Coro", occurrence: 1, startSeconds: 36, status: "matched", groupLabel: "Coro", automatic: true, slideCount: 2, slides: [1, 2], customSlides: false, endSeconds: 20, countInSeconds: 2, timing: { type: "auto" }, lead: null, changePoints: [{ bar: 5, beat: 1 }] },
    ],
    suggestions: [],
    unmatchedSections: 0,
    ...partial,
  };
}

function makeApi(overrides: Partial<LyricsApi> = {}) {
  const view: LyricsConfigView = {
    config: { ...DEFAULT_LYRICS_CONFIG, enabled: true, software: "holyrics", port: 8091 } as LyricsConfig,
    hasToken: true,
  };
  const base = {
    getLyricsConfig: vi.fn(async () => view),
    saveLyricsConfig: vi.fn(async () => view),
    probeLyrics: vi.fn(async () => ({ version: "x", presentations: 0 })),
    setLyricsPaused: vi.fn(async () => undefined),
    refreshLyrics: vi.fn(async () => undefined),
    markLyricsTutorialDone: vi.fn(async () => view),
    setRegionLyrics: vi.fn(async (_regionId: string, _lyrics: RegionLyrics | null): Promise<unknown> => undefined),
    testSendLyrics: vi.fn(async () => undefined),
    getRegionReport: vi.fn(async () => report({})),
    getSetlistReport: vi.fn(async () => [] as RegionReport[]),
    sectionStepsFromTaps: vi.fn(async () => []),
    getSlideThumbnails: vi.fn(async (_id: string, indexes: number[]) => indexes.map(() => null as string | null)),
    getTapPosition: vi.fn(async () => 0),
    playTransport: vi.fn(async () => ({ playbackState: "playing" }) as never),
    pauseTransport: vi.fn(async () => ({ playbackState: "paused" }) as never),
    setLyricsRecording: vi.fn(async () => undefined),
    seekTransport: vi.fn(async () => ({ playbackState: "paused" }) as never),
    listPresentations: vi.fn(async () => [{ id: "812", name: "Way Maker" }]),
    scanLyrics: vi.fn(async () => [] as FoundProgram[]),
    createPresentation: vi.fn(async (name: string, _text: string) => ({ id: "new", name })),
    saveLyricsFile: vi.fn(async (_file: LyricsFile) => true),
    saveLyricsFiles: vi.fn(async (files: LyricsFile[]): Promise<number | null> => files.length),
  } satisfies LyricsApi;
  return { ...base, ...overrides } as typeof base;
}

beforeEach(async () => {
  useLyricsStore.setState(INITIAL_LYRICS_STATE);
  useLyricsStore.getState().setConfigView({
    config: { ...DEFAULT_LYRICS_CONFIG, enabled: true, software: "holyrics", port: 8091 },
    hasToken: true,
  });
  await i18n.changeLanguage("es");
});

afterEach(() => {
  cleanup();
  useSongStore.getState().setSong(null);
});

describe("LyricsSetlistLinker", () => {
  it("exact titles show linked, ambiguous ones offer suggestions and accept-all saves once per song", async () => {
    setSong({ r1: LINKED, r2: null, r3: null, r4: null });
    const api = makeApi({
      getSetlistReport: vi.fn(async () => [
        report({}),
        report({
          regionId: "r2",
          regionName: "Oceans",
          linkState: { state: "suggested" },
          link: null,
          stored: false,
          markers: [],
          suggestions: [
            { id: "a", name: "Oceans", score: 0.95 },
            { id: "b", name: "Oceans (Live)", score: 0.9 },
          ],
        }),
        report({ regionId: "r3", regionName: "Tu Fidelidad", stored: false, link: { software: "holyrics", presentationId: "77", presentationName: "Tu Fidelidad", overrides: [] } }),
        report({ regionId: "r4", regionName: "Nada", linkState: { state: "notFound" }, link: null, stored: false, markers: [] }),
      ]),
    });
    render(<LyricsSetlistLinker api={api} />);
    expect(await screen.findByText("Way Maker", { selector: ".lt-lyrics-state-linked" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Usar «Oceans»" })).toBeTruthy();
    expect(screen.getByText("Sin encontrar.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Aceptar todas las sugerencias (2)" }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(2));
    const saved = api.setRegionLyrics.mock.calls.map(([regionId, lyrics]) => [
      regionId,
      (lyrics as RegionLyrics).links[0].presentationId,
    ]);
    expect(saved).toEqual([
      ["r2", "a"],
      ["r3", "77"],
    ]);
  });
});

describe("LyricsSongPanel", () => {
  it("changing a repeat only this time stores a ~n correction; every time stores the base one", async () => {
    setSong({ r1: LINKED });
    const api = makeApi();
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const select = await screen.findByLabelText("Grupo para Coro (vez 2)");
    fireEvent.change(select, { target: { value: "Coro 2" } });
    fireEvent.click(screen.getByRole("button", { name: "Solo esta vez" }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    const once = api.setRegionLyrics.mock.calls[0][1] as RegionLyrics;
    expect(once.links[0].overrides).toEqual([{ markerId: "c~1", target: { type: "group", label: "Coro 2" } }]);

    fireEvent.change(await screen.findByLabelText("Grupo para Coro (vez 2)"), {
      target: { value: "Coro 2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Todas las veces" }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(2));
    // The second edit builds on the first (it used to overwrite it: only
    // the last correction survived and the linker kept counting the rest).
    const every = api.setRegionLyrics.mock.calls[1][1] as RegionLyrics;
    expect(every.links[0].overrides).toEqual([
      { markerId: "c~1", target: { type: "group", label: "Coro 2" } },
      { markerId: "c", target: { type: "group", label: "Coro 2" } },
    ]);
  });

  it("test sends that section with k = 0", async () => {
    setSong({ r1: LINKED });
    const api = makeApi();
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const buttons = await screen.findAllByRole("button", { name: "Probar" });
    fireEvent.click(buttons[1]);
    expect(api.testSendLyrics).toHaveBeenCalledWith("r1", "c", 0);
  });

  it("Editar opens that repeat's section editor and Volver goes back to the table", async () => {
    setSong({ r1: LINKED });
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({ slides: [{ index: 1, groupLabel: "Coro", text: "Line" }] }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const edit = await screen.findByRole("button", { name: "Editar diapositivas de Coro (2ª vez)" });
    // The table was scrolled down to that marker.
    const tableBody = () => document.querySelector(".lt-lyrics-modal-body") as HTMLElement;
    tableBody().scrollTop = 240;
    fireEvent.click(edit);
    expect(screen.getByRole("region", { name: "Coro (2ª vez): diapositivas" })).toBeTruthy();
    // The editor opens at the top...
    expect(tableBody().scrollTop).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Volver" }));
    expect(await screen.findByLabelText("Grupo para Coro (vez 2)")).toBeTruthy();
    // ...and Back returns to where the table was.
    expect(tableBody().scrollTop).toBe(240);
  });

  it("clear the text keeps the background: offered per marker and saved as its correction", async () => {
    setSong({ r1: LINKED });
    const api = makeApi();
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const select = await screen.findByLabelText("Grupo para Verso 1 (vez 1)");
    fireEvent.change(select, { target: { value: "__clearText" } });
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    const saved = api.setRegionLyrics.mock.calls[0][1] as RegionLyrics;
    expect(saved.links[0].overrides).toEqual([{ markerId: "v1", target: { type: "clearText" } }]);
    expect(screen.getAllByRole("option", { name: "Limpiar texto (deja el fondo)" }).length).toBeGreaterThan(0);
  });

  it("a marker's own lead is set in its editor and shown in the table", async () => {
    setSong({ r1: LINKED });
    let withLead = false;
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({
          markers: report({}).markers.map((marker) =>
            withLead && marker.markerId === "c" ? { ...marker, lead: { unit: "bars", count: 1 } } : marker,
          ),
        }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Editar diapositivas de Coro" }));
    withLead = true;
    fireEvent.click(screen.getByRole("checkbox", { name: /Adelanto propio para esta marca/ }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    const saved = api.setRegionLyrics.mock.calls[0][1] as RegionLyrics;
    // The song's lead (one beat by default) is the starting point.
    expect(saved.leads).toEqual([{ markerId: "c", lead: { unit: "beats", count: 1 } }]);
    fireEvent.click(screen.getByRole("button", { name: "Volver" }));
    expect(await screen.findByText("Adelanto 1 compás")).toBeTruthy();
  });

  it("a played section with no group shows «Automático: limpiar texto» and can still be edited", async () => {
    setSong({ r1: LINKED });
    const api = makeApi({
      getRegionReport: vi.fn(async () => {
        const base = report({});
        const { groupLabel: _g, automatic: _a, ...rest } = base.markers[0] as typeof base.markers[0] & {
          groupLabel: string;
          automatic: boolean;
        };
        return report({
          markers: [
            { ...rest, markerId: "inst", markerName: "Instrumental", status: "clearText", automatic: true, slideCount: 0, slides: [] },
            ...base.markers.slice(1),
          ],
        });
      }),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const select = (await screen.findByLabelText("Grupo para Instrumental (vez 1)")) as HTMLSelectElement;
    expect(select.selectedOptions[0].textContent).toBe("Automático: limpiar texto");
    expect(screen.getByRole("button", { name: "Editar diapositivas de Instrumental" })).toBeTruthy();
  });

  it("the song start can be forced to a slide or to a blank screen", async () => {
    setSong({ r1: LINKED });
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({
          slides: [
            { index: 0, groupLabel: "Título", text: "Way Maker" },
            { index: 1, groupLabel: "Verso 1", text: "a" },
          ],
          start: { automatic: true, slide: 0 },
        }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const select = await screen.findByLabelText("Al empezar la canción");
    expect(screen.getByRole("option", { name: "Automático: Título · Way Maker" })).toBeTruthy();
    fireEvent.change(select, { target: { value: "clear" } });
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    expect((api.setRegionLyrics.mock.calls[0][1] as RegionLyrics).links[0].start).toEqual({ type: "clear" });
  });

  it("offline it shows the saved link read-only and saves nothing on open", async () => {
    setSong({ r1: LINKED });
    const api = makeApi({
      getRegionReport: vi.fn(async () => {
        throw { kind: "unreachable", detail: "refused" };
      }),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Vinculada a «Way Maker»");
    expect(screen.getAllByText("Way Maker").length).toBeGreaterThan(0);
    expect(api.setRegionLyrics).not.toHaveBeenCalled();
  });
});

describe("song menu entry", () => {
  it("only appears with the sync on and opens the one song panel", () => {
    const t = (key: string) => key;
    const region = { id: "r1", name: "Way Maker" } as never;
    const [entry] = lyricsSongMenuItems(region, t);
    entry.onSelect();
    expect(useLyricsStore.getState().songPanelRegionId).toBe("r1");
    useLyricsStore.getState().setConfigView({ config: DEFAULT_LYRICS_CONFIG, hasToken: false });
    expect(lyricsSongMenuItems(region, t)).toEqual([]);
  });
});

describe("lyrics written in LibreTracks", () => {
  const CHART = {
    text: "{section: Verso}\n[G]Santo es el Señor\nllena está la tierra\n{section: Coro}\nGloria en las alturas\ngloria a nuestro Rey\n",
    links: [
      { markerId: "v1", section: 0 },
      { markerId: "c", section: 1 },
    ],
  };
  const setLyrics = (lyrics: RegionLyrics | null) => {
    setSong({ r1: lyrics });
    useSongStore.getState().setSong((song) => {
      const regions = song!.regions.map((region) => ({ ...region, chart: CHART }));
      const sectionMarkers = [
        { id: "v1", name: "Verso 1", startSeconds: 4, kind: "verse", variant: 1 },
        { id: "c", name: "Coro", startSeconds: 20, kind: "chorus" },
      ];
      return { ...song!, regions, sectionMarkers } as SongView;
    });
  };
  const useFreeShow = () =>
    useLyricsStore.getState().setConfigView({
      config: { ...DEFAULT_LYRICS_CONFIG, enabled: true, software: "freeShow", port: 5506 },
      hasToken: false,
    });
  const notFound = () => report({ linkState: { state: "notFound" }, link: null, stored: false, markers: [], groups: [] });
  const unmatched = (markerId: string, markerName: string, extra = {}) => ({
    ...report({}).markers[0],
    markerId,
    markerName,
    slides: [],
    slideCount: 0,
    ...extra,
    status: "unmatched" as const,
  });

  it("a presentation without groups is matched by its text, leaving what was chosen by hand", async () => {
    setLyrics(null);
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({
          // Found by its name only: using its slides also stores the link.
          stored: false,
          groups: [],
          slides: [
            { index: 1, groupLabel: "", text: "SANTO ES EL SEÑOR\nLLENA ESTÁ LA TIERRA" },
            { index: 2, groupLabel: "", text: "Gloria en las alturas" },
            { index: 3, groupLabel: "", text: "Gloria a nuestro Rey" },
          ],
          markers: [unmatched("v1", "Verso 1"), unmatched("c", "Coro"), unmatched("c~1", "Coro", { customSlides: true })],
        }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Usar esas diapositivas (2)" }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    const [link] = (api.setRegionLyrics.mock.calls[0][1] as RegionLyrics).links;
    expect(link.presentationId).toBe("812");
    expect(link.slides).toEqual([
      { markerId: "v1", indexes: [1] },
      { markerId: "c", indexes: [2, 3] },
    ]);
    expect(screen.queryByText("Usar la letra de LibreTracks")).toBeNull();
  });

  it("says nothing when the groups already show the right lyrics", async () => {
    setLyrics(LINKED);
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({
          markers: [{ ...report({}).markers[1], slides: [1] }],
          slides: [{ index: 1, groupLabel: "Coro", text: "Gloria en las alturas\ngloria a nuestro Rey" }],
        }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    await screen.findByLabelText("Grupo para Coro (vez 1)");
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("creates the missing song in FreeShow and links it", async () => {
    setLyrics(null);
    useFreeShow();
    const api = makeApi({ getRegionReport: vi.fn(async () => notFound()) });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Crear en FreeShow" }));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
    expect(api.createPresentation).toHaveBeenCalledWith(
      "Way Maker",
      "[Verso 1]\nSanto es el Señor\nllena está la tierra\n\n[Coro]\nGloria en las alturas\ngloria a nuestro Rey\n",
    );
    expect((api.setRegionLyrics.mock.calls[0][1] as RegionLyrics).links[0]).toMatchObject({
      software: "freeShow",
      presentationId: "new",
    });
  });

  it("offers the text to copy where songs cannot be made", async () => {
    setLyrics(null);
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    render(<LyricsSongPanel regionId="r1" api={makeApi({ getRegionReport: vi.fn(async () => notFound()) })} />);
    fireEvent.click(await screen.findByRole("button", { name: "Copiar la letra" }));
    expect(await screen.findByText(/^Copiada/)).toBeTruthy();
    // Holyrics would project the "[Coro]".
    expect(writeText).toHaveBeenCalledWith(
      "Santo es el Señor\nllena está la tierra\n\nGloria en las alturas\ngloria a nuestro Rey\n",
    );
    expect(screen.queryByRole("button", { name: /^Crear/ })).toBeNull();
    vi.unstubAllGlobals();
  });

  it("saves the song as the file its program imports, without touching the session", async () => {
    setLyrics(null);
    const api = makeApi({ getRegionReport: vi.fn(async () => notFound()) });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Guardar archivo" }));
    expect(await screen.findByText("Guardado. Impórtalo en Holyrics y pulsa Refrescar.")).toBeTruthy();
    expect(api.saveLyricsFile).toHaveBeenCalledWith({
      name: "Way Maker",
      extension: "txt",
      text: "Santo es el Señor\nllena está la tierra\n\nGloria en las alturas\ngloria a nuestro Rey\n",
    });
    expect(api.setRegionLyrics).not.toHaveBeenCalled();
  });

  it("saves ProPresenter's own file, or the text alone", async () => {
    setLyrics(null);
    useLyricsStore.getState().setConfigView({
      config: { ...DEFAULT_LYRICS_CONFIG, enabled: true, software: "proPresenter", port: 50001 },
      hasToken: false,
    });
    const api = makeApi({ getRegionReport: vi.fn(async () => notFound()) });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Guardar archivo" }));
    fireEvent.click(screen.getByRole("button", { name: "Guardar solo el texto" }));
    await waitFor(() => expect(api.saveLyricsFile).toHaveBeenCalledTimes(2));
    const [[song], [text]] = api.saveLyricsFile.mock.calls;
    expect(song).toMatchObject({ name: "Way Maker", extension: "pro" });
    expect("bytes" in song && song.bytes.length).toBeGreaterThan(1000);
    expect(text).toMatchObject({ extension: "txt", text: expect.stringContaining("Gloria en las alturas") });
  });

  it("gives the file another name when the program already has the song", async () => {
    setLyrics(LINKED);
    const api = makeApi({
      getRegionReport: vi.fn(async () =>
        report({
          markers: [{ ...report({}).markers[1], slides: [1] }],
          slides: [{ index: 1, groupLabel: "Coro", text: "Otra letra que no es" }],
        }),
      ),
    });
    render(<LyricsSongPanel regionId="r1" api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Guardar archivo" }));
    expect(await screen.findByText(/^Guardado como «Way Maker \(LibreTracks\)»/)).toBeTruthy();
    expect(api.saveLyricsFile.mock.calls[0][0].name).toBe("Way Maker (LibreTracks)");
  });

  it("says when the file could not be saved, and nothing when it is cancelled", async () => {
    setLyrics(null);
    const saveLyricsFile = vi.fn(async (_file: LyricsFile) => false);
    render(
      <LyricsSongPanel regionId="r1" api={makeApi({ saveLyricsFile, getRegionReport: vi.fn(async () => notFound()) })} />,
    );
    const button = await screen.findByRole("button", { name: "Guardar archivo" });
    fireEvent.click(button);
    await waitFor(() => expect(saveLyricsFile).toHaveBeenCalledTimes(1));
    expect(screen.queryByText(/^Guardado/)).toBeNull();
    saveLyricsFile.mockRejectedValueOnce("disk");
    fireEvent.click(button);
    expect(await screen.findByText("No se ha podido guardar.")).toBeTruthy();
  });

  it("the linker saves all the missing ones for OpenLP as OpenLyrics", async () => {
    setLyrics(null);
    useLyricsStore.getState().setConfigView({
      config: { ...DEFAULT_LYRICS_CONFIG, enabled: true, software: "openLp", port: 4316 },
      hasToken: true,
    });
    const api = makeApi({
      getSetlistReport: vi.fn(async () => [notFound(), { ...notFound(), regionId: "r2", regionName: "Sin letra" }]),
    });
    render(<LyricsSetlistLinker api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Guardar las que faltan (1)" }));
    expect(await screen.findByText(/^Archivos guardados: 1/)).toBeTruthy();
    const [files] = api.saveLyricsFiles.mock.calls[0];
    expect(files).toHaveLength(1);
    expect(files[0]).toMatchObject({ name: "Way Maker", extension: "xml" });
    expect(files[0]).toMatchObject({ text: expect.stringContaining("http://openlyrics.info/namespace/2009/song") });
    // OpenLP only tells what is in its service.
    expect(screen.getByText(/servicio de OpenLP/)).toBeTruthy();
    expect(api.createPresentation).not.toHaveBeenCalled();
  });

  it("the linker creates all the missing ones, FreeShow only", async () => {
    setLyrics(null);
    useFreeShow();
    const api = makeApi({
      getSetlistReport: vi.fn(async () => [notFound(), { ...notFound(), regionId: "r2", regionName: "Sin letra" }]),
    });
    render(<LyricsSetlistLinker api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Crear en FreeShow las que faltan (1)" }));
    await waitFor(() => expect(api.createPresentation).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(api.setRegionLyrics).toHaveBeenCalledTimes(1));
  });
});
