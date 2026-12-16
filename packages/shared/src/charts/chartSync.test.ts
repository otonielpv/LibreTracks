import { describe, expect, it } from "vitest";

import type { SectionMarkerSummary } from "../models";

import { parseChordPro } from "./chordChart";
import {
  advancePlayHistory,
  autoLinkChart,
  buildPerformanceBlocks,
  formatLineTime,
  moveLineStart,
  parseLineTime,
  remapChartLinks,
  PLAY_HISTORY_LIMIT,
  type PlayHistory,
  chartLinkFor,
  chartMarkersForRegion,
  applyLineRecording,
  lineStartSeconds,
  recordLineTap,
  chartLinkLeadBeats,
  withChartLinkLead,
  resolveChartPlayback,
} from "./chartSync";

const doc = parseChordPro(
  [
    "{section: Intro}", "[C] [F]",
    "{section: Verso 1}", "uno", "dos", "tres", "cuatro",
    "{section: Coro 1}", "coro a", "coro b",
    "{section: Instrumental}", "[C]",
    "{section: Verso 2}", "cinco", "seis",
    "{section: Coro 2}", "coro c", "coro d",
    "{section: Puente}", "puente",
  ].join("\n"),
);

function marker(
  id: string,
  startSeconds: number,
  kind: SectionMarkerSummary["kind"],
  extra: Partial<SectionMarkerSummary> = {},
): SectionMarkerSummary {
  return { id, name: id, startSeconds, kind, ...extra };
}

describe("auto-linking markers to the sheet", () => {
  it("pairs by meaning and order, reusing the last section the sheet writes out", () => {
    const links = autoLinkChart(doc, [
      marker("intro", 0, "intro"),
      marker("v1", 8, "verse"),
      marker("c1", 24, "chorus"),
      marker("v2", 40, "verse"),
      marker("c2", 56, "chorus"),
      marker("c3", 72, "chorus"),
      marker("end", 90, "ending"),
    ]);
    expect(links).toEqual([
      { markerId: "intro", section: 0 },
      { markerId: "v1", section: 1 },
      { markerId: "c1", section: 2 },
      { markerId: "v2", section: 4 },
      { markerId: "c2", section: 5 },
      { markerId: "c3", section: 5 },
    ]);
  });

  it("reads along: a chorus after the instrumental gets the chorus written after it", () => {
    // The sheet writes each part once, in order, with the last chorus in a
    // new key; the song repeats parts and goes back to the intro.
    const sheet = parseChordPro(
      ["{section: Intro}", "[B]", "{section: Verso}", "a", "{section: Coro}", "b",
        "{section: Solo}", "[Bm]", "{section: Inter}", "[Bm]", "{section: Coro}", "[C#m]c"].join("\n"),
    );
    const song = [
      marker("i1", 0, "intro"), marker("v1", 1, "verse", { variant: 2 }), marker("c1", 2, "chorus"),
      marker("i2", 3, "intro"), marker("v2", 4, "verse", { variant: 2 }), marker("c2", 5, "chorus"),
      marker("solo", 6, "solo"), marker("inst", 7, "instrumental"), marker("c3", 8, "chorus"),
      marker("i3", 9, "intro"), marker("end", 10, "ending"),
    ];
    expect(autoLinkChart(sheet, song).map((link) => `${link.markerId}:${link.section}`)).toEqual([
      "i1:0", "v1:1", "c1:2", "i2:0", "v2:1", "c2:2", "solo:3", "inst:4", "c3:5", "i3:0",
    ]);
  });

  it("uses the marker's number when it has one, and understands custom names", () => {
    const links = autoLinkChart(doc, [
      marker("v2", 0, "verse", { variant: 2 }),
      marker("custom", 10, "custom", { name: "Puente" }),
    ]);
    expect(links).toEqual([
      { markerId: "v2", section: 4 },
      { markerId: "custom", section: 6 },
    ]);
  });

  it("pairs in order when nothing can be matched by meaning", () => {
    const plain = parseChordPro("primera\n{section: Algo}\nsegunda");
    const links = autoLinkChart(plain, [marker("a", 0, "custom"), marker("b", 5, "custom"), marker("c", 9, "custom")]);
    expect(links).toEqual([
      { markerId: "a", section: 0 },
      { markerId: "b", section: 1 },
    ]);
  });

  it("ignores arrangement repeats: they share their original's link", () => {
    const links = autoLinkChart(doc, [marker("c1", 0, "chorus"), marker("c1~2", 10, "chorus")]);
    expect(links).toEqual([{ markerId: "c1", section: 2 }]);
    expect(chartLinkFor(links, "c1~2")?.section).toBe(2);
  });
});

