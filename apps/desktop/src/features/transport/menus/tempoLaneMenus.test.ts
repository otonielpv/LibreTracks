import { describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { createTempoLaneMenus } from "./tempoLaneMenus";
import type { TimelineMenuDeps } from "./timelineMenus";

vi.mock("../desktopApi", () => ({}));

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
