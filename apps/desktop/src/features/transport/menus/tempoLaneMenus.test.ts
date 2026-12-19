import { describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { tempoEnvelopePoints, tempoEnvelopeSegments } from "../tempo/tempoEnvelope";
import { createTempoLaneMenus } from "./tempoLaneMenus";
import type { TimelineMenuDeps } from "./timelineMenus";

const api = vi.hoisted(() => ({
  setSongSpeedRamp: vi.fn(async () => ({ projectRevision: 7 })),
}));
vi.mock("../desktopApi", () => api);

// Dos canciones: «r» de 0 a 60 s y «o» de 60 a 120 s, a 120 BPM (2 s por compás).
const song = {
  bpm: 120,
  timeSignature: "4/4",
  durationSeconds: 120,
  tempoMarkers: [],
  timeSignatureMarkers: [],
  regions: [
    { id: "r", name: "R", startSeconds: 0, endSeconds: 60, transposeSemitones: 0, key: "D" },
    { id: "o", name: "O", startSeconds: 60, endSeconds: 120, transposeSemitones: 0 },
  ],
  sectionMarkers: [
    { id: "intro", name: "Intro", startSeconds: 0 },
    { id: "coro", name: "Coro", startSeconds: 32 },
    { id: "verso", name: "Verso", startSeconds: 8 },
    { id: "ajena", name: "Ajena", startSeconds: 70 },
  ],
  tracks: [],
  clips: [],
} as unknown as SongView;

function setup() {
  const deps = {
    t: (key: string) => key,
    songRef: { current: song },
    contextMenuPositionRef: { current: { x: 100, y: 100 } },
    setContextMenu: vi.fn(),
    setStatus: vi.fn(),
  };
  const menus = createTempoLaneMenus(() => deps as unknown as TimelineMenuDeps, vi.fn());
  return { menus, deps };
}

describe("Edit → Canción: dónde añadir un cambio", () => {
  it("las secciones de ESTA canción, en orden y sin la del arranque, y un compás escrito", () => {
    const { menus } = setup();
    const labels = menus.addTempoChangeItems("r").map((item) => item.label);
    expect(labels).toEqual([expect.stringMatching(/^Verso · 5/), expect.stringMatching(/^Coro · 17/), "setlistView.changes.atBar"]);
  });

  it("al elegir dónde cambiar el tono salen los semitonos en ese sitio", () => {
    const { menus, deps } = setup();
    menus.addPitchChangeItems("r")[1].onSelect();
    expect(deps.setContextMenu).toHaveBeenCalledTimes(1);
    const next = deps.setContextMenu.mock.calls[0][0];
    expect(next.title).toMatch(/setlistView.changes.addPitch · 17/);
    expect(next.actions.map((action: { label: string }) => action.label)).toContain("+2 (E)");
  });

  it("los cambios de nota usan los mismos sitios y luego eligen la nota", () => {
    const { menus, deps } = setup();
    const items = menus.addKeyChangeItems("r");
    expect(items.map((item) => item.label)).toEqual(menus.addTempoChangeItems("r").map((item) => item.label));
    items[0].onSelect();
    const next = deps.setContextMenu.mock.calls[0][0];
    expect(next.actions.map((action: { label: string }) => action.label)).toContain("F#m");
  });
});

describe("rampas en el carril de tempo", () => {
  // «r»: arranque sin marca (120) y un punto a 60 en el 30; «o» empieza con
  // su propia marca a 90. La rampa del punto del 30 no puede ir a «o».
  const rampSong = {
    ...song,
    tempoMarkers: [
      { id: "p30", startSeconds: 30, bpm: 60, sourceBpm: 120 },
      { id: "o60", startSeconds: 60, bpm: 90 },
    ],
  } as unknown as SongView;

  function rampSetup() {
    api.setSongSpeedRamp.mockClear();
    const deps = {
      t: (key: string, options?: Record<string, unknown>) =>
        options && "from" in options ? `${key} ${options.from}→${options.to}` : key,
      songRef: { current: rampSong },
      setStatus: vi.fn(),
      runAction: async (work: () => Promise<void>) => work(),
      optimisticallyAppliedRevisionsRef: { current: new Set<number>() },
      refreshSongView: vi.fn(async () => undefined),
      applyPlaybackSnapshot: vi.fn(),
    };
    const menus = createTempoLaneMenus(() => deps as unknown as TimelineMenuDeps, vi.fn());
    const points = tempoEnvelopePoints(rampSong);
    return { menus, deps, points };
  }

  it("el arranque de la canción ofrece rampa hasta el siguiente punto de SU canción", async () => {
    const { menus, deps, points } = rampSetup();
    const start = points[0];
    expect(start.kind).toBe("regionStart");
    const item = menus.tempoLanePointMenu(start).find((action) => action.label.startsWith("transport.tempoLane.ramp"));
    expect(item?.label).toBe("transport.tempoLane.ramp 120→60");
    expect(item?.disabled).toBe(false);
    await item?.onSelect();
    expect(api.setSongSpeedRamp).toHaveBeenCalledWith({ regionId: "r" }, true);
    // Se refresca la vista como cualquier edición del carril (la rampa estira).
    expect(deps.refreshSongView).toHaveBeenCalledWith({ sync: true });
    expect(deps.optimisticallyAppliedRevisionsRef.current.has(7)).toBe(true);
  });

  it("el último punto de una canción hace rampa hasta el tempo de la siguiente", async () => {
    const { menus, points } = rampSetup();
    const last = points.find((point) => point.key === "p30")!;
    const item = menus.tempoLanePointMenu(last).find((action) => action.label.startsWith("transport.tempoLane.ramp"));
    expect(item?.label).toBe("transport.tempoLane.rampNextSong 60→90");
    expect(item?.disabled).toBe(false);
    await item?.onSelect();
    expect(api.setSongSpeedRamp).toHaveBeenCalledWith({ markerId: "p30" }, true);
  });

  it("el último punto de la última canción no tiene a dónde ir", () => {
    const { menus, points } = rampSetup();
    const item = menus.tempoLanePointMenu(points[points.length - 1]).find((action) => action.label.startsWith("transport.tempoLane.ramp"));
    expect(item?.label).toBe("transport.tempoLane.rampNoNext");
    expect(item?.disabled).toBe(true);
  });

  it("con la rampa puesta, el último tramo llega al tempo de la canción siguiente", () => {
    const ramped = {
      ...rampSong,
      tempoMarkers: [
        { id: "p30", startSeconds: 30, bpm: 60, sourceBpm: 120, ramp: true },
        { id: "o60", startSeconds: 60, bpm: 90 },
      ],
    } as unknown as SongView;
    const segment = tempoEnvelopeSegments(tempoEnvelopePoints(ramped)).find((item) => item.fromSeconds === 30);
    expect(segment).toEqual({ fromSeconds: 30, toSeconds: 60, fromBpm: 60, toBpm: 90 });
  });

  it("clic derecho sobre el tramo entre dos puntos: su rampa va primero", async () => {
    const { menus } = rampSetup();
    const items = menus.tempoLaneEmptyMenu(15);
    expect(items[0].label).toBe("transport.tempoLane.ramp 120→60");
    // Tras el último punto de la canción, la rampa va a la siguiente.
    expect(menus.tempoLaneEmptyMenu(45)[0].label).toBe("transport.tempoLane.rampNextSong 60→90");
  });

  it("canciones pegadas: la marca de arranque un pelo antes es de la canción siguiente", () => {
    // Caso real: «Digno» acaba en 373.3362500000003 y la marca de 98 de
    // «Gracia Sublime» está en 373.33625. No es el último punto de «Digno»
    // (el backend no la cuenta ahí y la rampa fallaba).
    const end = 373.3362500000003;
    const glued = {
      ...song,
      tempoMarkers: [
        { id: "final", startSeconds: 362.67, bpm: 67.5, sourceBpm: 67.5 },
        { id: "gracia", startSeconds: 373.33625, bpm: 98 },
        { id: "late", startSeconds: 647.76, bpm: 98, sourceBpm: 98 },
      ],
      regions: [
        { id: "digno", name: "Digno", startSeconds: 0, endSeconds: end, transposeSemitones: 0 },
        { id: "gracia", name: "Gracia", startSeconds: end, endSeconds: 658.64, transposeSemitones: 0 },
      ],
    } as unknown as SongView;
    const points = tempoEnvelopePoints(glued);
    expect(points.map((point) => [point.regionId, point.key])).toEqual([
      ["digno", "start:digno"],
      ["digno", "final"],
      ["gracia", "start:gracia"],
      ["gracia", "late"],
    ]);
    const { menus, deps } = rampSetup();
    deps.songRef.current = glued;
    // Su rampa es la de «hasta la siguiente canción», de 67.5 a 98.
    const item = menus.tempoLanePointMenu(points[1]).find((action) => action.label.startsWith("transport.tempoLane.ramp"));
    expect(item?.label).toBe("transport.tempoLane.rampNextSong 67.5→98");
  });

  it("si el backend rechaza la rampa, su error no se tapa con «rampa puesta»", async () => {
    const { menus, deps, points } = rampSetup();
    api.setSongSpeedRamp.mockRejectedValueOnce(new Error("a tempo ramp needs a next point in the same song"));
    deps.runAction = async (work: () => Promise<void>) => {
      try {
        await work();
      } catch (error) {
        deps.setStatus(`error: ${(error as Error).message}`);
      }
    };
    const item = menus.tempoLanePointMenu(points[0]).find((action) => action.label.startsWith("transport.tempoLane.ramp"));
    await item?.onSelect();
    expect(deps.setStatus).toHaveBeenCalledTimes(1);
    expect(deps.setStatus).toHaveBeenLastCalledWith(expect.stringMatching(/^error:/));
  });
});