describe("which line is playing", () => {
  const markers = [marker("v1", 10, "verse"), marker("inst", 26, "instrumental"), marker("c1", 30, "chorus")];
  const links = [
    { markerId: "v1", section: 1 },
    { markerId: "c1", section: 2, lineBeats: [0, 6] },
  ];
  // 120 BPM: half a second per beat.
  const at = (seconds: number) => resolveChartPlayback(doc, links, markers, 40, seconds, () => 0.5);

  it("spreads unrecorded lines evenly over the section", () => {
    // Verse: 16 s, 4 lines → a line every 4 s.
    expect(at(10)).toMatchObject({ section: 1, line: 0, nextSection: null });
    expect(at(14.1)).toMatchObject({ section: 1, line: 1 });
    expect(at(25.9)).toMatchObject({ section: 1, line: 3 });
  });

  it("uses recorded beats", () => {
    expect(at(32.9)).toMatchObject({ section: 2, line: 0 });
    expect(at(33)).toMatchObject({ section: 2, line: 1 });
  });

  it("keeps the last lyrics without a current line through an unlinked part", () => {
    expect(at(27)).toMatchObject({ markerId: "inst", section: 1, line: null, nextSection: 2 });
  });

  it("shows nothing before the first section marker", () => {
    expect(at(5)).toMatchObject({ markerId: null, section: null });
  });

  it("splits what is left after the recorded lines", () => {
    // Line 1 was recorded at 4 s; it and the two after share the other 16 s.
    const starts = lineStartSeconds(4, 20, 0.5, [0, 8]);
    expect(starts.slice(0, 2)).toEqual([0, 4]);
    expect(starts[2]).toBeCloseTo(4 + 16 / 3);
    expect(starts[3]).toBeCloseTo(4 + 32 / 3);
    expect(lineStartSeconds(2, 10, 0.5, [])).toEqual([0, 5]);
    expect(lineStartSeconds(0, 10, 0.5, [])).toEqual([]);
  });
});

it("only section markers of the song move the lyrics", () => {
  const region = { id: "s", name: "s", startSeconds: 0, endSeconds: 30 } as never;
  const markers = [marker("b", 20, "chorus"), marker("a", 0, "verse"), marker("cue", 5, "build"), marker("x", 40, "verse")];
  expect(chartMarkersForRegion(markers, region).map((m) => m.id)).toEqual(["a", "b"]);
});

describe("recording line times", () => {
  it("starts each section at beat 0 and appends taps in order", () => {
    let recording = recordLineTap(new Map(), "c1~2", 4, 3);
    recording = recordLineTap(recording, "c1", 3, 3); // backwards: ignored
    recording = recordLineTap(recording, "c1", 8.004, 3);
    recording = recordLineTap(recording, "c1", 12, 3); // more taps than lines
    expect(recording.get("c1")).toEqual([0, 4, 8]);
  });

  it("writes the recording into the links it belongs to", () => {
    const links = [
      { markerId: "v1", section: 1 },
      { markerId: "c1", section: 2, lineBeats: [0, 2] },
    ];
    const recording = new Map([["c1", [0, 6]], ["ghost", [0, 1]]]);
    expect(applyLineRecording(links, recording)).toEqual([
      { markerId: "v1", section: 1 },
      { markerId: "c1", section: 2, lineBeats: [0, 6] },
    ]);
  });
});

