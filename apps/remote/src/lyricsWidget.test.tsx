import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SongChart, SongRegionSummary, SongView } from "@libretracks/shared/models";

import { LyricsWidget, lyricsRegionAt } from "./lyricsWidget";

const TEXT = [
  "{section: Verso 1}",
  "[C]Primera línea",
  "[F]Segunda línea",
  "{section: Coro 1}",
  "[G]Coro uno",
].join("\n");

function region(id: string, start: number, end: number, chart: SongChart | null, transpose = 0): SongRegionSummary {
  return {
    id,
    name: id,
    startSeconds: start,
    endSeconds: end,
    transposeSemitones: transpose,
    key: "C",
    warpEnabled: false,
    warpSourceBpm: null,
    master: { gain: 1 },
    compactColumnWidthRem: null,
    chart,
  };
}

const chart: SongChart = {
  text: TEXT,
  links: [
    { markerId: "verse", section: 0 },
    { markerId: "chorus", section: 1 },
  ],
};

function songView(regions: SongRegionSummary[]): SongView {
  return {
    id: "session",
    title: "Session",
    bpm: 120,
    timeSignature: "4/4",
    durationSeconds: 80,
    tempoMarkers: [],
    timeSignatureMarkers: [],
    regions,
    sectionMarkers: [
      { id: "verse", name: "Estrofa", startSeconds: 0, kind: "verse" },
      { id: "chorus", name: "Estribillo", startSeconds: 20, kind: "chorus" },
    ],
    clips: [],
    tracks: [],
    projectRevision: 1,
  } as SongView;
}

const currentLines = (container: HTMLElement) =>
  [...container.querySelectorAll(".lyrics-line.is-current .lyrics-text")].map((node) => node.textContent);

