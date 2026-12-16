import {
  markerCategory,
  type ChartLink,
  type SectionMarkerSummary,
  type SongRegionSummary,
} from "../models";

import { matchChartToMarkers } from "./chartMatch";
import { type ChartDoc } from "./chordChart";

/** The stored id of a link: arrangements give repeats `"{id}~{n}"`, and a
 * repeat uses the link of its original marker. Mirrors Rust
 * `chart_link_marker_id`. */
export function chartLinkMarkerId(markerId: string): string {
  const cut = markerId.indexOf("~");
  return cut < 0 ? markerId : markerId.slice(0, cut);
}

export function chartLinkFor(links: readonly ChartLink[], markerId: string): ChartLink | null {
  const base = chartLinkMarkerId(markerId);
  return links.find((link) => link.markerId === base) ?? null;
}

/** The section markers of a song, in timeline order. Cues (warnings, one-shot
 * announcements) never move the lyrics. */
export function chartMarkersForRegion(
  markers: readonly SectionMarkerSummary[],
  region: SongRegionSummary | null,
): SectionMarkerSummary[] {
  if (!region) return [];
  return markers
    .filter(
      (marker) =>
        markerCategory(marker) === "section" &&
        marker.startSeconds >= region.startSeconds - 0.001 &&
        marker.startSeconds < region.endSeconds,
    )
    .sort((left, right) => left.startSeconds - right.startSeconds);
}

/**
 * Links each marker of a song to the chart section it most likely shows: the
 * links of `matchChartToMarkers` (the one matcher, which also says how sure it
 * is). Kept for the callers that only want the links.
 */
export function autoLinkChart(doc: ChartDoc, markers: readonly SectionMarkerSummary[]): ChartLink[] {
  return matchChartToMarkers(doc, markers).links;
}

/**
 * When each line of a section starts, in seconds from its marker. Recorded
 * beats are used where there are some; lines past the last recorded one share
 * what is left of the section evenly.
 */
export function lineStartSeconds(
  lineCount: number,
  sectionSeconds: number,
  secondsPerBeat: number,
  lineBeats: readonly number[] | undefined,
): number[] {
  if (lineCount <= 0) return [];
  const recorded = (lineBeats ?? [])
    .slice(0, lineCount)
    .map((beat) => beat * secondsPerBeat);
  if (recorded.length === 0) recorded.push(0);
  const starts = [...recorded];
  const from = starts[starts.length - 1];
  const remaining = lineCount - starts.length;
  if (remaining > 0) {
    const step = Math.max(0, sectionSeconds - from) / (remaining + 1);
    for (let index = 1; index <= remaining; index += 1) starts.push(from + step * index);
  }
  return starts;
}

export type ChartPlayback = {
  /** The section marker playing (it may be a repeat, `id~n`). */
  markerId: string | null;
  /** Where the lyrics are: the linked section of that marker or, if it has
   * none, of the closest earlier marker that does. */
  section: number | null;
  line: number | null;
  /** The section the next marker shows, for the "up next" preview. */
  nextSection: number | null;
  /** Seconds the active marker started at, and until the next one. */
  markerStartSeconds: number | null;
  sectionSeconds: number;
  /** The section plays `passes` times in a row inside the marker (its link's
   * `repeat`); `pass` is the one playing, from 0. Absent = once. */
  pass?: number;
  passes?: number;
};

/** How many times a link's section plays inside its marker (1 if unset).
 * Recorded line times win: they were tapped along one real pass. */
export function chartLinkPasses(link: ChartLink | null | undefined): number {
  if (!link?.repeat || link.repeat < 2) return 1;
  if ((link.lineBeats?.length ?? 0) > 1) return 1;
  return Math.min(16, Math.floor(link.repeat));
}

/** The links with `markerId`'s section played `passes` times in a row
 * (1 drops the field). Both editors write passes through here. */
export function withChartLinkPasses(links: readonly ChartLink[], markerId: string, passes: number): ChartLink[] {
  const base = chartLinkMarkerId(markerId);
  return links.map((link) => {
    if (link.markerId !== base) return link;
    const { repeat: _previous, ...rest } = link;
    return passes > 1 ? { ...rest, repeat: passes } : rest;
  });
}