describe("lyrics in playing order", () => {
  const markers = [
    marker("intro", 0, "intro", { name: "Intro" }),
    marker("verse", 8, "verse", { name: "Estrofa" }),
    marker("chorus", 24, "chorus", { name: "Coro" }),
    marker("intro~2", 40, "intro", { name: "Intro" }),
    marker("end", 48, "ending", { name: "Final" }),
  ];
  const links = [
    { markerId: "intro", section: 0 },
    { markerId: "verse", section: 1 },
    { markerId: "chorus", section: 2 },
  ];
  const play = (...ids: string[]) => ids.reduce<PlayHistory>((history, id) => advancePlayHistory(history, id), []);
  const labels = (result: { blocks: { label: string; queued: boolean }[] }) =>
    result.blocks.map((b) => `${b.queued ? "→" : ""}${b.label}`);

  it("before the song starts, shows it in timeline order", () => {
    const result = buildPerformanceBlocks(doc, links, markers, [], null);
    expect(result.current).toBe(-1);
    expect(labels(result)).toEqual(["Intro", "Estrofa", "Coro", "Intro", "Final"]);
  });

  it("follows the timeline, so the intro that comes back sits below the chorus", () => {
    const result = buildPerformanceBlocks(doc, links, markers, play("intro", "verse", "chorus"), null);
    expect(result.blocks.map((b) => [b.label, b.section])).toEqual([
      ["Intro", 0],
      ["Estrofa", 1],
      ["Coro", 2],
      ["Intro", 0],
      // A part the sheet has no words for keeps its place, without lines.
      ["Final", null],
    ]);
    expect(result.current).toBe(2);
    expect(new Set(result.blocks.map((b) => b.key)).size).toBe(result.blocks.length);
  });

  it("puts a scheduled jump right after the block playing", () => {
    const result = buildPerformanceBlocks(doc, links, markers, play("intro", "verse", "chorus"), "verse");
    expect(labels(result)).toEqual(["Intro", "Estrofa", "Coro", "→Estrofa", "→Coro", "→Intro", "→Final"]);
  });

  it("once the jump lands, the song goes on below it: the preview becomes the current block", () => {
    const before = buildPerformanceBlocks(doc, links, markers, play("intro", "verse", "chorus"), "verse");
    const after = buildPerformanceBlocks(doc, links, markers, play("intro", "verse", "chorus", "verse"), null);
    // Above it, the song before the target on the timeline: no history.
    expect(labels(after)).toEqual(["Intro", "Estrofa", "Coro", "Intro", "Final"]);
    expect(after.current).toBe(1);
    // The preview and the block it becomes are the same element.
    expect(after.blocks[after.current].key).toBe(before.blocks[3].key);
  });

  it("while a vamp loops the part playing, it comes next again (not the next part), and becomes current in place", () => {
    const looping = buildPerformanceBlocks(doc, links, markers, play("intro", "verse"), null, true);
    // Plain continuation, not a scheduled jump: nothing is marked queued.
    expect(labels(looping)).toEqual(["Intro", "Estrofa", "Estrofa", "Coro", "Intro", "Final"]);
    // The repeat is marked as the loop's (the lyrics badge it), only that one.
    expect(looping.blocks.map((b) => Boolean(b.looped))).toEqual([false, false, true, false, false, false]);
    const history = play("intro", "verse");
    const wrapped = buildPerformanceBlocks(doc, links, markers, advancePlayHistory(history, "verse", true), null, true);
    expect(wrapped.current).toBe(1);
    expect(labels(wrapped)).toEqual(["Intro", "Estrofa", "Estrofa", "Coro", "Intro", "Final"]);
    expect(wrapped.blocks[1].key).toBe(looping.blocks[2].key);
  });

  it("keeps only the last parts played above the current one", () => {
    let history: PlayHistory = [];
    for (let round = 0; round < PLAY_HISTORY_LIMIT; round += 1) {
      history = advancePlayHistory(history, "verse");
      history = advancePlayHistory(history, "chorus");
    }
    expect(history).toHaveLength(PLAY_HISTORY_LIMIT + 1);
    expect(advancePlayHistory(history, "chorus")).toBe(history);
    expect(advancePlayHistory(history, null)).toBe(history);
  });

  it("shows the parts before the oldest one remembered, so the whole song can be scrolled", () => {
    // Playback started at the chorus: the intro and verse still show above it.
    const started = buildPerformanceBlocks(doc, links, markers, play("chorus"), null);
    expect(labels(started)).toEqual(["Intro", "Estrofa", "Coro", "Intro", "Final"]);
    expect(started.current).toBe(2);
    expect(started.blocks.slice(0, 2).every((b) => !b.queued)).toBe(true);
    // Further on, the lead stays above what was played.
    const late = buildPerformanceBlocks(doc, links, markers, play("chorus", "intro~2"), null);
    expect(labels(late)).toEqual(["Intro", "Estrofa", "Coro", "Intro", "Final"]);
    expect(late.current).toBe(3);
    expect(new Set(late.blocks.map((b) => b.key)).size).toBe(late.blocks.length);
  });

  it("going back from the chorus to the intro shows only what is before the intro", () => {
    const back = buildPerformanceBlocks(doc, links, markers, advancePlayHistory(play("intro", "verse", "chorus"), "intro", true), null);
    expect(labels(back)).toEqual(["Intro", "Estrofa", "Coro", "Intro", "Final"]);
    expect(back.current).toBe(0);
  });

  it("ignores a jump to another song", () => {
    const result = buildPerformanceBlocks(doc, links, markers, play("verse"), "other-song");
    expect(result.blocks.some((b) => b.queued)).toBe(false);
  });
});

