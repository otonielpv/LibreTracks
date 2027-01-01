import { markerCategory, type SectionMarkerSummary, type SongChart } from "../models";

import { parseChordPro, type ChartSection } from "./chordChart";

/**
 * A song's lyrics against the slides of a projection program, by what they
 * say: for presentations whose groups are missing or named otherwise. And the
 * lyrics as a text those programs turn into slides. Pure.
 */

/** The words of a section, line by line: no chords, comments or tabs. */
export function sectionLyrics(section: Pick<ChartSection, "lines">): string[] {
  return section.lines.flatMap((line) => {
    if (line.kind !== "lyrics") return [];
    const text = line.segments
      .map((segment) => segment.text)
      .join("")
      .replace(/\s+/g, " ")
      .trim();
    return /[\p{L}\p{N}]/u.test(text) ? [text] : [];
  });
}

/** The lyrics each marker sings. Repeats of an arrangement (`id~n`) sing what
 * their original does. */
export function lyricsOfMarkers(chart: SongChart | null | undefined, markerIds: readonly string[]): Map<string, string> {
  const sung = new Map<string, string>();
  if (!chart) return sung;
  const sections = parseChordPro(chart.text).sections;
  for (const markerId of markerIds) {
    const link = chart.links.find((entry) => entry.markerId === markerId.split("~")[0]);
    const section = link ? sections[link.section] : undefined;
    const text = section ? sectionLyrics(section).join("\n") : "";
    if (text) sung.set(markerId, text);
  }
  return sung;
}