/** Longest lead a section can take, in beats (two bars of 4/4 and more). */
export const MAX_CHART_LEAD_BEATS = 16;

/** Beats a link shows its section ahead of its marker (0 = on the marker). */
export function chartLinkLeadBeats(link: ChartLink | null | undefined): number {
  const beats = link?.leadBeats;
  if (typeof beats !== "number" || !Number.isFinite(beats) || beats <= 0) return 0;
  return Math.min(MAX_CHART_LEAD_BEATS, beats);
}

/** Seconds ahead of `marker` its section shows: the pickup of the singing. */
export function chartLeadSeconds(
  links: readonly ChartLink[],
  marker: SectionMarkerSummary,
  secondsPerBeatAt: (seconds: number) => number,
): number {
  const beats = chartLinkLeadBeats(chartLinkFor(links, marker.id));
  return beats > 0 ? beats * secondsPerBeatAt(marker.startSeconds) : 0;
}

/** The links with `markerId`'s section shown `beats` ahead of its marker
 * (0 or less drops the field). */
export function withChartLinkLead(links: readonly ChartLink[], markerId: string, beats: number): ChartLink[] {
  const base = chartLinkMarkerId(markerId);
  return links.map((link) => {
    if (link.markerId !== base) return link;
    const { leadBeats: _previous, ...rest } = link;
    const clean = Number.isFinite(beats) ? Math.min(MAX_CHART_LEAD_BEATS, beats) : 0;
    return clean > 0 ? { ...rest, leadBeats: clean } : rest;
  });
}

export const NO_CHART_PLAYBACK: ChartPlayback = {
  markerId: null,
  section: null,
  line: null,
  nextSection: null,
  markerStartSeconds: null,
  sectionSeconds: 0,
};

export function resolveChartPlayback(
  doc: ChartDoc,
  links: readonly ChartLink[],
  markers: readonly SectionMarkerSummary[],
  regionEndSeconds: number,
  positionSeconds: number,
  secondsPerBeatAt: (seconds: number) => number,
  /** A jump scheduled to land on `markerId` at `atSeconds`: its section shows
   * (first line) from its lead before the landing, like a pickup. */
  jump: { markerId: string; atSeconds: number } | null = null,
): ChartPlayback {
  // A marker takes over `leadBeats` before its start (a pickup: the singing
  // begins in the bar before the section), never before the previous marker.
  let active = -1;
  for (let index = 0; index < markers.length; index += 1) {
    const floor = index > 0 ? markers[index - 1].startSeconds : -Infinity;
    const takesOver = Math.max(floor, markers[index].startSeconds - chartLeadSeconds(links, markers[index], secondsPerBeatAt));
    if (takesOver <= positionSeconds + 0.001) active = index;
    else break;
  }
  // A pickup before a jump lands: the target shows ahead of the landing, from
  // the start (the playhead is somewhere else in the song).
  let jumping = false;
  if (jump && positionSeconds < jump.atSeconds) {
    const target = markers.findIndex((candidate) => candidate.id === jump.markerId);
    const leadSeconds = target >= 0 ? chartLeadSeconds(links, markers[target], secondsPerBeatAt) : 0;
    if (target >= 0 && target !== active && leadSeconds > 0 && positionSeconds >= jump.atSeconds - leadSeconds - 0.001) {
      active = target;
      jumping = true;
    }
  }
  if (active < 0) return NO_CHART_PLAYBACK;
  const marker = markers[active];
  const link = chartLinkFor(links, marker.id);
  const next = markers[active + 1];
  const end = next ? next.startSeconds : regionEndSeconds;
  const sectionSeconds = Math.max(0, end - marker.startSeconds);
  const nextLink = next ? chartLinkFor(links, next.id) : null;
  const nextSection = nextLink && nextLink.section < doc.sections.length ? nextLink.section : null;

  if (!link || link.section >= doc.sections.length) {
    // No lyrics for this part (an instrumental the sheet leaves out): keep
    // showing where the singer was, without a current line.
    for (let index = active - 1; index >= 0; index -= 1) {
      const earlier = chartLinkFor(links, markers[index].id);
      if (earlier && earlier.section < doc.sections.length) {
        return { markerId: marker.id, section: earlier.section, line: null, nextSection, markerStartSeconds: marker.startSeconds, sectionSeconds };
      }
    }
    return { ...NO_CHART_PLAYBACK, markerId: marker.id, nextSection, markerStartSeconds: marker.startSeconds, sectionSeconds };
  }

  const lineCount = doc.sections[link.section].lines.length;
  // A section sung twice inside one long marker: the lines run once per pass.
  const passes = chartLinkPasses(link);
  const passSeconds = sectionSeconds / passes;
  const starts = lineStartSeconds(
    lineCount,
    passSeconds,
    secondsPerBeatAt(marker.startSeconds),
    link.lineBeats,
  );
  // Inside the lead (before the marker's own start) the first line shows.
  const elapsedInMarker = jumping ? 0 : Math.max(0, positionSeconds - marker.startSeconds);
  const pass = passes > 1 ? Math.min(passes - 1, Math.max(0, Math.floor((elapsedInMarker + 0.001) / passSeconds))) : 0;
  const elapsed = elapsedInMarker - pass * passSeconds;
  let line: number | null = null;
  for (let index = 0; index < starts.length; index += 1) {
    if (starts[index] <= elapsed + 0.001) line = index;
  }
  return {
    markerId: marker.id,
    section: link.section,
    line,
    nextSection,
    markerStartSeconds: marker.startSeconds,
    sectionSeconds,
    ...(passes > 1 ? { pass, passes } : {}),
  };
}