describe("line change times in the editor", () => {
  it("formats and reads m:ss.d", () => {
    expect(formatLineTime(0)).toBe("0:00.0");
    expect(formatLineTime(72.55)).toBe("1:12.6");
    expect(formatLineTime(59.96)).toBe("1:00.0");
    expect(parseLineTime("1:12.5")).toBe(72.5);
    expect(parseLineTime("1:12,5")).toBe(72.5);
    expect(parseLineTime("12")).toBe(12);
    expect(parseLineTime("0:75")).toBeNull();
    expect(parseLineTime("abc")).toBeNull();
  });

  it("moves a line without crossing its neighbours, and never the first", () => {
    const starts = [0, 4, 8, 12];
    expect(moveLineStart(starts, 2, 6, 16)).toEqual([0, 4, 6, 12]);
    expect(moveLineStart(starts, 2, 2, 16)[2]).toBeCloseTo(4.1);
    expect(moveLineStart(starts, 3, 99, 16)[3]).toBeCloseTo(15.9);
    expect(moveLineStart(starts, 0, 3, 16)).toEqual(starts);
  });
});

describe("remapChartLinks", () => {
  const before = parseChordPro("{section: Verso 1}\nuno\n{section: Coro}\na\n{section: Puente}\nb");
  const links = [
    { markerId: "v", section: 0 },
    { markerId: "c", section: 1, lineBeats: [0, 4] },
    { markerId: "p", section: 2 },
  ];

  it("leaves the links alone when the sections did not change", () => {
    const after = parseChordPro("{section: Verso 1}\nuno cambiado\n{section: Coro}\na\n{section: Puente}\nb");
    expect(remapChartLinks(before, after, links)).toEqual(links);
  });

  it("keeps each marker on its section when a copied chorus is pasted in the middle", () => {
    const after = parseChordPro(
      "{section: Verso 1}\nuno\n{section: Coro}\na\n{section: Coro}\na\n{section: Puente}\nb",
    );
    expect(remapChartLinks(before, after, links)).toEqual([
      { markerId: "v", section: 0 },
      // Still the first chorus, with its recorded times.
      { markerId: "c", section: 1, lineBeats: [0, 4] },
      { markerId: "p", section: 3 },
    ]);
  });

  it("keeps the position of a renamed section and drops links past the end", () => {
    const after = parseChordPro("{section: Verso 1}\nuno\n{section: Estribillo}\na");
    expect(remapChartLinks(before, after, links)).toEqual([
      { markerId: "v", section: 0 },
      { markerId: "c", section: 1, lineBeats: [0, 4] },
    ]);
  });
});

