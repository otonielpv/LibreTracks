import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import {
  markerCategory,
  markerColor,
  type SongRegionSummary,
  type SongView,
  type WaveformSummaryDto,
} from "@libretracks/shared/models";

import { DRAG_THRESHOLD_PX } from "../constants";
import { cancelGatedFrame, markFrameActivity, requestGatedFrame, useFrameGateWake } from "../frameGate";
import type { ShortcutActionId } from "../keyboard/actions";
import { useTransportStore } from "../store";
import { SnapIcon } from "../timeline/SnapIcon";
import { useTimelineUIStore } from "../uiStore";
import {
  barGridTicksInSong,
  barStartsInSong,
  nearestBarIndex,
  resolveSongSeekSeconds,
  stepBar,
} from "./sectionScrubModel";
import { buildSongOverviewPeaks, songOverviewClipsKey, songOverviewSummariesKey } from "./songOverviewPeaks";

/** Bars across the view at the default zoom (Playback shows a few bars). */
const DEFAULT_VISIBLE_BARS = 8;
const MIN_VISIBLE_BARS = 2;
const MAX_VISIBLE_BARS = 64;
/** Widest canvas we draw; wider content is stretched (iOS canvas limits). */
const MAX_CANVAS_PX = 8192;
const WAVEFORM_DETAIL_FACTOR = 2;

/** What the overlay needs to place things on the waveform. */
export type ScrubGeometry = {
  /** x in the layer of a moment of the song. */
  xOf: (seconds: number) => number;
  pxPerSecond: number;
};

/** What a mode's buttons can do with the line. */
export type ScrubControls = {
  /** The moment under the centre line (on a bar after a swipe). */
  cursorSeconds: () => number;
};

type SongScrubViewProps = {
  song: SongView;
  region: SongRegionSummary;
  waveformSummaries: Readonly<Record<string, WaveformSummaryDto>>;
  positionSecondsRef: { readonly current: number };
  onSeek: (seconds: number) => void;
  /** The DAW's shortcut dispatcher: play/pause is its action. */
  runShortcutAction: (action: ShortcutActionId) => void;
  /** Drawn on the waveform, scrolling with it (sections, cues, clips…). */
  overlay?: (geometry: ScrubGeometry) => ReactNode;
  /** The mode's own buttons, after the shared ones. */
  actions?: (controls: ScrubControls) => ReactNode;
  className?: string;
};

/**
 * The song's waveform the way Playback edits it on a phone: zoomed to a few
 * bars and swiped under a fixed centre line. Releasing the swipe puts the
 * line on the nearest bar and the playhead there; while the song plays the
 * view follows the playhead; play/pause plays from the line. Sections,
 * cues, automation and MIDI each draw their own marks on it and bring their
 * own buttons (`overlay`, `actions`).
 *
 * Panning only moves one layer with a transform (no React render per frame).
 */
