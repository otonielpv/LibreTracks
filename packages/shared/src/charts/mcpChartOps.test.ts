import { describe, expect, it } from "vitest";

import type { SectionMarkerSummary, SongChart } from "../models";

import { parseChordPro, serializeChordPro, transposeChart } from "./chordChart";
import { chartLineProblems, runChartOp } from "./mcpChartOps";

const marker = (id: string, name: string, kind: SectionMarkerSummary["kind"], variant: number | null, startSeconds: number): SectionMarkerSummary => ({
  id,
  name,
  startSeconds,
  digit: null,
  kind,
  variant,
});

const TEXT = [
  "{title: Demo}",
  "{key: G}",
  "[Verse 1]",
  "[G]Amazing [C]grace how [D]sweet",
  "[Chorus]",
  "[Em]Sing it [D/F#]out",
  "[Bridge]",
  "[Cmaj7]Hold [Dsus4]on",
].join("\n");

const chart: SongChart = { text: TEXT, links: [] };
const markers = [
  marker("m1", "Verso 1", "verse", 1, 10),
  marker("m2", "Coro", "chorus", null, 30),
  marker("m3", "Puente", "bridge", null, 50),
];
const linked: SongChart = {
  text: TEXT,
  links: [
    { markerId: "m1", section: 0 },
    { markerId: "m2", section: 1 },
    { markerId: "m3", section: 2 },
  ],
};

describe("mcp chart ops", () => {
  // C1: only the asked part changes, the rest is byte for byte the same.
  it("rewrites one section and leaves every other byte alone", () => {
    const out = runChartOp("set_part", { chart: linked, markers, markerId: "m2", plain: "[Am]New words [C]here" }) as { chart: SongChart };
    const before = TEXT.split("\n");
    const after = out.chart.text.split("\n");
    expect(after[0]).toBe(before[0]);
    expect(after[1]).toBe(before[1]);
    expect(after[2]).toBe(before[2]);
    expect(after[3]).toBe(before[3]);
    expect(after[4]).toBe(before[4]);
    expect(after[5]).toContain("New words");
    expect(after.slice(6)).toEqual(before.slice(6));
  });

  // C2
  it("names the lines that hold an invalid chord and saves nothing", () => {
    const bad = "[Verse]\n[Zz9]hello\nworld [C\n[]x";
    const problems = chartLineProblems(bad);
    expect(problems.map((p) => p.line)).toEqual([2, 3, 4]);
    expect(problems[0].problem).toContain("Zz9");
    const out = runChartOp("set_part", { chart: linked, markers, markerId: "m2", plain: "[Zz9]nope" }) as { problems: unknown[]; chart?: unknown };
    expect(out.problems).toHaveLength(1);
    expect(out.chart).toBeUndefined();
    expect(chartLineProblems(TEXT)).toEqual([]);
  });

  // C3
  it("matches Chorus to the Coro marker and lists the bridge as without a marker, inventing none", () => {
    const out = runChartOp("fit", { chart, markers: markers.slice(0, 2) }) as { chart: SongChart; report: { matched: Array<{ marker: string; section: string }>; sectionsNoMarkerShows: string[] } };
    expect(out.report.matched.some((row) => row.marker === "Coro" && /chorus/i.test(row.section))).toBe(true);
    expect(out.report.sectionsNoMarkerShows.some((label) => /bridge/i.test(label))).toBe(true);
    expect(out.chart.links.every((link) => markers.slice(0, 2).some((m) => m.id === link.markerId))).toBe(true);
  });

  // C4
  it("transposes like the editor, bass notes, sus and maj7 included", () => {
    const out = runChartOp("transpose", { chart, markers, semitones: 2, flats: false }) as { chart: SongChart };
    expect(out.chart.text).toContain("[F#m]Sing it [E/G#]out");
    expect(out.chart.text).toContain("[Dmaj7]Hold [Esus4]on");
    expect(out.chart.text).toBe(serializeChordPro(transposeChart(parseChordPro(TEXT), 2, false)));
    expect(() => runChartOp("transpose", { chart, markers, semitones: 40 })).toThrow();
  });

  // C5: an arrangement repeat (`id~n`) never takes the edit of its original.
  it("edits the right part when the song has arrangement repeats", () => {
    const withRepeat = [...markers, marker("m2~2", "Coro", "chorus", null, 70), marker("m2~3", "Coro", "chorus", null, 90)];
    const out = runChartOp("set_part", { chart: linked, markers: withRepeat, markerId: "m2", plain: "[C]Only here" }) as { chart: SongChart };
    expect(out.chart.text.split("\n").filter((row) => row.includes("Only here"))).toHaveLength(1);
  });

  it("reads the parts of a song for the assistant", () => {
    const out = runChartOp("parts", { chart, markers }) as { parts: Array<{ label: string; plain: string }>; sections: string[] };
    expect(out.sections).toHaveLength(3);
    expect(out.parts[0].label).toBe("Verso 1");
  });
});