describe("a section sung twice inside one marker", () => {
  const sheet = parseChordPro("{section: Coro}\nuno\ndos");
  const song = [marker("c", 0, "chorus")];
  // 8 s marker, two passes: a line every 2 s, starting again at 4 s.
  const at = (seconds: number, repeat?: number) =>
    resolveChartPlayback(sheet, [{ markerId: "c", section: 0, ...(repeat ? { repeat } : {}) }], song, 8, seconds, () => 0.5);

  it("runs the lines once per pass", () => {
    expect(at(1, 2)).toMatchObject({ line: 0, pass: 0, passes: 2 });
    expect(at(2.5, 2)).toMatchObject({ line: 1, pass: 0 });
    expect(at(4.5, 2)).toMatchObject({ line: 0, pass: 1 });
    expect(at(7, 2)).toMatchObject({ line: 1, pass: 1 });
  });

  it("is the usual spread without it", () => {
    expect(at(4.5)).toMatchObject({ line: 1 });
    expect(at(4.5).passes).toBeUndefined();
  });
});

describe("a song without section markers", () => {
  it("shows one block per sheet section, in order, none current", () => {
    const doc = parseChordPro(["{section: Verso}", "Uno", "{section: Coro}", "Dos", "{section: Puente}", "Tres"].join("\n"));
    const { blocks, current } = buildPerformanceBlocks(doc, [], [], [], null);
    expect(blocks.map((block) => [block.label, block.section])).toEqual([
      ["Verso", 0],
      ["Coro", 1],
      ["Puente", 2],
    ]);
    expect(current).toBe(-1);
  });
});

describe("a section whose singing starts before its marker (pickup)", () => {
  const sheet = parseChordPro("{section: Verso}\nuno\ndos\n{section: Coro}\ncoro a\ncoro b");
  const song = [marker("v", 8, "verse"), marker("c", 16, "chorus")];
  // 0.5 s per beat: 2 beats = 1 s early.
  const at = (seconds: number, leadBeats?: number) =>
    resolveChartPlayback(
      sheet,
      [
        { markerId: "v", section: 0, ...(leadBeats ? { leadBeats } : {}) },
        { markerId: "c", section: 1, ...(leadBeats ? { leadBeats } : {}) },
      ],
      song,
      24,
      seconds,
      () => 0.5,
    );

  it("changes on the marker without a lead", () => {
    expect(at(7.5)).toMatchObject({ markerId: null });
    expect(at(15.5)).toMatchObject({ markerId: "v", section: 0 });
  });

  it("shows the section, first line, before the marker with a lead", () => {
    expect(at(6.9, 2)).toMatchObject({ markerId: null });
    expect(at(7.1, 2)).toMatchObject({ markerId: "v", section: 0, line: 0 });
    expect(at(14.9, 2)).toMatchObject({ markerId: "v" });
    expect(at(15.1, 2)).toMatchObject({ markerId: "c", section: 1, line: 0 });
  });

  it("never reaches before the previous marker", () => {
    // The chorus lead (clamped to 8 s) cannot take over while the verse plays.
    expect(at(7.9, 100)).toMatchObject({ markerId: "v" });
    expect(at(8.1, 100)).toMatchObject({ markerId: "c" });
  });

  it("the helpers write and read the lead", () => {
    const links = withChartLinkLead([{ markerId: "v", section: 0 }], "v~2", 2);
    expect(links[0].leadBeats).toBe(2);
    expect(chartLinkLeadBeats(links[0])).toBe(2);
    expect(withChartLinkLead(links, "v", 0)[0]).not.toHaveProperty("leadBeats");
    expect(chartLinkLeadBeats({ markerId: "v", section: 0, leadBeats: -3 })).toBe(0);
  });
});