function SongScrubViewComponent({
  song,
  region,
  waveformSummaries,
  positionSecondsRef,
  onSeek,
  runShortcutAction,
  overlay,
  actions,
  className,
}: SongScrubViewProps) {
  const { t } = useTranslation();
  const { canControl } = useNetworkPermissions();
  useFrameGateWake();
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const layerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const barLabelRef = useRef<HTMLOutputElement | null>(null);
  const [widthPx, setWidthPx] = useState(0);
  const [visibleBars, setVisibleBars] = useState(DEFAULT_VISIBLE_BARS);
  const playing = useTransportStore((state) => state.playback?.playbackState === "playing");
  const snapEnabled = useTimelineUIStore((state) => state.snapEnabled);
  const toggleSnap = useTimelineUIStore((state) => state.toggleSnapEnabled);
  // A pinch writes the zoom at most once per frame.
  const pendingBarsRef = useRef<number | null>(null);
  const visibleBarsRef = useRef(visibleBars);
  visibleBarsRef.current = visibleBars;

  const bars = useMemo(() => barStartsInSong(song, region), [song, region]);
  const firstBarSeconds = (bars[1] ?? region.endSeconds) - (bars[0] ?? region.startSeconds);
  const duration = Math.max(0.001, region.endSeconds - region.startSeconds);
  const pxPerSecond = widthPx > 0 ? widthPx / Math.max(0.001, visibleBars * firstBarSeconds) : 0;
  const contentWidthFor = (barsVisible: number) =>
    (duration * widthPx) / Math.max(0.001, barsVisible * firstBarSeconds);
  const contentWidth = contentWidthFor(visibleBars);
  const gridTicks = useMemo(
    () => barGridTicksInSong(song, region, contentWidth),
    [contentWidth, region, song],
  );

  // Where the centre line is, in song seconds. A ref: panning never renders.
  const cursorRef = useRef(positionSecondsRef.current);
  const panningRef = useRef(false);
  const lastPositionRef = useRef(Number.NaN);
  const geometryRef = useRef({ pxPerSecond, widthPx, bars, region });
  geometryRef.current = { pxPerSecond, widthPx, bars, region };

  const clampToSong = useCallback(
    (seconds: number) => Math.max(region.startSeconds, Math.min(region.endSeconds - 0.001, seconds)),
    [region.endSeconds, region.startSeconds],
  );

  /** Puts the layer so the cursor sits under the centre line. */
  const applyCursor = useCallback(() => {
    const { pxPerSecond: pps, widthPx: width, bars: barList, region: bounds } = geometryRef.current;
    const layer = layerRef.current;
    if (layer) {
      const offset = width / 2 - (cursorRef.current - bounds.startSeconds) * pps;
      layer.style.setProperty("transform", `translate3d(${offset}px, 0, 0)`);
    }
    const label = barLabelRef.current;
    if (label) {
      const index = nearestBarIndex(barList, cursorRef.current, { floor: true });
      label.textContent = t("setlistView.sections.barLabel", { bar: index + 1 });
    }
  }, [t]);

  useLayoutEffect(() => {
    const element = viewportRef.current;
    if (!element) return;
    setWidthPx(element.clientWidth);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[entries.length - 1]?.contentRect;
      if (rect) setWidthPx(Math.round(rect.width));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useLayoutEffect(() => {
    cursorRef.current = clampToSong(cursorRef.current);
    applyCursor();
  }, [applyCursor, clampToSong, pxPerSecond, widthPx]);

  // Follow the playhead (playing, or a seek from elsewhere) unless the
  // finger is on the waveform.
  useEffect(() => {
    let frameId = 0;
    const frame = () => {
      const position = positionSecondsRef.current;
      if (!playing) {
        lastPositionRef.current = Number.NaN;
      } else if (!panningRef.current && position !== lastPositionRef.current) {
        lastPositionRef.current = position;
        if (position >= region.startSeconds && position < region.endSeconds) {
          cursorRef.current = position;
          applyCursor();
          markFrameActivity();
        }
      }
      frameId = requestGatedFrame(frame);
    };
    frameId = requestGatedFrame(frame);
    return () => cancelGatedFrame(frameId);
  }, [applyCursor, playing, positionSecondsRef, region.endSeconds, region.startSeconds]);

  // The waveform of the whole song, drawn once per zoom/content change.
  const clipsKey = songOverviewClipsKey(song.clips, region);
  const summariesKey = songOverviewSummariesKey(song.clips, waveformSummaries);
  const canvasWidth = Math.max(1, Math.min(MAX_CANVAS_PX, Math.round(contentWidth)));
  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || contentWidth <= 0) return;
    const height = Math.max(1, canvas.clientHeight || 120);
    canvas.width = canvasWidth;
    canvas.height = height;
    const context = canvas.getContext?.("2d");
    if (!context) return;
    const peakCount = Math.min(MAX_CANVAS_PX * WAVEFORM_DETAIL_FACTOR, canvasWidth * WAVEFORM_DETAIL_FACTOR);
    const peaks = buildSongOverviewPeaks(song.clips, waveformSummaries, region, peakCount);
    context.clearRect(0, 0, canvasWidth, height);
    context.fillStyle = "rgb(186 202 197 / 0.62)";
    const mid = height / 2;
    const bucketWidth = canvasWidth / Math.max(1, peaks.length);
    for (let index = 0; index < peaks.length; index += 1) {
      const half = Math.max(0.5, peaks[index] * mid * 0.92);
      context.fillRect(index * bucketWidth, mid - half, Math.max(0.5, bucketWidth), half * 2);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canvasWidth, clipsKey, summariesKey, region.startSeconds, region.endSeconds]);

  const commitCursor = (
    seconds: number,
    gridWidthPx = contentWidth,
    updateLayer = true,
  ) => {
    const snapped = resolveSongSeekSeconds(song, region, seconds, snapEnabled, gridWidthPx);
    cursorRef.current = clampToSong(snapped);
    lastPositionRef.current = cursorRef.current;
    if (updateLayer) applyCursor();
    if (canControl) onSeek(cursorRef.current);
  };

  // Fingers on the waveform: one swipes, two pinch the zoom (the DAW's
  // gestures); the zoom stays around the centre line.
  const pointersRef = useRef(new Map<number, number>());
  const pinchRef = useRef<{ distance: number; bars: number } | null>(null);
  const startPan = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || pxPerSecond <= 0) return;
    const pointers = pointersRef.current;
    pointers.set(event.pointerId, event.clientX);
    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      pinchRef.current = { distance: Math.abs(a - b), bars: visibleBarsRef.current };
      pendingBarsRef.current = null;
      return;
    }
    if (pointers.size > 2) return;
    const startX = event.clientX;
    const startCursor = cursorRef.current;
    let moved = false;
    let panned = false;
    const onMove = (moveEvent: PointerEvent) => {
      if (!pointers.has(moveEvent.pointerId)) return;
      pointers.set(moveEvent.pointerId, moveEvent.clientX);
      const pinch = pinchRef.current;
      if (pinch && pointers.size === 2) {
        moved = true;
        panningRef.current = true;
        const [a, b] = [...pointers.values()];
        const distance = Math.abs(a - b);
        if (pinch.distance > 0 && distance > 0) {
          const next = Math.max(MIN_VISIBLE_BARS, Math.min(MAX_VISIBLE_BARS, (pinch.bars * pinch.distance) / distance));
          pendingBarsRef.current = next;
          const scale = pinch.bars / next;
          const { widthPx: width, pxPerSecond: pps, region: bounds } = geometryRef.current;
          const offset = width / 2 - (cursorRef.current - bounds.startSeconds) * pps * scale;
          layerRef.current?.style.setProperty(
            "transform",
            `translate3d(${offset}px, 0, 0) scaleX(${scale})`,
          );
          markFrameActivity();
        }
        return;
      }
      const dx = moveEvent.clientX - startX;
      if (!moved && Math.abs(dx) < DRAG_THRESHOLD_PX) return;
      moved = true;
      panned = true;
      panningRef.current = true;
      cursorRef.current = clampToSong(startCursor - dx / geometryRef.current.pxPerSecond);
      applyCursor();
    };
    const detach = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
    };
    const onUp = (upEvent: PointerEvent) => {
      if (!pointers.delete(upEvent.pointerId) || pointers.size > 0) return;
      detach();
      const pinch = pinchRef.current;
      const pinched = pinch !== null;
      const nextBars = pinch
        ? pendingBarsRef.current ?? pinch.bars
        : visibleBarsRef.current;
      pinchRef.current = null;
      pendingBarsRef.current = null;
      panningRef.current = false;
      if (pinched && nextBars !== visibleBarsRef.current) setVisibleBars(nextBars);
      if (panned) {
        commitCursor(cursorRef.current, contentWidthFor(nextBars), !pinched);
      } else if (pinched && nextBars === visibleBarsRef.current) {
        applyCursor();
      }
    };
    const onCancel = (cancelEvent: PointerEvent) => {
      if (!pointers.delete(cancelEvent.pointerId) || pointers.size > 0) return;
      detach();
      const pinch = pinchRef.current;
      pinchRef.current = null;
      pendingBarsRef.current = null;
      panningRef.current = false;
      if (pinch && pinch.bars !== visibleBarsRef.current) setVisibleBars(pinch.bars);
      cursorRef.current = startCursor;
      applyCursor();
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  };

  const stepCursor = (direction: -1 | 1) => {
    const target = stepBar(bars, cursorRef.current, direction);
    if (target !== null) commitCursor(target);
  };

  const geometry: ScrubGeometry = {
    xOf: (seconds) => (seconds - region.startSeconds) * pxPerSecond,
    pxPerSecond,
  };
  const labelEvery = Math.max(1, Math.ceil(44 / Math.max(1, firstBarSeconds * pxPerSecond)));

  return (
    <div className={`lt-setlist-scrub${className ? ` ${className}` : ""}`}>
      <div
        ref={viewportRef}
        className="lt-setlist-scrub-viewport"
        aria-label={t("setlistView.sections.scrubHint")}
        title={t("setlistView.sections.scrubHint")}
        onPointerDown={startPan}
      >
        <div
          ref={layerRef}
          className="lt-setlist-scrub-layer"
          style={{ width: `${contentWidth}px` } as CSSProperties}
        >
          <div className="lt-setlist-scrub-ruler" aria-hidden="true">
            {gridTicks.map((tick) =>
              tick.kind === "bar" ? (
                <span
                  key={`${tick.kind}:${tick.seconds}`}
                  className="lt-setlist-scrub-tick"
                  style={{ left: `${geometry.xOf(tick.seconds)}px` }}
                >
                  {tick.barIndex % labelEvery === 0 ? tick.barIndex + 1 : null}
                </span>
              ) : (
                <span
                  key={`${tick.kind}:${tick.seconds}`}
                  className={`lt-setlist-scrub-subtick is-${tick.kind}`}
                  style={{ left: `${geometry.xOf(tick.seconds)}px` }}
                />
              ),
            )}
          </div>
          {song.sectionMarkers
            .filter(
              (marker) =>
                markerCategory(marker) === "section" &&
                marker.startSeconds >= region.startSeconds &&
                marker.startSeconds < region.endSeconds,
            )
            .sort((left, right) => left.startSeconds - right.startSeconds)
            .map((marker) => (
              <span
                key={marker.id}
                className="lt-setlist-scrub-section-guide"
                role="img"
                aria-label={marker.name}
                title={marker.name}
                style={{
                  left: `${geometry.xOf(marker.startSeconds)}px`,
                  "--lt-setlist-block-color": markerColor(marker),
                } as CSSProperties}
              >
                {marker.name}
              </span>
            ))}
          <canvas ref={canvasRef} className="lt-setlist-scrub-canvas" aria-hidden="true" />
          {overlay?.(geometry)}
        </div>
        <div className="lt-setlist-scrub-cursor" aria-hidden="true" />
        <output ref={barLabelRef} className="lt-setlist-scrub-bar" aria-live="polite" />
      </div>
      <div className="lt-setlist-scrub-bar-row" role="toolbar" aria-label={t("setlistView.sections.actions")}>
        <button
          type="button"
          className={`lt-setlist-settings-button${playing ? " is-active" : ""}`}
          aria-label={t(playing ? "setlistView.scrub.pause" : "setlistView.scrub.play")}
          title={t(playing ? "setlistView.scrub.pause" : "setlistView.scrub.play")}
          disabled={!canControl}
          onClick={() => runShortcutAction("transport.playPause")}
        >
          <span className="material-symbols-outlined" aria-hidden="true">{playing ? "pause" : "play_arrow"}</span>
        </button>
        <button type="button" className="lt-setlist-settings-button" aria-label={t("setlistView.sections.prevBar")} title={t("setlistView.sections.prevBar")} disabled={!canControl} onClick={() => stepCursor(-1)}>
          <span className="material-symbols-outlined" aria-hidden="true">first_page</span>
        </button>
        <button type="button" className="lt-setlist-settings-button" aria-label={t("setlistView.sections.nextBar")} title={t("setlistView.sections.nextBar")} disabled={!canControl} onClick={() => stepCursor(1)}>
          <span className="material-symbols-outlined" aria-hidden="true">last_page</span>
        </button>
        {actions?.({ cursorSeconds: () => cursorRef.current })}
        <span className="lt-setlist-lanes-toolbar-gap" />
        {/* The DAW toolbar's own toggle: same magnet, same labels, same store. */}
        <button
          type="button"
          className={`lt-setlist-settings-button${snapEnabled ? " is-active" : ""}`}
          aria-pressed={snapEnabled}
          aria-label={t(snapEnabled ? "timelineToolbar.disableSnap" : "timelineToolbar.enableSnap")}
          title={t(snapEnabled ? "timelineToolbar.disableSnap" : "timelineToolbar.enableSnap")}
          onClick={toggleSnap}
        >
          <SnapIcon enabled={snapEnabled} size={20} />
        </button>
        <button type="button" className="lt-setlist-settings-button" aria-label={t("setlistView.lanes.zoomOut")} title={t("setlistView.lanes.zoomOut")} disabled={visibleBars >= MAX_VISIBLE_BARS} onClick={() => setVisibleBars((value) => Math.min(MAX_VISIBLE_BARS, Math.round(value * 2)))}>
          −
        </button>
        <button type="button" className="lt-setlist-settings-button" aria-label={t("setlistView.lanes.zoomIn")} title={t("setlistView.lanes.zoomIn")} disabled={visibleBars <= MIN_VISIBLE_BARS} onClick={() => setVisibleBars((value) => Math.max(MIN_VISIBLE_BARS, Math.round(value / 2)))}>
          +
        </button>
      </div>
      <ScrollHint />
    </div>
  );
}

export const SongScrubView = memo(SongScrubViewComponent);