/** Line starts tapped in while recording, per original marker id, in beats. */
export type LineRecording = ReadonlyMap<string, readonly number[]>;

/**
 * One tap of "next line" while recording: the next line of the playing
 * section starts now. The first line always starts at the marker (beat 0), so
 * the first tap places the SECOND line. Taps that go backwards are ignored.
 */
export function recordLineTap(
  recording: LineRecording,
  markerId: string,
  beat: number,
  lineCount: number,
): LineRecording {
  if (!Number.isFinite(beat) || beat <= 0) return recording;
  const key = chartLinkMarkerId(markerId);
  const beats = recording.get(key) ?? [0];
  if (beats.length >= lineCount || beat <= beats[beats.length - 1]) return recording;
  const next = new Map(recording);
  next.set(key, [...beats, Math.round(beat * 100) / 100]);
  return next;
}

/** The links with what was recorded written in. Markers without a link (the
 * user tapped through a part with no lyrics) are skipped. */
export function applyLineRecording(links: readonly ChartLink[], recording: LineRecording): ChartLink[] {
  return links.map((link) => {
    const beats = recording.get(link.markerId);
    return beats && beats.length > 1 ? { ...link, lineBeats: [...beats] } : link;
  });
}

/** One block of the lyrics as the song plays them: a marker and the sheet
 * section it shows (none for a part the sheet has no words for). */
export type PerformanceBlock = {
  /** Its place in the played sequence: stable while it stays on screen. */
  key: string;
  markerId: string;
  /** The marker's name: what the band calls this part. */
  label: string;
  section: number | null;
  /** Shown because a jump to it is scheduled, not because it comes next. */
  queued: boolean;
  /** The part a vamp is looping, shown again because it comes next again. */
  looped?: boolean;
  /** A section sung several times inside its marker shows once per pass:
   * this is pass `pass` (from 0) of `passes`. */
  pass?: number;
  passes?: number;
};

/** What has played, in the order it played: one entry per section marker
 * reached, numbered so each keeps its place (and its key) on screen. */
export type PlayHistory = ReadonlyArray<{ seq: number; markerId: string }>;

/** Played blocks kept above the current one: enough to see where you came
 * from, not a list that grows all night. What came before the oldest one on
 * the timeline still shows above it (see `buildPerformanceBlocks`). */
export const PLAY_HISTORY_LIMIT = 16;

/**
 * The history after the playhead reaches `markerId`: the same if it is still
 * in the same part, one more entry if it moved on — by playing, by a jump, by
 * a seek. `null` (before the first marker) leaves it as it is.
 */
