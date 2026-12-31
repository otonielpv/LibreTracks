import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";

import {
  getEffectiveBpmAt,
  markerCategory,
  regionEffectiveKeyAt,
  regionTransposeAt,
  type SectionMarkerSummary,
  type SongRegionSummary,
  type SongView,
} from "@libretracks/shared/models";
import {
  parseChordPro,
  spellChart,
  type ChartDoc,
  type ChartLine,
  type SpelledChart,
} from "@libretracks/shared/charts/chordChart";
import { parseNoteRun } from "@libretracks/shared/charts/chordNotation";
import { chartStyleVars } from "@libretracks/shared/charts/chartStyle";
import { personalChordShift, personalPrefersFlats, type AccidentalPreference } from "@libretracks/shared/charts/personalChords";
import { parseRhythmLine } from "@libretracks/shared/charts/rhythmLine";
import {
  advancePlayHistory,
  buildPerformanceBlocks,
  chartLinkFor,
  chartLinkPasses,
  type PlayHistory,
  NO_CHART_PLAYBACK,
  resolveChartPlayback,
  type ChartPlayback,
} from "@libretracks/shared/charts/chartSync";

import {
  FOLLOW_FOCUSES,
  PAGE_TURN_AT,
  READING_AT,
  focusLineState,
  lyricsFocus,
  parseFollowFocus,
  resolveFollow,
} from "@libretracks/shared/charts/lyricsFollow";
import type { FollowFocus } from "@libretracks/shared/models";

import { getRemoteStrings } from "./i18n";
import { ChordsSheet, LyricsStyleSheet, chordsButtonText } from "./lyricsSheets";
import { useLyricsStyle, usePersonalChords } from "./lyricsPreferences";

const STRINGS = getRemoteStrings();
const POLL_MS = 100;
const FONT_SCALE_KEY = "libretracks.remote.lyrics.fontScale";
const SHOW_CHORDS_KEY = "libretracks.remote.lyrics.showChords";
const FOLLOW_KEY = "libretracks.remote.lyrics.follow";
const FONT_SCALES = [0.8, 0.9, 1, 1.15, 1.3, 1.5, 1.75, 2, 2.5];
const MANUAL_SCROLL_HOLD_MS = 4000;

function readStored<T>(key: string, fallback: T, parse: (raw: string) => T | null): T {
  try {
    const raw = window.localStorage.getItem(key);
    return raw === null ? fallback : (parse(raw) ?? fallback);
  } catch {
    return fallback;
  }
}

/** The lyrics' size as a multiple of the page's. */
function shownFontScale(scroller: HTMLElement | null): number {
  if (!scroller) return 1;
  const page = parseFloat(getComputedStyle(document.documentElement).fontSize);
  return parseFloat(getComputedStyle(scroller).fontSize) / page || 1;
}

function store(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Private mode: the preference just does not stick.
  }
}

/** The song the lyrics follow: the one playing, else the next, else the first. */
export function lyricsRegionAt(
  regions: readonly SongRegionSummary[],
  positionSeconds: number,
): SongRegionSummary | null {
  const sorted = [...regions].sort((left, right) => left.startSeconds - right.startSeconds);
  return (
    sorted.find((region) => positionSeconds >= region.startSeconds && positionSeconds < region.endSeconds) ??
    sorted.find((region) => region.startSeconds > positionSeconds) ??
    sorted[0] ??
    null
  );
}

