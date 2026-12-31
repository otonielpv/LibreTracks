import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type CSSProperties,
} from "react";
import { useTranslation } from "react-i18next";

import {
  getEffectiveBpmAt,
  regionEffectiveKeyAt,
  regionTransposeAt,
  type SongChart,
  type SongRegionSummary,
  type SongView,
} from "@libretracks/shared/models";

import { useChartEditorStore } from "./chartEditorStore";
import { ChartFullscreenDock, type ChartSongsControls } from "./ChartFullscreenDock";
import { usePerformanceHistory } from "./usePerformanceHistory";
import { parseRhythmLine } from "@libretracks/shared/charts/rhythmLine";
import { parseChordPro, spellChart, type ChartLine } from "@libretracks/shared/charts/chordChart";
import { keyPrefersFlats, parseNoteRun } from "@libretracks/shared/charts/chordNotation";
import {
  personalPrefersFlats,
  type AccidentalPreference,
} from "@libretracks/shared/charts/personalChords";
import {
  applyLineRecording,
  buildPerformanceBlocks,
  chartLinkFor,
  chartLinkMarkerId,
  chartLinkPasses,
  chartMarkersForRegion,
  recordLineTap,
  type LineRecording,
} from "@libretracks/shared/charts/chartSync";
import { CHART_FILE_ACCEPT, chordProFromFile } from "./importChart";
import { useChartPlayback } from "./useChartPlayback";
import { isGuestMirrorMode } from "../desktopApi";
import { personalChordShift } from "@libretracks/shared/charts/personalChords";
import { PersonalChordsBar } from "../../network/PersonalChordsBar";
import { usePersonalChords } from "../../network/usePersonalChords";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import { recordProductEvent } from "../../telemetry/telemetry";
import { useChartImportStore } from "../../chartSources/chartImportStore";
import { useChartSourcesAvailable } from "../../chartSources/useChartSourcesAvailable";
import type { ChartEditorMode } from "./simple/editorMode";
import { focusLineState, lyricsFocus, resolveFollow, withFollow } from "@libretracks/shared/charts/lyricsFollow";
import { useLyricsFollow } from "./useLyricsFollow";
import { LyricsFollowMenu, useGeneralFollowStore } from "./LyricsFollowMenu";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { ChartStyleMenu, useChartStyleStore } from "./ChartStyleMenu";
import { chartStyleVars } from "@libretracks/shared/charts/chartStyle";
import { DismissibleError } from "../../../shared/DismissibleError";
import "./LiveChartPanel.css";
import { barSecondsAtFor } from "../setlist/songMapModel";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

const FONT_SCALE_KEY = "lt.liveChart.fontScale";
const SHOW_CHORDS_KEY = "lt.liveChart.showChords";
const FONT_SCALES = [0.8, 0.9, 1, 1.15, 1.3, 1.5, 1.75, 2];
/** After the user scrolls by hand the lyrics stop following for this long. */

function readStored<T>(key: string, fallback: T, parse: (value: string) => T | null): T {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === null) return fallback;
    return parse(raw) ?? fallback;
  } catch {
    return fallback;
  }
}

function store(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Private mode or blocked storage: the preference just does not stick.
  }
}

type LiveChartPanelProps = {
  song: SongView;
  /** The song whose lyrics are shown (the one selected in the live view). */
  region: SongRegionSummary | null;
  positionSecondsRef: { readonly current: number };
  /** A scheduled jump (marker or song id): its target shows next. */
  pendingMarkerId: string | null;
  /** When that jump fires: tells a cancelled jump from one landing. */
  pendingJumpAtSeconds?: number | null;
  /** The vamp looping, if any: the part it loops shows next again. */
  activeVamp?: { startSeconds: number; endSeconds: number } | null;
  expanded: boolean;
  onToggleExpanded: () => void;
  /** Hide the lyrics panel (the header button shows it again). */
  onClose: () => void;
  onChartChange: (regionId: string, chart: SongChart | null) => Promise<void>;
  /** False hides every way to change the chart (edit, import, record line
   * times): a network-session guest without the edit role only reads. */
  canEdit?: boolean;
  /** This device's own shift on top of the song's (capo, personal
   * transpose). Only how the chords are drawn; the song is not touched. */
  extraSemitones?: number;
  accidentals?: AccidentalPreference;
  /** Open with the chart editor showing (Setlist's Edit → Lyrics). Live
   * leaves it off. */
  startEditing?: boolean;
  /** Full screen: the songs to pick from and play, and play/stop
   * (`ChartFullscreenDock`). Without it the full screen is the lyrics alone. */
  songs?: ChartSongsControls;
};