export function advancePlayHistory(
  history: PlayHistory,
  markerId: string | null,
  /** A jump landed: the part plays again, below, even if it is the same one
   * (a vamp or a repeated chorus goes on down, never back up). */
  repeat = false,
): PlayHistory {
  if (markerId === null) return history;
  const last = history[history.length - 1];
  if (last?.markerId === markerId && !repeat) return history;
  const next = [...history, { seq: last ? last.seq + 1 : 0, markerId }];
  return next.length > PLAY_HISTORY_LIMIT + 1 ? next.slice(next.length - PLAY_HISTORY_LIMIT - 1) : next;
}

/**
 * The lyrics as the performer lives them: the song up to the part playing (in
 * timeline order), that part, then what comes next. A scheduled jump shows
 * its target right below the part playing, and once it lands the song above
 * it is the timeline before the target (no log of what was played).
 *
 * What comes next is the markers after the current one on the timeline (an
 * applied arrangement included) or, with a jump to a marker of this song
 * scheduled, that marker and what follows it.
 *
 * Keys follow the position in that sequence, so the preview of a jump and
 * the block it becomes once the jump happens are the same element: nothing
 * moves on screen when it lands.
 */
export function buildPerformanceBlocks(
  doc: ChartDoc,
  links: readonly ChartLink[],
  markers: readonly SectionMarkerSummary[],
  history: PlayHistory,
  pendingMarkerId: string | null,
  /** A vamp loops the part playing: it comes next again, then the rest. */
  repeatCurrent = false,
  /** Times each marker's section is sung inside it (its link's `repeat`):
   * one block per pass, so the lyrics show what is really sung. */
  passesFor: (markerId: string) => number = () => 1,
  /** The pass playing in the current marker (`ChartPlayback.pass`). */
  currentPass = 0,
): { blocks: PerformanceBlock[]; current: number } {
  // A song without section markers: the whole sheet in the order written,
  // nothing current (there is nothing to follow it by).
  if (markers.length === 0) return sheetBlocks(doc);
  const raw = buildMarkerBlocks(doc, links, markers, history, pendingMarkerId, repeatCurrent);
  const blocks: PerformanceBlock[] = [];
  let current = -1;
  const sung = (section: number | null) =>
    section !== null &&
    doc.sections[section]?.lines.some(
      (line) => line.kind === "lyrics" && line.segments.some((segment) => /\p{L}/u.test(segment.text)),
    );
  raw.blocks.forEach((entry, index) => {
    // A part without words (an intro of chords) shows once however many
    // times its chords go round.
    const passes = sung(entry.section) ? Math.max(1, Math.floor(passesFor(entry.markerId))) : 1;
    if (index === raw.current) current = blocks.length + Math.min(passes - 1, Math.max(0, currentPass));
    if (passes === 1) {
      blocks.push(entry);
      return;
    }
    for (let pass = 0; pass < passes; pass += 1) {
      blocks.push({ ...entry, key: `${entry.key}.${pass}`, pass, passes });
    }
  });
  return { blocks, current };
}

/** The sheet's sections as blocks, for a song without section markers. */
export function sheetBlocks(doc: ChartDoc): { blocks: PerformanceBlock[]; current: number } {
  return {
    blocks: doc.sections.map((section, index) => ({
      key: `sheet${index}`,
      markerId: "",
      label: section.label,
      section: index,
      queued: false,
    })),
    current: -1,
  };
}