describe("LyricsWidget", () => {
  beforeEach(() => {
    window.localStorage.clear();
    HTMLElement.prototype.scrollTo = vi.fn() as never;
  });

  it("follows the song playing, line by line, in its key", () => {
    // Verse: 20 s and two lines → the second starts at 10 s.
    const { container } = render(
      <LyricsWidget
        songView={songView([region("song", 0, 40, chart, 2)])}
        getPositionSeconds={() => 12}
        pendingMarkerId={null}
      />,
    );
    expect(currentLines(container)).toEqual(["Segunda línea"]);
    const chords = [...container.querySelectorAll(".lyrics-chord")].map((node) => node.textContent);
    expect(chords.slice(0, 2)).toEqual(["D", "G"]);
    expect(container.querySelector(".lyrics-block.is-current .lyrics-block-label")?.textContent).toBe("Estrofa");
  });

  it("spells each part in the key it sounds in when the song modulates", () => {
    // In C, +2 sounds in D (sharps); the chorus modulates to Eb, +2 = F (flats).
    const modulating: SongChart = {
      text: ["{section: Verso}", "[F#]Verso", "{section: Coro}", "[Ab]Coro"].join("\n"),
      links: chart.links,
    };
    const target = {
      ...region("song", 0, 40, modulating, 2),
      keyChanges: [{ id: "up", startSeconds: 20, key: "D#" }],
    };
    const { container } = render(
      <LyricsWidget songView={songView([target])} getPositionSeconds={() => 0} pendingMarkerId={null} />,
    );
    const chords = [...container.querySelectorAll(".lyrics-chord")].map((node) => node.textContent);
    expect(chords).toEqual(["G#", "Bb"]);
  });

  it("shows a scheduled jump right after the part playing", () => {
    const { container } = render(
      <LyricsWidget
        songView={songView([region("song", 0, 40, chart)])}
        getPositionSeconds={() => 25}
        pendingMarkerId="verse"
      />,
    );
    const queued = [...container.querySelectorAll(".lyrics-block.is-queued .lyrics-block-label")].map((node) => node.textContent);
    expect(queued[0]).toContain("Estrofa");
  });

  it("says so when the song has no lyrics", () => {
    render(
      <LyricsWidget
        songView={songView([region("song", 0, 40, null)])}
        getPositionSeconds={() => 0}
        pendingMarkerId={null}
      />,
    );
    expect(screen.queryByTestId("lyrics-scroller")).toBeNull();
    expect(document.querySelector(".lyrics-empty")).not.toBeNull();
  });

  it("follows the song playing, else the next one", () => {
    const regions = [region("b", 50, 80, null), region("a", 0, 40, null)];
    expect(lyricsRegionAt(regions, 10)?.id).toBe("a");
    expect(lyricsRegionAt(regions, 45)?.id).toBe("b");
  });

  it("without section markers shows the whole sheet and says how to follow it", () => {
    const view = { ...songView([region("song", 0, 40, chart)]), sectionMarkers: [] } as SongView;
    const { container } = render(<LyricsWidget songView={view} getPositionSeconds={() => 12} pendingMarkerId={null} />);
    expect([...container.querySelectorAll(".lyrics-block-label")].map((node) => node.textContent)).toEqual(["Verso 1", "Coro 1"]);
    expect(container.querySelector(".lyrics-block.is-current")).toBeNull();
    expect(container.querySelector(".lyrics-hint")?.textContent).toMatch(/marca|marker/i);
  });

  it("uses the song's own follow: a whole section highlights all its lines", () => {
    const followed: SongChart = { ...chart, follow: { focus: "section" } };
    const { container } = render(
      <LyricsWidget songView={songView([region("song", 0, 40, followed)])} getPositionSeconds={() => 12} pendingMarkerId={null} />,
    );
    expect(currentLines(container)).toEqual(["Primera línea", "Segunda línea"]);
  });

  it("without the song's own, uses the widget's follow (stored on this device)", () => {
    window.localStorage.setItem("libretracks.remote.lyrics.follow", "2");
    const { container } = render(
      <LyricsWidget songView={songView([region("song", 0, 40, chart)])} getPositionSeconds={() => 2} pendingMarkerId={null} />,
    );
    expect(currentLines(container)).toEqual(["Primera línea", "Segunda línea"]);
    expect(screen.getByRole("button", { name: /Follow|Seguimiento/ }).textContent).toMatch(/2/);
  });

  const chordsOf = (container: HTMLElement) =>
    [...container.querySelectorAll(".lyrics-chord")].map((node) => node.textContent);
  const show = (target: SongRegionSummary) =>
    render(<LyricsWidget songView={songView([target])} getPositionSeconds={() => 0} pendingMarkerId={null} />);

  it("a pitch change in the middle of the song moves the chords of that part", () => {
    const target = {
      ...region("song", 0, 40, chart),
      pitchChanges: [{ id: "up", startSeconds: 20, semitones: 2 }],
    } as SongRegionSummary;
    expect(chordsOf(show(target).container)).toEqual(["C", "F", "A"]);
  });

  it("with a capo shows the shapes to play, for this song and on this device", () => {
    // Written in C, +2: sounds in D. Capo 2 → C shapes again.
    const first = show(region("song", 0, 40, chart, 2));
    expect(chordsOf(first.container)).toEqual(["D", "G", "A"]);
    fireEvent.click(screen.getByRole("button", { name: "Capo" }));
    fireEvent.click(screen.getByRole("button", { name: "Capo +" }));
    fireEvent.click(screen.getByRole("button", { name: "Capo +" }));
    expect(chordsOf(first.container)).toEqual(["C", "F", "G"]);
    expect(screen.getByRole("dialog").textContent).toMatch(/ D .* C/);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    first.unmount();

    const again = show(region("song", 0, 40, chart, 2));
    expect(chordsOf(again.container)).toEqual(["C", "F", "G"]);
    expect(screen.getByRole("button", { name: "Capo 2" })).toBeTruthy();
    again.unmount();
    expect(chordsOf(show(region("other", 0, 40, chart, 2)).container)).toEqual(["D", "G", "A"]);
  });

  it("changes fonts and chord colour, remembers them and goes back", () => {
    const first = show(region("song", 0, 40, chart));
    fireEvent.click(screen.getByRole("button", { name: /Lyrics style|Estilo de la letra/ }));
    fireEvent.click(screen.getByRole("radio", { name: "#5c9dff" }));
    fireEvent.click(screen.getAllByRole("radio", { name: "Serif" })[0]);
    first.unmount();

    const { container } = show(region("song", 0, 40, chart));
    const vars = (container.querySelector(".lyrics-widget") as HTMLElement).style;
    expect(vars.getPropertyValue("--lt-chart-chord-color")).toBe("#5c9dff");
    expect(vars.getPropertyValue("--lt-chart-lyric-font")).toContain("Georgia");
    fireEvent.click(screen.getByRole("button", { name: /Lyrics style|Estilo de la letra/ }));
    fireEvent.click(screen.getByRole("button", { name: /Default style|Estilo por defecto/ }));
    expect(vars.getPropertyValue("--lt-chart-chord-color")).toBe("");
  });

  it("draws a rhythm line beat by beat, with this musician's capo", () => {
    window.localStorage.setItem(
      "libretracks.remote.lyrics.personalChords",
      JSON.stringify({ accidentals: "auto", bySong: { song: { capo: 2, transpose: 0 } } }),
    );
    const rhythm = { ...chart, text: "{section: Intro}\n[D] / / / | [A] / [G] / |\n{section: Coro}\n[D]Coro" };
    const { container } = show(region("song", 0, 40, rhythm));
    const cells = [...container.querySelector(".lyrics-rhythm")!.children].map((cell) => cell.textContent);
    expect(cells).toEqual(["C", "/", "/", "/", "|", "G", "/", "F", "/", "|"]);
  });
});
