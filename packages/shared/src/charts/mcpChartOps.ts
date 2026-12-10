import type { ChartLink, SectionMarkerSummary, SongChart } from "../models";

import { buildImportReview, finalizeImport } from "./chartImportReview";
import { matchChartToMarkers } from "./chartMatch";
import { applyPartEdit, chartParts } from "./chartParts";
import { parseChordPro, parseSectionHeader, serializeChordPro, transposeChart } from "./chordChart";
import { isChord, keyPrefersFlats } from "./chordNotation";
import { planningCenterToImported, type PcoArrangement, type PcoPlanItem } from "./importedChart";

/**
 * The lyrics and chords operations the assistant (MCP server) asks the app
 * for. The chart logic lives here and only here (one ChordPro parser, one
 * section vocabulary, one matcher): the Rust side hands over the chart and
 * the markers, this computes the new chart, and Rust saves it with the same
 * command the editor uses (one undo step).
 *
 * Pure: no I/O, no state.
 */

export type ChartOpInput = {
  chart: SongChart | null;
  markers: SectionMarkerSummary[];
  [key: string]: unknown;
};

export type ChartLineProblem = { line: number; problem: string; text: string };

/** Lines the editor would show as garbage: a bracket that never closes, an
 * empty chord, or a "chord" that is not one. Section headers and directives
 * are left alone. */
export function chartLineProblems(text: string): ChartLineProblem[] {
  const problems: ChartLineProblem[] = [];
  const rows = text.replace(/\r\n?/g, "\n").split("\n");
  let inTab = false;
  rows.forEach((row, index) => {
    const line = row.trim();
    const directive = /^\{\s*([a-z_]+)/i.exec(line)?.[1]?.toLowerCase() ?? "";
    if (directive === "start_of_tab" || directive === "sot" || directive === "start_of_grid" || directive === "sog") inTab = true;
    if (inTab) {
      if (directive === "end_of_tab" || directive === "eot" || directive === "end_of_grid" || directive === "eog") inTab = false;
      return;
    }
    if (!line || line.startsWith("#") || line.startsWith("{")) return;
    if (parseSectionHeader(line)) return;
    const found = (problem: string) => problems.push({ line: index + 1, problem, text: line.slice(0, 120) });
    if (/[[\]]/.test(line.replace(/\[[^\]]*\]/g, ""))) {
      found("a bracket does not close");
      return;
    }
    for (const match of line.matchAll(/\[([^\]]*)\]/g)) {
      const chord = match[1].trim();
      if (!chord) found("empty chord []");
      else if (!isChord(chord)) found(`'${chord}' is not a chord`);
    }
  });
  return problems;
}

function partSummary(input: ChartOpInput) {
  return chartParts(input.chart, input.markers).map((part) => ({
    key: part.key,
    label: part.label,
    markerIds: part.markerIds,
    hasLyrics: part.section !== null,
    sung: part.sung,
    plain: part.plain,
  }));
}

function relink(chart: SongChart, markers: SectionMarkerSummary[]): { chart: SongChart; report: unknown } {
  const doc = parseChordPro(chart.text);
  const match = matchChartToMarkers(doc, markers, {});
  const labelOf = (section: number | null) => (section === null ? null : (doc.sections[section]?.label ?? null));
  const markerName = new Map(markers.map((marker) => [marker.id, marker.name] as const));
  const links: ChartLink[] = match.links;
  return {
    chart: { ...chart, links },
    report: {
      matched: match.items
        .filter((item) => item.section !== null)
        .map((item) => ({
          marker: markerName.get(item.markerId) ?? item.markerId,
          section: labelOf(item.section),
          confidence: item.confidence,
          reason: item.reason,
        })),
      markersWithoutSection: match.items
        .filter((item) => item.section === null)
        .map((item) => ({ marker: markerName.get(item.markerId) ?? item.markerId, reason: item.reason })),
      sectionsNoMarkerShows: match.unusedSections.map((section) => labelOf(section)),
    },
  };
}

function find<T>(input: ChartOpInput, key: string): T {
  return input[key] as T;
}

/** One operation. Throws `Error` with a message meant for the model. */
export function runChartOp(op: string, input: ChartOpInput): unknown {
  switch (op) {
    case "parts":
      return {
        hasChart: Boolean(input.chart?.text.trim()),
        sections: input.chart ? parseChordPro(input.chart.text).sections.map((section) => section.label) : [],
        parts: partSummary(input),
      };
    case "validate":
      return { problems: chartLineProblems(String(input.text ?? "")) };
    case "set_part": {
      const markerId = find<string | null>(input, "markerId");
      const label = find<string | null>(input, "label");
      const parts = chartParts(input.chart, input.markers);
      const part = markerId
        ? parts.find((candidate) => candidate.markerIds.includes(markerId))
        : parts.find((candidate) => candidate.label.trim().toLowerCase() === String(label ?? "").trim().toLowerCase());
      if (!part) throw new Error(`No part '${label ?? markerId}' in this song`);
      const plain = String(input.plain ?? "");
      const problems = chartLineProblems(plain);
      if (problems.length) return { problems };
      const edit = applyPartEdit(input.chart, input.markers, part.key, plain);
      return { chart: edit.chart, clearedTimes: edit.clearedTimes, changed: edit.chart !== input.chart };
    }
    case "transpose": {
      if (!input.chart?.text.trim()) throw new Error("This song has no chart");
      const semitones = Number(input.semitones);
      if (!Number.isInteger(semitones) || semitones < -12 || semitones > 12) throw new Error("semitones must be a whole number from -12 to 12");
      const doc = parseChordPro(input.chart.text);
      const flats = typeof input.flats === "boolean" ? input.flats : keyPrefersFlats(String(input.songKey ?? doc.key ?? ""));
      const moved = serializeChordPro(transposeChart(doc, semitones, flats));
      return { chart: { ...input.chart, text: moved }, semitones, flats };
    }
    case "fit": {
      if (!input.chart?.text.trim()) throw new Error("This song has no chart");
      const { chart, report } = relink(input.chart, input.markers);
      return { chart, report };
    }
    case "import_planning_center": {
      const imported = planningCenterToImported(find<PcoArrangement>(input, "arrangement"), find<PcoPlanItem | null>(input, "item") ?? null);
      const songKey = typeof input.songKey === "string" && input.songKey ? input.songKey : null;
      const review = buildImportReview(imported, input.markers, songKey);
      const chart = finalizeImport(review, { transpose: Boolean(input.transpose), linked: !review.noMarkers });
      return {
        chart,
        report: {
          title: imported.title,
          key: review.key,
          unmatched: review.hasMissing,
          changes: review.changes.length,
          rows: review.rows.length,
        },
      };
    }
    default:
      throw new Error(`Unknown chart operation '${op}'`);
  }
}