function buildMarkerBlocks(
  doc: ChartDoc,
  links: readonly ChartLink[],
  markers: readonly SectionMarkerSummary[],
  history: PlayHistory,
  pendingMarkerId: string | null,
  repeatCurrent: boolean,
): { blocks: PerformanceBlock[]; current: number } {
  const block = (marker: SectionMarkerSummary, key: string, queued: boolean): PerformanceBlock => {
    const link = chartLinkFor(links, marker.id);
    return {
      key,
      markerId: marker.id,
      label: marker.name,
      section: link && link.section < doc.sections.length ? link.section : null,
      queued,
    };
  };
  const byId = new Map(markers.map((marker, index) => [marker.id, index]));
  const played = history.filter((entry) => byId.has(entry.markerId));
  const last = played[played.length - 1];
  if (!last) {
    return { blocks: markers.map((marker, index) => block(marker, `s${index}`, false)), current: -1 };
  }
  // Above the part playing, what comes before it on the timeline: going back
  // to the intro from a chorus shows the song up to the intro, not a log of
  // what played (the performer reads up to see the song, not the history).
  const at = byId.get(last.markerId)!;
  const lead = markers.slice(0, at).map((marker, index) => block(marker, `p${index}`, false));
  const blocks = [...lead, block(markers[at], `s${last.seq}`, false)];
  const target = pendingMarkerId !== null ? byId.get(pendingMarkerId) : undefined;
  const queued = target !== undefined;
  const from = queued ? target : byId.get(last.markerId)! + (repeatCurrent ? 0 : 1);
  markers.slice(from).forEach((marker, index) => {
    const next = block(marker, `s${last.seq + 1 + index}`, queued);
    if (!queued && repeatCurrent && index === 0) next.looped = true;
    blocks.push(next);
  });
  return { blocks, current: lead.length };
}

/** A line change time as the editor shows it: `m:ss.d` (song time). */
export function formatLineTime(seconds: number): string {
  const tenths = Math.round(Math.max(0, seconds) * 10);
  const minutes = Math.floor(tenths / 600);
  const rest = (tenths - minutes * 600) / 10;
  return `${minutes}:${rest.toFixed(1).padStart(4, "0")}`;
}

/** Reads `m:ss.d`, `m:ss`, `ss.d` or `ss` (a comma works as the decimal
 * point too). `null` if it is not a time. */
export function parseLineTime(text: string): number | null {
  const clean = text.trim().replace(",", ".");
  const match = /^(?:(\d+):)?(\d+(?:\.\d+)?)$/.exec(clean);
  if (!match) return null;
  const minutes = match[1] ? Number(match[1]) : 0;
  const seconds = Number(match[2]);
  if (match[1] && seconds >= 60) return null;
  return minutes * 60 + seconds;
}

/** Smallest gap kept between two line changes. */
const MIN_LINE_GAP_SECONDS = 0.1;

/**
 * Line starts (seconds from the marker) with line `index` moved to `seconds`,
 * kept between its neighbours so lines never cross. The first line always
 * starts at the marker.
 */
export function moveLineStart(
  starts: readonly number[],
  index: number,
  seconds: number,
  sectionSeconds: number,
): number[] {
  const next = [...starts];
  if (index <= 0 || index >= next.length || !Number.isFinite(seconds)) return next;
  const low = next[index - 1] + MIN_LINE_GAP_SECONDS;
  const high = (index + 1 < next.length ? next[index + 1] : sectionSeconds) - MIN_LINE_GAP_SECONDS;
  next[index] = Math.min(Math.max(seconds, low), Math.max(low, high));
  return next;
}

/**
 * Marker links after the sections of the text changed, so each marker keeps
 * showing the section it showed. Links point at sections by position, and
 * pasting a copied chorus in the middle moves every section after it.
 *
 * A section is followed by its label and which repeat of that label it is
 * (the second "Coro" stays the second "Coro"). A label that is gone keeps its
 * position (it was most likely renamed), and a link past the end is dropped.
 */
export function remapChartLinks(before: ChartDoc, after: ChartDoc, links: readonly ChartLink[]): ChartLink[] {
  const sameShape =
    before.sections.length === after.sections.length &&
    before.sections.every((section, index) => section.label === after.sections[index].label);
  if (sameShape) return [...links];
  const repeatOf = (doc: ChartDoc, index: number) =>
    doc.sections.slice(0, index).filter((section) => section.label === doc.sections[index].label).length;
  const result: ChartLink[] = [];
  for (const link of links) {
    const old = before.sections[link.section];
    if (!old) continue;
    const repeat = repeatOf(before, link.section);
    const candidates = after.sections
      .map((section, index) => (section.label === old.label ? index : -1))
      .filter((index) => index >= 0);
    let section: number;
    if (candidates.length > 0) {
      section = candidates[Math.min(repeat, candidates.length - 1)];
    } else if (link.section < after.sections.length) {
      section = link.section;
    } else {
      continue;
    }
    // Same section, same lines: recorded times travel with it.
    result.push({ ...link, section });
  }
  return result;
}