/** Section markers of a song, in timeline order (cues never move the lyrics). */
export function lyricsMarkersFor(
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

type LyricsState = { regionId: string | null; playback: ChartPlayback };

function sameState(left: LyricsState, right: LyricsState) {
  return (
    left.regionId === right.regionId &&
    left.playback.markerId === right.playback.markerId &&
    left.playback.line === right.playback.line
  );
}

function LyricLine({
  line,
  showChords,
  state,
  lineKey,
}: {
  line: ChartLine;
  showChords: boolean;
  state: "current" | "past" | "upcoming";
  lineKey: string;
}) {
  if (line.kind === "comment") {
    return <p className={`lyrics-comment is-${state}`} data-line-key={lineKey}>{line.text}</p>;
  }
  if (line.kind === "tab") {
    const notes = parseNoteRun(line.text);
    if (notes) {
      return (
        <p className={`lyrics-line lyrics-notes is-${state}`} data-line-key={lineKey}>
          {notes.map((group, index) =>
            group[0] === "‖" ? (
              <span key={index} className="lyrics-notes-bar" aria-hidden="true">‖</span>
            ) : (
              <span key={index} className="lyrics-chord">{group.join(" ")}</span>
            ),
          )}
        </p>
      );
    }
    return <pre className={`lyrics-tab is-${state}`} data-line-key={lineKey}>{line.text}</pre>;
  }
  const rhythm = showChords ? parseRhythmLine(line.segments) : null;
  if (rhythm) {
    return (
      <p className={`lyrics-line lyrics-rhythm is-${state}`} data-line-key={lineKey}>
        {rhythm.map((cell, index) =>
          cell.kind === "bar" ? (
            <span key={index} className="lyrics-rhythm-bar" aria-hidden="true">{cell.mark}</span>
          ) : (
            <span key={index} className="lyrics-rhythm-beat">
              {cell.chord ? (
                <span className="lyrics-chord">{cell.chord}</span>
              ) : (
                <span className="lyrics-rhythm-slash">{cell.mark}</span>
              )}
            </span>
          ),
        )}
      </p>
    );
  }
  const hasChords = showChords && line.segments.some((segment) => segment.chord);
  const hasText = line.segments.some((segment) => segment.text.trim());
  return (
    <p className={`lyrics-line is-${state}${hasText ? "" : " is-chords-only"}`} data-line-key={lineKey}>
      {line.segments.map((segment, index) => (
        <span className="lyrics-segment" key={index}>
          {hasChords ? <span className="lyrics-chord">{segment.chord ?? " "}</span> : null}
          {hasText || !hasChords ? <span className="lyrics-text">{segment.text || " "}</span> : null}
        </span>
      ))}
    </p>
  );
}

type LyricsWidgetProps = {
  songView: SongView | null;
  /** Live playhead, read on a timer (never a React prop that changes at 60 fps). */
  getPositionSeconds: () => number;
  /** A scheduled jump's target marker, shown right after the part playing. */
  pendingMarkerId: string | null;
};

/**
 * The song's lyrics and chords on the remote, read along with the song: the
 * same blocks the desktop live view shows (playing order, current line,
 * chords in the key the song is played in). Charts are made on the desktop;
 * here they are only read.
 */
export const LyricsWidget = memo(function LyricsWidget({
  songView,
  getPositionSeconds,
  pendingMarkerId,
}: LyricsWidgetProps) {
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const manualScrollAtRef = useRef(Number.NEGATIVE_INFINITY);
  /** Null until someone picks a size: the styles size it to the panel. */
  const [fontScale, setFontScale] = useState(() =>
    readStored<number | null>(FONT_SCALE_KEY, null, (raw) => (FONT_SCALES.includes(Number(raw)) ? Number(raw) : null)),
  );
  const [showChords, setShowChords] = useState(() =>
    readStored(SHOW_CHORDS_KEY, true, (raw) => raw === "true"),
  );
  const [widgetFollow, setWidgetFollow] = useState<FollowFocus>(() => readStored<FollowFocus>(FOLLOW_KEY, 1, parseFollowFocus));

  const sources = useRef({ songView, getPositionSeconds });
  sources.current = { songView, getPositionSeconds };
  const docs = useRef(new Map<string, { text: string; parsed: ChartDoc; bySemitones: Map<number, SpelledChart> }>());

  /** The song's chart spelled for the key sounding at `seconds` (by default
   * where it starts): with key or pitch changes each part reads in its own.
   * `shift` and `accidentals` are this musician's own. */
  const docFor = (
    region: SongRegionSummary | null,
    at?: number,
    shift = 0,
    accidentals: AccidentalPreference = "auto",
  ): ChartDoc | null => {
    if (!region?.chart) return null;
    let cached = docs.current.get(region.id);
    if (!cached || cached.text !== region.chart.text) {
      cached = { text: region.chart.text, parsed: parseChordPro(region.chart.text), bySemitones: new Map() };
      docs.current.set(region.id, cached);
    }
    const seconds = at ?? region.startSeconds;
    const semitones = regionTransposeAt(region, seconds) + shift;
    let spelled = cached.bySemitones.get(semitones);
    if (!spelled) {
      spelled = spellChart(cached.parsed, semitones);
      cached.bySemitones.set(semitones, spelled);
    }
    return personalPrefersFlats(regionEffectiveKeyAt(region, seconds), shift, accidentals)
      ? spelled.flats
      : spelled.sharps;
  };

  const resolve = (): LyricsState => {
    const { songView: view, getPositionSeconds: position } = sources.current;
    if (!view) return { regionId: null, playback: NO_CHART_PLAYBACK };
    const seconds = position();
    const region = lyricsRegionAt(view.regions, seconds);
    const doc = docFor(region);
    if (!region || !doc || !region.chart) return { regionId: region?.id ?? null, playback: NO_CHART_PLAYBACK };
    return {
      regionId: region.id,
      playback: resolveChartPlayback(
        doc,
        region.chart.links,
        lyricsMarkersFor(view.sectionMarkers, region),
        region.endSeconds,
        seconds,
        (at) => 60 / Math.max(1, getEffectiveBpmAt(view, at)),
      ),
    };
  };
  const [state, setState] = useState<LyricsState>(resolve);

  useEffect(() => {
    const tick = () => {
      const next = resolve();
      setState((current) => (sameState(current, next) ? current : next));
    };
    tick();
    const id = window.setInterval(tick, POLL_MS);
    return () => window.clearInterval(id);
    // Sources are read through refs; the timer lives as long as the widget.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const region = songView?.regions.find((candidate) => candidate.id === state.regionId) ?? null;
  const personal = usePersonalChords(region?.id ?? null);
  const shift = personalChordShift(personal.prefs);
  const { style: chartStyle, update: updateStyle, reset: resetStyle } = useLyricsStyle();
  const [sheet, setSheet] = useState<"chords" | "style" | null>(null);
  const closeSheet = useCallback(() => setSheet(null), []);
  const doc = docFor(region, undefined, shift, personal.accidentals);
  const markers = useMemo(
    () => lyricsMarkersFor(songView?.sectionMarkers ?? [], region),
    [songView?.sectionMarkers, region],
  );
  // What has played in this song, in the order it played (see the desktop
  // panel): after a jump the lyrics go on below it.
  const historyRef = useRef<{ regionId: string | null; history: PlayHistory }>({ regionId: null, history: [] });
  const history = useMemo(() => {
    const kept = historyRef.current.regionId === state.regionId ? historyRef.current.history : [];
    const next = advancePlayHistory(kept, state.playback.markerId);
    historyRef.current = { regionId: state.regionId, history: next };
    return next;
  }, [state.regionId, state.playback.markerId]);
  const { blocks, current: currentBlock } = useMemo(
    () =>
      doc && region?.chart
        ? buildPerformanceBlocks(
            doc,
            region.chart.links,
            markers,
            history,
            pendingMarkerId,
            false,
            (markerId) => chartLinkPasses(chartLinkFor(region.chart!.links, markerId)),
            state.playback.pass ?? 0,
          )
        : { blocks: [], current: -1 },
    [doc, region?.chart, markers, history, pendingMarkerId, state.playback.pass],
  );

  // The song's own follow, else this widget's (shared/charts/lyricsFollow).
  const followFocus = resolveFollow(region?.chart?.follow, widgetFollow);
  const currentSection = blocks[currentBlock]?.section ?? null;
  const focus = lyricsFocus({
    focus: followFocus,
    currentBlock,
    currentLine: state.playback.line,
    blockLineCount: currentSection === null ? 0 : (doc?.sections[currentSection]?.lines.length ?? 0),
  });
  const anchorKey = focus.anchor?.key ?? null;
  const anchorTop = focus.anchor?.align === "top";
  const pageKey = anchorTop && state.playback.line !== null ? `${currentBlock}-${state.playback.line}` : null;
  const lastAnchorRef = useRef<string | null>(null);
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller || anchorKey === null) return;
    if (performance.now() - manualScrollAtRef.current < MANUAL_SCROLL_HOLD_MS) return;
    const find = (key: string) => scroller.querySelector<HTMLElement>(`[data-line-key="${key}"]`);
    // From on-screen positions, not offsetTop (see the desktop panel).
    const offsetOf = (element: HTMLElement) => element.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
    let target = find(anchorKey);
    let at = anchorTop ? 0 : READING_AT;
    const runKey = `${anchorKey}|${fontScale}|${showChords}|${JSON.stringify(chartStyle)}`;
    if (anchorTop && pageKey) {
      const line = find(pageKey);
      if (line && offsetOf(line) > scroller.clientHeight * PAGE_TURN_AT) {
        target = line;
        at = 0;
      } else if (lastAnchorRef.current === runKey) {
        return;
      }
    }
    if (!target) return;
    lastAnchorRef.current = runKey;
    const top = Math.max(0, scroller.scrollTop + offsetOf(target) - scroller.clientHeight * at);
    if (typeof scroller.scrollTo === "function") scroller.scrollTo({ top, behavior: "smooth" });
    else scroller.scrollTop = top;
  }, [anchorKey, anchorTop, pageKey, fontScale, showChords, chartStyle]);

  const cycleFollow = () => {
    const next = FOLLOW_FOCUSES[(FOLLOW_FOCUSES.indexOf(widgetFollow) + 1) % FOLLOW_FOCUSES.length];
    setWidgetFollow(next);
    store(FOLLOW_KEY, String(next));
  };
  const followName: Record<string, string> = {
    1: STRINGS.lyricsFollow1,
    2: STRINGS.lyricsFollow2,
    3: STRINGS.lyricsFollow3,
    section: STRINGS.lyricsFollowSection,
    off: STRINGS.lyricsFollowOff,
  };

  const changeFont = (step: 1 | -1) => {
    // The first press starts from the size on screen, whatever it is.
    const shown = fontScale ?? shownFontScale(scrollerRef.current);
    const bigger = FONT_SCALES.find((scale) => scale > shown + 0.01) ?? FONT_SCALES[FONT_SCALES.length - 1];
    const smaller = FONT_SCALES.filter((scale) => scale < shown - 0.01).pop() ?? FONT_SCALES[0];
    const next = step > 0 ? bigger : smaller;
    setFontScale(next);
    store(FONT_SCALE_KEY, String(next));
  };
  const toggleChords = () => {
    setShowChords((current) => {
      store(SHOW_CHORDS_KEY, String(!current));
      return !current;
    });
  };
  const markManual = () => {
    manualScrollAtRef.current = performance.now();
  };

  return (
    <div
      className={`lyrics-widget ${fontScale === null ? "is-auto-size" : ""}`}
      style={
        {
          ...chartStyleVars(chartStyle),
          ...(fontScale === null ? {} : { "--lyrics-font-scale": fontScale }),
        } as CSSProperties
      }
    >
      <div className="lyrics-toolbar">
        <span className="lyrics-title">{doc?.title || region?.name || STRINGS.widgetLyrics}</span>
        <button type="button" onClick={() => changeFont(-1)} aria-label={STRINGS.lyricsSmaller}>A−</button>
        <button type="button" onClick={() => changeFont(1)} aria-label={STRINGS.lyricsBigger}>A+</button>
        <button
          type="button"
          className={showChords ? "is-active" : ""}
          aria-pressed={showChords}
          onClick={toggleChords}
          aria-label={STRINGS.lyricsShowChords}
        >
          ♪
        </button>
        <button
          type="button"
          className={chordsButtonText(personal.prefs) || personal.accidentals !== "auto" ? "is-active" : ""}
          aria-haspopup="dialog"
          disabled={!region}
          onClick={() => setSheet("chords")}
          title={STRINGS.lyricsMyChords}
        >
          {chordsButtonText(personal.prefs) || STRINGS.lyricsCapo}
        </button>
        <button
          type="button"
          aria-haspopup="dialog"
          onClick={() => setSheet("style")}
          aria-label={STRINGS.lyricsStyle}
          title={STRINGS.lyricsStyle}
        >
          Aa
        </button>
        <button
          type="button"
          className={region?.chart?.follow ? "is-active" : ""}
          onClick={cycleFollow}
          aria-label={`${STRINGS.lyricsFollow}: ${followName[String(followFocus)]}`}
          title={`${STRINGS.lyricsFollow}: ${followName[String(followFocus)]}${region?.chart?.follow ? ` (${STRINGS.lyricsFollowSong})` : ""}`}
        >
          ⇅ {followName[String(followFocus)]}
        </button>
      </div>
      {!region || !doc ? (
        <div className="lyrics-empty">{region ? STRINGS.lyricsNone : STRINGS.songNoActive}</div>
      ) : (
        <div
          ref={scrollerRef}
          className="lyrics-scroller"
          onWheel={markManual}
          onTouchStart={markManual}
          onPointerDown={markManual}
          data-testid="lyrics-scroller"
        >
          {markers.length === 0 ? <p className="lyrics-hint">{STRINGS.lyricsNoMarkers}</p> : null}
          {blocks.map((block, blockIndex) => {
            const isCurrent = blockIndex === currentBlock;
            const blockDoc =
              docFor(
                region,
                markers.find((marker) => marker.id === block.markerId)?.startSeconds,
                shift,
                personal.accidentals,
              ) ?? doc;
            const section = block.section === null ? null : blockDoc.sections[block.section];
            return (
              <div
                key={block.key}
                className={`lyrics-block${isCurrent ? " is-current" : ""}${blockIndex < currentBlock ? " is-past" : ""}${block.queued ? " is-queued" : ""}`}
              >
                <h3 className="lyrics-block-label" data-line-key={`${blockIndex}-head`}>
                  {block.queued && blockIndex > 0 && !blocks[blockIndex - 1].queued ? (
                    <em className="lyrics-jump-badge">{STRINGS.lyricsJump}</em>
                  ) : null}
                  {block.label}
                </h3>
                {section?.lines.map((line, lineIndex) => (
                  <LyricLine
                    key={lineIndex}
                    line={line}
                    showChords={showChords}
                    lineKey={`${blockIndex}-${lineIndex}`}
                    state={focusLineState(focus, blockIndex, currentBlock, lineIndex)}
                  />
                ))}
              </div>
            );
          })}
        </div>
      )}
      {sheet === "chords" && region ? (
        <ChordsSheet
          songName={doc?.title || region.name}
          soundingKey={regionEffectiveKeyAt(region, region.startSeconds)}
          personal={personal}
          onClose={closeSheet}
        />
      ) : null}
      {sheet === "style" ? (
        <LyricsStyleSheet style={chartStyle} onChange={updateStyle} onReset={resetStyle} onClose={closeSheet} />
      ) : null}
    </div>
  );
});