/** Comparable words: no case, accents, punctuation or syllable hyphens. */
function words(text: string): string[] {
  return text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/['’`´]/g, "")
    .match(/[\p{L}\p{N}]+/gu) ?? [];
}

/** Words in common whatever their order, 0..1: a cheap ceiling of `inOrder`. */
function inCommon(a: readonly string[], b: readonly string[]): number {
  const left = new Map<string, number>();
  for (const word of a) left.set(word, (left.get(word) ?? 0) + 1);
  let common = 0;
  for (const word of b) {
    const count = left.get(word) ?? 0;
    if (count > 0) {
      common += 1;
      left.set(word, count - 1);
    }
  }
  return (2 * common) / (a.length + b.length);
}

/** Words in common in the same order, 0..1 (longest common subsequence). */
function inOrder(a: readonly string[], b: readonly string[]): number {
  let previous = new Array<number>(b.length + 1).fill(0);
  for (const word of a) {
    const row = [0];
    for (let j = 0; j < b.length; j += 1) {
      row.push(word === b[j] ? previous[j] + 1 : Math.max(previous[j + 1], row[j]));
    }
    previous = row;
  }
  return (2 * previous[b.length]) / (a.length + b.length);
}

/** How alike two lyrics are, 0..1. */
export function lyricSimilarity(a: string, b: string): number {
  const left = words(a);
  const right = words(b);
  return left.length > 0 && right.length > 0 ? inOrder(left, right) : 0;
}

/** From here on, a run of slides says the same as the section. */
export const SAME_LYRICS = 0.7;
/** Scores this close are the same text: the song's order decides. */
const TIE = 0.02;

export type ProjectedSlide = { index: number; text: string; title?: boolean };

/**
 * The run of slides that says what each marker sings, or nothing when none
 * does. A text that is there several times (each chorus written out) goes to
 * the next one in the song's order, and back to the first when they run out.
 */
export function matchSlidesByLyrics(
  markers: ReadonlyArray<{ markerId: string; lyrics: string }>,
  slides: readonly ProjectedSlide[],
): Map<string, number[]> {
  const pool = slides.map((slide) => ({ index: slide.index, words: slide.title ? [] : words(slide.text) }));
  const found = new Map<string, number[]>();
  let cursor = 0;
  for (const { markerId, lyrics } of markers) {
    const wanted = words(lyrics);
    if (wanted.length === 0) continue;
    const runs: Array<{ from: number; to: number; score: number }> = [];
    for (let from = 0; from < pool.length; from += 1) {
      const run: string[] = [];
      for (let to = from; to < pool.length && pool[to].words.length > 0; to += 1) {
        run.push(...pool[to].words);
        if (inCommon(wanted, run) >= SAME_LYRICS) {
          const score = inOrder(wanted, run);
          if (score >= SAME_LYRICS) runs.push({ from, to: to + 1, score });
        }
        // Twice as long already: more slides only make it less alike.
        if (run.length > wanted.length * 2) break;
      }
    }
    const top = Math.max(...runs.map((run) => run.score));
    const best = runs.filter((run) => run.score >= top - TIE);
    const chosen = best.find((run) => run.from >= cursor) ?? best[0];
    if (!chosen) continue;
    cursor = chosen.to;
    found.set(
      markerId,
      pool.slice(chosen.from, chosen.to).map((slide) => slide.index),
    );
  }
  return found;
}

/** Lines of a slide, unless the user says otherwise. */
export const DEFAULT_SLIDE_LINES = 2;

export type ProjectionPart = { name: string; slides: string[][] };

export type ProjectionSong = {
  /** Each different part once, in the order it is first sung. */
  parts: ProjectionPart[];
  /** Indexes of `parts` as the song sings them, repeats included. */
  order: number[];
};

export type ProjectionText = {
  /** `[Verso 1]` over each group, a blank line between slides. */
  text: string;
  sections: number;
  slides: number;
};

/** A group name the programs read as one: no brackets, and no repeat mark
 * ("Coro x2"), which FreeShow would expand. */
function groupName(label: string): string {
  return label
    .replace(/[[\](){}:]/g, " ")
    .replace(/(?:^|\s)(?:x\s?\d{1,2}|\d{1,2}\s?x)\s*$/i, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** Slides of at most `max` lines, as even as possible: five lines in twos are
 * 2+2+1, in fours 3+2 (never four and a stray one). */
function toSlides(lines: readonly string[], max: number): string[][] {
  const count = Math.ceil(lines.length / max);
  const size = Math.floor(lines.length / count);
  const longer = lines.length % count;
  const slides: string[][] = [];
  let at = 0;
  for (let i = 0; i < count; i += 1) {
    const take = size + (i < longer ? 1 : 0);
    slides.push(lines.slice(at, at + take));
    at += take;
  }
  return slides;
}

/**
 * The song's lyrics to make a presentation: each different part once, in the
 * order it is first sung and named after its marker, so that the markers find
 * their groups. Without markers, the sheet's sections as they are. `null`
 * when there is nothing to sing.
 */
export function projectionSong(
  chart: SongChart | null | undefined,
  markers: readonly SectionMarkerSummary[],
  linesPerSlide = DEFAULT_SLIDE_LINES,
): ProjectionSong | null {
  if (!chart) return null;
  const sections = parseChordPro(chart.text).sections;
  let sung = markers
    .filter((marker) => markerCategory(marker) === "section")
    .sort((a, b) => a.startSeconds - b.startSeconds)
    .flatMap((marker) => {
      // Repeats of an arrangement (`id~n`) sing what their original does.
      const link = chart.links.find((entry) => entry.markerId === marker.id.split("~")[0]);
      const section = link ? sections[link.section] : undefined;
      return section ? [{ name: groupName(marker.name), lines: sectionLyrics(section) }] : [];
    })
    .filter((part) => part.lines.length > 0);
  if (sung.length === 0) {
    sung = sections
      .map((section) => ({ name: groupName(section.label), lines: sectionLyrics(section) }))
      .filter((part) => part.lines.length > 0);
  }
  const seen = new Map<string, number>();
  const parts: ProjectionPart[] = [];
  const order = sung.map(({ name, lines }) => {
    const same = `${name.toLowerCase()}\n${words(lines.join("\n")).join(" ")}`;
    let index = seen.get(same);
    if (index === undefined) {
      index = parts.length;
      seen.set(same, index);
      parts.push({ name, slides: toSlides(lines, Math.max(1, linesPerSlide)) });
    }
    return index;
  });
  return parts.length > 0 ? { parts, order } : null;
}

/** `projectionSong` as the text FreeShow turns into a show. */
export function projectionText(
  chart: SongChart | null | undefined,
  markers: readonly SectionMarkerSummary[],
  linesPerSlide = DEFAULT_SLIDE_LINES,
): ProjectionText | null {
  const song = projectionSong(chart, markers, linesPerSlide);
  if (!song) return null;
  const blocks = song.parts.flatMap(({ name, slides }) =>
    slides.map((slide, index) => [...(index === 0 && name ? [`[${name}]`] : []), ...slide].join("\n")),
  );
  return { text: `${blocks.join("\n\n")}\n`, sections: song.parts.length, slides: blocks.length };
}