// Plan crossfade, paso 08 (D9): la letra sigue el mapa de marcas de la sesión.
// En un crossfade la entrante empieza antes de que acabe la saliente: su primera
// marca (b1, en `B.start`) manda desde ahí, sin esperar al final de A.
describe("lyrics across a crossfade window", () => {
  const sheet = parseChordPro("{section: A1}\nuno\n{section: A2}\ndos\n{section: B1}\ntres\n{section: B2}\ncuatro");
  // A: 0–40 con marcas en 0 y 20; ventana de 4 s: B empieza en 36.
  const song = [
    marker("a1", 0, "verse"),
    marker("a2", 20, "chorus"),
    marker("b1", 36, "verse"),
    marker("b2", 60, "chorus"),
  ];
  const links = (leadBeats?: number) => [
    { markerId: "a1", section: 0 },
    { markerId: "a2", section: 1 },
    { markerId: "b1", section: 2, ...(leadBeats ? { leadBeats } : {}) },
    { markerId: "b2", section: 3 },
  ];
  const at = (seconds: number, leadBeats?: number) =>
    resolveChartPlayback(sheet, links(leadBeats), song, 80, seconds, () => 0.5);

  it("is A until B.start and B from B.start, inside the window", () => {
    expect(at(35.9)).toMatchObject({ markerId: "a2", section: 1 });
    expect(at(36.0)).toMatchObject({ markerId: "b1", section: 2 });
    expect(at(39.0)).toMatchObject({ markerId: "b1", section: 2 }); // aún suena A (hasta 40)
  });

  it("a lead on B's first section never reaches before the previous marker", () => {
    // 2 beats = 1 s: toma el mando en 35.
    expect(at(34.9, 2)).toMatchObject({ markerId: "a2" });
    expect(at(35.1, 2)).toMatchObject({ markerId: "b1", line: 0 });
    // Un adelanto enorme está acotado (8 s) y nunca pasa de la marca anterior (20 s).
    expect(at(27.9, 400)).toMatchObject({ markerId: "a2" });
    expect(at(28.1, 400)).toMatchObject({ markerId: "b1" });
    expect(at(19.9, 400)).toMatchObject({ markerId: "a1" });
  });
});

describe("a pickup before a jump lands", () => {
  const sheet = parseChordPro("{section: Verso}\nuno\n{section: Coro}\ncoro a\ncoro b\n{section: Puente}\ncanto otra vez");
  const song = [marker("v", 0, "verse"), marker("c", 8, "chorus"), marker("p", 16, "bridge")];
  const links = [
    { markerId: "v", section: 0 },
    { markerId: "c", section: 1 },
    { markerId: "p", section: 2, leadBeats: 2 },
  ];
  // 0.5 s per beat: the bridge shows 1 s before the jump at 12 s.
  const at = (seconds: number) =>
    resolveChartPlayback(sheet, links, song, 24, seconds, () => 0.5, { markerId: "p", atSeconds: 12 });

  it("keeps the part playing until the lead", () => {
    expect(at(10.9)).toMatchObject({ markerId: "c" });
  });

  it("shows the target's first line during the lead, wherever it is on the timeline", () => {
    expect(at(11.1)).toMatchObject({ markerId: "p", section: 2, line: 0 });
  });

  it("does nothing without a lead", () => {
    const plain = resolveChartPlayback(sheet, links, song, 24, 11.1, () => 0.5, { markerId: "c", atSeconds: 12 });
    expect(plain).toMatchObject({ markerId: "c" });
  });
});