function ChartLineView({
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
    return (
      <p className={`lt-chart-comment is-${state}`} data-line-key={lineKey}>
        {line.text}
      </p>
    );
  }
  if (line.kind === "tab") {
    const notes = parseNoteRun(line.text);
    if (notes) {
      return (
        <p className={`lt-chart-line lt-chart-notes is-${state}`} data-line-key={lineKey}>
          {notes.map((group, index) =>
            group[0] === "‖" ? (
              <span key={index} className="lt-chart-notes-bar" aria-hidden="true">‖</span>
            ) : (
              <span key={index} className="lt-chart-chord">{group.join(" ")}</span>
            ),
          )}
        </p>
      );
    }
    return (
      <pre className={`lt-chart-tab is-${state}`} data-line-key={lineKey}>
        {line.text}
      </pre>
    );
  }
  const rhythm = showChords ? parseRhythmLine(line.segments) : null;
  if (rhythm) {
    return (
      <p className={`lt-chart-line lt-chart-rhythm is-${state}`} data-line-key={lineKey}>
        {rhythm.map((cell, index) =>
          cell.kind === "bar" ? (
            <span key={index} className="lt-chart-rhythm-bar" aria-hidden="true">{cell.mark}</span>
          ) : (
            <span key={index} className="lt-chart-rhythm-beat">
              {cell.chord ? (
                <span className="lt-chart-chord">{cell.chord}</span>
              ) : (
                <span className="lt-chart-rhythm-slash">{cell.mark}</span>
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
    <p className={`lt-chart-line is-${state}${hasText ? "" : " is-chords-only"}`} data-line-key={lineKey}>
      {line.segments.map((segment, index) => (
        <span className="lt-chart-segment" key={index}>
          {hasChords ? <span className="lt-chart-chord">{segment.chord ?? " "}</span> : null}
          {hasText || !hasChords ? <span className="lt-chart-lyric">{segment.text || " "}</span> : null}
        </span>
      ))}
    </p>
  );
}

export const LiveChartPanel = memo(function LiveChartPanel({
  song,
  region,
  positionSecondsRef,
  pendingMarkerId,
  activeVamp = null,
  pendingJumpAtSeconds = null,
  expanded,
  onToggleExpanded,
  onClose,
  onChartChange,
  canEdit: allowEdit = true,
  extraSemitones = 0,
  accidentals = "auto",
  startEditing = false,
  songs,
}: LiveChartPanelProps) {
  const permissions = useNetworkPermissions();
  const canEdit = allowEdit && permissions.canEdit;
  const { t } = useTranslation();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const [scrollerElement, setScrollerElement] = useState<HTMLDivElement | null>(null);
  const attachScroller = useCallback((element: HTMLDivElement | null) => {
    scrollerRef.current = element;
    setScrollerElement(element);
  }, []);
  const tailRef = useRef<HTMLDivElement | null>(null);
  const [fontScale, setFontScale] = useState(() =>
    readStored(FONT_SCALE_KEY, 1, (value) => {
      const parsed = Number(value);
      return FONT_SCALES.includes(parsed) ? parsed : null;
    }),
  );
  const [showChords, setShowChords] = useState(() =>
    readStored(SHOW_CHORDS_KEY, true, (value) => value === "true"),
  );
  const chartStyle = useChartStyleStore((state) => state.style);
  const panelStyle = useMemo(
    () => ({ "--lt-chart-font-scale": fontScale, ...chartStyleVars(chartStyle) }) as CSSProperties,
    [fontScale, chartStyle],
  );
  // El editor vive en chartEditorStore/ChartEditorHost, no aquí: al girar a
  // vertical en el teléfono este panel se vuelve a montar y lo cerraba.
  const closeEditor = useChartEditorStore((state) => state.close);
  useEffect(() => {
    if (!canEdit) {
      closeEditor();
      setRecording(null);
    }
  }, [canEdit, closeEditor]);
  const [recording, setRecording] = useState<LineRecording | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const chart = region?.chart ?? null;
  useEffect(() => {
    if (chart?.text.trim()) recordProductEvent("feature_lyrics_chords");
  }, [chart]);
  const markers = useMemo(
    () => chartMarkersForRegion(song.sectionMarkers, region),
    [song.sectionMarkers, region],
  );
  // Network-session guest: this musician's own capo / key / spelling for the
  // host's song, on top of whatever the props ask for.
  const guestChords = isGuestMirrorMode();
  const personal = usePersonalChords(guestChords ? (region?.id ?? null) : null);
  const [personalOpen, setPersonalOpen] = useState(false);
  const shift = extraSemitones + (guestChords ? personalChordShift(personal.prefs) : 0);
  const spelling: AccidentalPreference =
    guestChords && accidentals === "auto" ? personal.accidentals : accidentals;
  // The chart transposed by what sounds at `seconds`: with pitch changes each
  // part has its own transposition (a last chorus up +1), spelled once per
  // distinct one and only when a part asks for it.
  const spelledAt = useMemo(() => {
    if (!chart || !region) return null;
    const parsed = parseChordPro(chart.text);
    const bySemitones = new Map<number, ReturnType<typeof spellChart>>();
    return (seconds: number) => {
      const semitones = regionTransposeAt(region, seconds) + shift;
      let spelled = bySemitones.get(semitones);
      if (!spelled) {
        spelled = spellChart(parsed, semitones);
        bySemitones.set(semitones, spelled);
      }
      return spelled;
    };
  }, [chart, region, shift]);
  // The chart spelled for the key sounding at `seconds`: with key changes,
  // each part reads in its own key (see spellChart).
  const docAt = useCallback(
    (seconds: number) => {
      const spelled = spelledAt?.(seconds);
      if (!spelled || !region) return null;
      const key = regionEffectiveKeyAt(region, seconds);
      const flats =
        shift === 0 && spelling === "auto"
          ? keyPrefersFlats(key)
          : personalPrefersFlats(key, shift, spelling);
      return flats ? spelled.flats : spelled.sharps;
    },
    [spelledAt, region, shift, spelling],
  );
  const doc = useMemo(() => (region ? docAt(region.startSeconds) : null), [docAt, region]);
  const markerStarts = useMemo(
    () => new Map(markers.map((marker) => [marker.id, marker.startSeconds])),
    [markers],
  );
  const links = useMemo(
    () => (chart ? (recording ? applyLineRecording(chart.links, recording) : chart.links) : []),
    [chart, recording],
  );
  const { playback } = useChartPlayback(
    song,
    doc,
    links,
    markers,
    region?.endSeconds ?? 0,
    positionSecondsRef,
    pendingMarkerId !== null && pendingJumpAtSeconds !== null
      ? { markerId: pendingMarkerId, atSeconds: pendingJumpAtSeconds }
      : null,
  );

  // While recording, the line moves only with the taps: the time-based spread
  // would advance on its own and fight the person tapping.
  const rawLine = useMemo(() => {
    if (!recording || playback.line === null || playback.markerId === null || playback.section === null || !doc) {
      return playback.line;
    }
    const taps = recording.get(chartLinkMarkerId(playback.markerId))?.length ?? 1;
    return Math.min(taps - 1, doc.sections[playback.section].lines.length - 1);
  }, [recording, playback.line, playback.markerId, playback.section, doc]);

  // What has played in this song, in the order it played: after a jump or a
  // vamp the lyrics go on below instead of scrolling back up the timeline.
  // The part a vamp loops: the one its start falls in.
  const vampMarkerId = useMemo(() => {
    if (!activeVamp) return null;
    let found: string | null = null;
    for (const marker of markers) {
      if (marker.startSeconds <= activeVamp.startSeconds + 0.001) found = marker.id;
      else break;
    }
    return found;
  }, [activeVamp, markers]);
  const performed = usePerformanceHistory(
    region?.id ?? null,
    playback.markerId,
    playback.line,
    pendingMarkerId,
    vampMarkerId,
    pendingJumpAtSeconds,
    positionSecondsRef,
    playback.pass ?? 0,
  );
  // Looping the part playing: it comes next again.
  const vamping = vampMarkerId !== null && performed.history.at(-1)?.markerId === vampMarkerId;
  // While the playhead is in a part the history ignores (the clock running
  // past a jump or a vamp's loop end), the line stays where it was: the next
  // part's first line would pull the lyrics up for a moment.
  const shownLineRef = useRef<number | null>(rawLine);
  if (playback.markerId === null || playback.markerId === performed.history.at(-1)?.markerId) {
    shownLineRef.current = rawLine;
  }
  const currentLine = shownLineRef.current;
  const { blocks, current: currentBlock } = useMemo(
    () =>
      doc
        ? buildPerformanceBlocks(
            doc,
            links,
            markers,
            performed.history,
            performed.pendingMarkerId,
            vamping,
            (markerId) => chartLinkPasses(chartLinkFor(links, markerId)),
            playback.pass ?? 0,
          )
        : { blocks: [], current: -1 },
    [doc, links, markers, performed.history, performed.pendingMarkerId, vamping, playback.pass],
  );

  // A new song: whatever was being recorded belonged to the previous one.
  useEffect(() => {
    setRecording(null);
    setError(null);
  }, [region?.id]);

  // Room under the last block, almost a panel tall: the current line can sit
  // near the top even at the end of the song, and when the upcoming blocks
  // vanish for a moment (a jump landing: the pending target clears a tick
  // before the playhead reaches it) the scroller does not get shorter than
  // where it is scrolled, which used to pull the lyrics up.
  useLayoutEffect(() => {
    const scroller = scrollerElement;
    if (!scroller) return;
    const fit = () => {
      if (tailRef.current) tailRef.current.style.height = `${Math.round(scroller.clientHeight * 0.9)}px`;
    };
    fit();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(fit);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [scrollerElement]);

  // When blocks come and go (the song above changes after a jump back, the
  // upcoming ones replaced after a jump or a vamp) the block that becomes
  // current stays where it was on screen (the jump's preview, below the part
  // that was playing), or else the one that was playing, and the follow moves
  // on from there. Done by hand because WebKit (iOS) has no scroll anchoring;
  // the scroller opts out of the browser's (CSS) so Chromium does not correct
  // twice.
  const anchorRef = useRef<{ key: string | null; tops: Map<string, number> } | null>(null);
  useLayoutEffect(() => {
    const scroller = scrollerElement;
    if (!scroller) {
      anchorRef.current = null;
      return;
    }
    const topOf = (element: Element) =>
      element.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
    const find = (key: string) => scroller.querySelector(`[data-block-key="${key}"]`);
    const key = blocks[currentBlock]?.key ?? null;
    const previous = anchorRef.current;
    if (previous) {
      for (const candidate of [key, previous.key]) {
        const before = candidate ? previous.tops.get(candidate) : undefined;
        const element = candidate ? find(candidate) : null;
        if (before === undefined || !element) continue;
        const delta = topOf(element) - before;
        if (Math.abs(delta) >= 1) scroller.scrollTop += delta;
        break;
      }
    }
    const tops = new Map<string, number>();
    scroller.querySelectorAll("[data-block-key]").forEach((element) => {
      tops.set(element.getAttribute("data-block-key")!, topOf(element));
    });
    anchorRef.current = { key, tops };
  }, [scrollerElement, blocks, currentBlock]);

  // What is "sung now" and what stays in view (useLyricsFollow).
  const generalFollow = useGeneralFollowStore((state) => state.focus);
  const followFocus = resolveFollow(chart?.follow, generalFollow);
  const focus = lyricsFocus({
    focus: followFocus,
    currentBlock,
    currentLine,
    blockLineCount: (() => {
      const block = blocks[currentBlock];
      return block && block.section !== null ? (doc?.sections[block.section]?.lines.length ?? 0) : 0;
    })(),
  });
  const { markManualScroll } = useLyricsFollow(
    scrollerRef,
    focus.anchor,
    currentLine === null || currentBlock < 0 ? null : `${currentBlock}-${currentLine}`,
    [fontScale, showChords, chartStyle],
  );

  const changeFont = (step: 1 | -1) => {
    const index = FONT_SCALES.indexOf(fontScale);
    const next = FONT_SCALES[Math.min(FONT_SCALES.length - 1, Math.max(0, index + step))];
    setFontScale(next);
    store(FONT_SCALE_KEY, String(next));
  };

  const toggleChords = () => {
    setShowChords((current) => {
      store(SHOW_CHORDS_KEY, String(!current));
      return !current;
    });
  };

  const save = useCallback(
    async (next: SongChart | null) => {
      if (!region) return;
      setBusy(true);
      try {
        await onChartChange(region.id, next);
      } finally {
        setBusy(false);
      }
    },
    [onChartChange, region],
  );

  const secondsPerBeatAt = useCallback(
    (seconds: number) => 60 / Math.max(1, getEffectiveBpmAt(song, seconds)),
    [song],
  );

  const barSecondsAt = useMemo(() => barSecondsAtFor(song), [song]);

  const simpleEditor = FEATURE_FLAGS.simpleLyricsEditor;
  const openEditor = (initialMode?: ChartEditorMode) => {
    if (!region || !canEdit) return;
    useChartEditorStore.getState().open({ region, markers, chart, secondsPerBeatAt, barSecondsAt, onSave: save, initialMode });
  };
  // Planning Center: the picked sheet opens the editor with "Ajustar a la
  // secuencia" (ChartImportHost), and saves through this panel.
  const sourcesAvailable = useChartSourcesAvailable();
  const openPlanningCenter = () => {
    if (!region || !canEdit) return;
    useChartImportStore.getState().open({
      region,
      markers: [...markers],
      chart,
      onPicked: (input) =>
        useChartEditorStore.getState().open({ region, markers, chart, secondsPerBeatAt, barSecondsAt, onSave: save, initialImport: input }),
    });
  };
  // Editar › Letra: abrir con el editor a la vista.
  const openEditorRef = useRef(openEditor);
  openEditorRef.current = openEditor;
  useEffect(() => {
    if (startEditing) openEditorRef.current();
  }, [startEditing]);

  const errorMessage = (cause: unknown, fileName: string) => {
    const message = cause instanceof Error ? cause.message : String(cause);
    if (message === "chart-pdf-no-text") return t("liveChart.pdfNoText");
    if (message.startsWith("chart-file-too-large:")) {
      return t("liveChart.fileTooLarge", { size: message.split(":")[1] });
    }
    return t("liveChart.importUnreadable", { name: fileName });
  };

  const importFile = async (file: File) => {
    if (!region) return;
    setError(null);
    setBusy(true);
    try {
      // Like Planning Center and the editor's own import: the sheet opens in
      // the editor with "Ajustar a la secuencia", never linked blind.
      const text = await chordProFromFile(file);
      useChartEditorStore.getState().open({
        region,
        markers,
        chart,
        secondsPerBeatAt,
        barSecondsAt,
        onSave: save,
        initialImport: { imported: { title: region.name, text } },
      });
    } catch (cause) {
      void recordFlowFailure("charts", cause);
      setError(errorMessage(cause, file.name));
    } finally {
      setBusy(false);
    }
  };

  const handleFile = (event: ChangeEvent<HTMLInputElement>) => {
    const input = event.target;
    const file = input.files?.[0];
    if (!file) return;
    // Cleared once read, so picking the same file again still fires `change`.
    void importFile(file).finally(() => {
      input.value = "";
    });
  };

  const startRecording = () => setRecording(new Map());
  const stopRecording = () => {
    const recorded = recording;
    setRecording(null);
    if (!chart || !recorded || recorded.size === 0) return;
    void save({ ...chart, links: applyLineRecording(chart.links, recorded) });
  };
  const tapNextLine = () => {
    if (!recording || !doc || playback.markerId === null || playback.markerStartSeconds === null) return;
    if (playback.section === null || playback.line === null) return;
    const secondsPerBeat = 60 / Math.max(1, getEffectiveBpmAt(song, playback.markerStartSeconds));
    const beat = (positionSecondsRef.current - playback.markerStartSeconds) / secondsPerBeat;
    setRecording(
      recordLineTap(recording, playback.markerId, beat, doc.sections[playback.section].lines.length),
    );
  };


  return (
    <section
      className={`lt-live-chart${expanded ? " is-expanded" : ""}`}
      aria-label={t("liveChart.title")}
      style={panelStyle}
    >
      <div className="lt-live-chart-toolbar">
        <div className="lt-live-chart-heading">
          <small>{t("liveChart.title")}</small>
          <strong>{doc?.title || region?.name || "—"}</strong>
        </div>
        <div className="lt-live-chart-tools lt-bottom-controls">
          {doc ? (
            <>
              {guestChords ? (
                <button
                  type="button"
                  className={`lt-icon-button${personalOpen ? " is-active" : ""}`}
                  aria-pressed={personalOpen}
                  onClick={() => setPersonalOpen((open) => !open)}
                  aria-label={t("networkSession.guest.chords")}
                  title={t("networkSession.guest.chords")}
                >
                  <span className="material-symbols-outlined" aria-hidden="true">tune</span>
                </button>
              ) : null}
              <button type="button" className="lt-icon-button" onClick={() => changeFont(-1)} aria-label={t("liveChart.smaller")} title={t("liveChart.smaller")}>
                <span className="material-symbols-outlined" aria-hidden="true">text_decrease</span>
              </button>
              <button type="button" className="lt-icon-button" onClick={() => changeFont(1)} aria-label={t("liveChart.bigger")} title={t("liveChart.bigger")}>
                <span className="material-symbols-outlined" aria-hidden="true">text_increase</span>
              </button>
              <button
                type="button"
                className={`lt-icon-button${showChords ? " is-active" : ""}`}
                aria-pressed={showChords}
                onClick={toggleChords}
                aria-label={t("liveChart.showChords")}
                title={t("liveChart.showChords")}
              >
                <span className="material-symbols-outlined" aria-hidden="true">music_note</span>
              </button>
              <ChartStyleMenu />
              <LyricsFollowMenu
                general={generalFollow}
                song={chart?.follow?.focus ?? null}
                onGeneral={useGeneralFollowStore.getState().set}
                onSong={chart && canEdit ? (focus) => void save(withFollow(chart, focus)) : null}
              />
              {canEdit ? (
              <button
                type="button"
                className={`lt-icon-button${recording ? " is-recording" : ""}`}
                aria-pressed={recording !== null}
                onClick={recording ? stopRecording : startRecording}
                aria-label={recording ? t("liveChart.stopRecording") : t("liveChart.recordTimes")}
                title={recording ? t("liveChart.stopRecording") : t("liveChart.recordTimes")}
              >
                <span className="material-symbols-outlined" aria-hidden="true">
                  {recording ? "stop_circle" : "radio_button_checked"}
                </span>
              </button>
              ) : null}
            </>
          ) : null}
          {region && canEdit ? (
            <button
              type="button"
              className="lt-icon-button"
              onClick={() => openEditor()}
              aria-label={t("liveChart.edit")}
              title={t("liveChart.edit")}
            >
              <span className="material-symbols-outlined" aria-hidden="true">edit_note</span>
            </button>
          ) : null}
          <button
            type="button"
            className={`lt-icon-button${expanded ? " is-active" : ""}`}
            aria-pressed={expanded}
            onClick={onToggleExpanded}
            aria-label={expanded ? t("liveChart.collapse") : t("liveChart.expand")}
            title={expanded ? t("liveChart.collapse") : t("liveChart.expand")}
          >
            <span className="material-symbols-outlined" aria-hidden="true">
              {expanded ? "close_fullscreen" : "open_in_full"}
            </span>
          </button>
          <button
            type="button"
            className="lt-icon-button"
            onClick={onClose}
            aria-label={t("liveChart.hide")}
            title={t("liveChart.hide")}
          >
            <span className="material-symbols-outlined" aria-hidden="true">close</span>
          </button>
        </div>
      </div>

      {guestChords && personalOpen && doc ? (
        <PersonalChordsBar
          prefs={personal.prefs}
          accidentals={personal.accidentals}
          onPrefsChange={personal.setPrefs}
          onAccidentalsChange={personal.setAccidentals}
        />
      ) : null}

      {recording ? (
        <div className="lt-live-chart-recorder">
          <span>{t("liveChart.recordingHint")}</span>
          <button
            type="button"
            className="lt-live-chart-tap"
            onClick={tapNextLine}
            disabled={currentLine === null}
          >
            <span className="material-symbols-outlined" aria-hidden="true">keyboard_double_arrow_down</span>
            {t("liveChart.nextLine")}
          </button>
        </div>
      ) : null}

      <DismissibleError message={error} onDismiss={() => setError(null)} />

      {!region ? (
        <div className="lt-live-chart-empty">
          <p>{t("liveChart.noSong")}</p>
        </div>
      ) : !doc ? (
        <div className="lt-live-chart-empty">
          <span className="material-symbols-outlined" aria-hidden="true">lyrics</span>
          <p>{t("liveChart.empty", { song: region.name })}</p>
          {canEdit ? (
          <>
          <div className="lt-live-chart-empty-actions">
            <button type="button" className="lt-live-chart-action is-primary" disabled={busy} onClick={() => fileInputRef.current?.click()}>
              <span className="material-symbols-outlined" aria-hidden="true">upload_file</span>
              {t("liveChart.importFile")}
            </button>
            {sourcesAvailable ? (
              <button type="button" className="lt-live-chart-action" disabled={busy} onClick={openPlanningCenter}>
                <span className="material-symbols-outlined" aria-hidden="true">library_music</span>
                {t("chartSources.import.open")}
              </button>
            ) : null}
            <button type="button" className="lt-live-chart-action" disabled={busy} onClick={() => openEditor(simpleEditor ? "simple" : undefined)}>
              <span className="material-symbols-outlined" aria-hidden="true">edit_note</span>
              {simpleEditor ? t("simpleLyrics.write") : t("liveChart.pasteText")}
            </button>
          </div>
          <small>{t("liveChart.formats")}</small>
          </>
          ) : null}
        </div>
      ) : (
        <div
          ref={attachScroller}
          className="lt-live-chart-scroller"
          onWheel={markManualScroll}
          onTouchStart={markManualScroll}
          onTouchMove={markManualScroll}
          onPointerDown={markManualScroll}
          data-testid="live-chart-scroller"
        >
          {markers.length === 0 ? <p className="lt-live-chart-hint">{t("liveChart.noMarkers")}</p> : null}
          {blocks.map((block, blockIndex) => {
            const isCurrent = blockIndex === currentBlock;
            const blockDoc = docAt(markerStarts.get(block.markerId) ?? region?.startSeconds ?? 0) ?? doc;
            const section = block.section === null ? null : blockDoc.sections[block.section];
            const sheetLabel = section?.label && section.label.toLowerCase() !== block.label.toLowerCase() ? section.label : null;
            return (
              <div
                key={block.key}
                data-block-key={block.key}
                className={`lt-chart-section${isCurrent ? " is-current" : ""}${blockIndex < currentBlock ? " is-past" : ""}${block.queued ? " is-queued" : ""}${block.looped ? " is-looped" : ""}${section ? "" : " is-unlinked"}`}
              >
                <h3 className="lt-chart-section-label" data-line-key={`${blockIndex}-head`}>
                  {block.queued && blockIndex > 0 && !blocks[blockIndex - 1].queued ? (
                    <em className="lt-chart-jump-badge">{t("liveChart.jump")}</em>
                  ) : block.looped ? (
                    <em className="lt-chart-jump-badge is-vamp">
                      <span className="material-symbols-outlined" aria-hidden="true">repeat</span>
                      {t("liveChart.vamp")}
                    </em>
                  ) : null}
                  {block.label}
                  {sheetLabel ? <small>{sheetLabel}</small> : null}
                </h3>
                {section?.lines.map((line, lineIndex) => (
                  <ChartLineView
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
          <div ref={tailRef} className="lt-live-chart-tail" aria-hidden="true" />
        </div>
      )}

      {expanded && songs ? (
        <ChartFullscreenDock
          song={song}
          region={region}
          positionSecondsRef={positionSecondsRef}
          onSelectSong={songs.onSelectSong}
          onPlaySong={songs.onPlaySong}
        />
      ) : null}

      <input
        ref={fileInputRef}
        type="file"
        accept={CHART_FILE_ACCEPT}
        hidden
        onChange={handleFile}
        data-testid="live-chart-file-input"
      />

    </section>
  );
});
