import {
  useEffect,
  useMemo,
  useRef,
  type MutableRefObject,
  type ReactNode,
  type RefObject,
} from "react";

import type {
  ActiveVampSummary,
  PendingAutomationCueSummary,
  PendingJumpSummary,
  RulerMarkerRef,
  SectionMarkerSummary,
  SongRegionSummary,
  TempoMarkerSummary,
  TimeSignatureMarkerSummary,
  SongView,
  WaveformSummaryDto,
} from "../desktopApi";
import type {
  TimelineClipSummary,
  TimelineTrackSummary,
} from "../library/pendingAudioImports";
import {
  InputManager,
  type TimelineNavigationScheme,
} from "../Renderer/InputManager";
import type { MarkerMovePreview } from "./useMarkerMoveDrag";
import {
  drawGridLines,
  drawRulerBackgroundLayer,
} from "../Renderer/drawBackground";
import {
  drawRulerForegroundLayer,
  shouldShowAutomationJumpFeedback,
} from "../Renderer/drawForeground";
import { markerCategory } from "../markerKinds";
import {
  buildTrackStructureSignature,
  drawTrackCanvasBackground,
  drainWaveformTileWork,
  drawTrackClipsLayer,
} from "../Renderer/drawTracks";
import {
  TimelineRenderer,
  type TimelineViewportMetrics,
  type TrackSceneSnapshot,
} from "../Renderer/TimelineRenderer";
import {
  TRACK_HEIGHT_MAX,
  TRACK_HEIGHT_MIN,
  TRACK_HEIGHT_STEP,
} from "../constants";
import { BASE_PIXELS_PER_SECOND, type TimelineGrid } from "./timelineMath";
import { useGridIntensity } from "../../../shared/gridIntensity";
import { DEFAULT_THEME_ID, useThemeId } from "../../../shared/theme";
import { secondsToScreenX } from "./timelineMath";
import type { TrackRowLayout } from "../tracks/trackLayout";
import {
  canvasSubpixelOffsetX,
  timelineCanvasPixelRatio,
  timelineVisibleTrackHeight,
} from "../Renderer/canvasPixelRatio";
import { intersectVisibleBounds } from "../Renderer/gestureBounds";
import type { AreaSelectGesture } from "../mobile/MobileTimelineNavigation";
import { createTimelineVerticalScroller } from "./timelineVerticalScroll";
import { isMobileApp } from "../desktopApi";
import { consumeVideoRepaint } from "../video/videoCanvasState";
import { consumeClipFadeRepaint } from "../clipFades/clipFadeCanvasState";
import { consumeClipTrimRepaint } from "../clipTrim/clipTrimDrag";
import { consumeClipVolumeRepaint } from "../clipVolume/clipVolumeStore";
import { useTimelineUIStore } from "../uiStore";
import {
  cancelGatedFrame,
  markFrameActivity,
  requestGatedFrame,
  useFrameGateWake,
} from "../frameGate";

type RulerCanvasProps = {
  width: number;
  height: number;
  trackHeight: number;
  cameraXRef: MutableRefObject<number>;
  pixelsPerSecond: number;
  livePixelsPerSecondRef: MutableRefObject<number>;
  timelineGrid: TimelineGrid;
  regions: SongRegionSummary[];
  markers: SectionMarkerSummary[];
  tempoMarkers: TempoMarkerSummary[];
  timeSignatureMarkers: TimeSignatureMarkerSummary[];
  selectedRegionId: string | null;
  /** Ids de las marcas seleccionadas, de cualquier tipo (seleccion multiple). */
  selectedMarkerIds: readonly string[];
  pendingMarkerJump: PendingJumpSummary | null;
  pendingAutomationCue: PendingAutomationCueSummary | null;
  activeVamp: ActiveVampSummary | null;
  playheadSecondsRef: MutableRefObject<number>;
  playheadDragRef: MutableRefObject<{ currentSeconds: number } | null>;
  /**
   * Arrastre de marca en vuelo, leído por ref y aplicado AL DIBUJAR.
   *
   * Mismo contrato que `playheadDragRef`: la posición cambia en cada
   * `pointermove` y pasarla por props costaría un render del panel por frame.
   * El bucle sustituye la marca arrastrada por su posición y carril de
   * previsualización justo antes de pintar.
   */
  markerMovePreviewRef?: MutableRefObject<MarkerMovePreview>;
  interactionContainerRef: RefObject<HTMLDivElement | null>;
  canNativeZoom: boolean;
  navigationScheme: TimelineNavigationScheme;
  onNativeCameraXPreview: (cameraX: number) => number;
  onNativeCameraXCommit: (cameraX: number) => void;
  onNativeZoomPreview: (
    nextZoomLevel: number,
    anchorViewportX: number,
  ) => {
    cameraX: number;
    zoomLevel: number;
  } | null;
  onNativeZoomCommit: (view: { cameraX: number; zoomLevel: number }) => void;
  onNativeTrackHeightChange: (trackHeight: number) => void;
  children?: ReactNode;
};

type TrackCanvasProps = {
  width: number;
  height: number;
  trackHeight: number;
  trackLayout: TrackRowLayout;
  song: SongView;
  visibleTracks: TimelineTrackSummary[];
  clipsByTrack: Record<string, TimelineClipSummary[]>;
  waveformCache: Record<string, WaveformSummaryDto>;
  cameraXRef: MutableRefObject<number>;
  pixelsPerSecond: number;
  livePixelsPerSecondRef: MutableRefObject<number>;
  scrollViewportRef: RefObject<HTMLDivElement | null>;
  interactionContainerRef: RefObject<HTMLDivElement | null>;
  /** Height of the sticky ruler row, which shares the scroll viewport. */
  rulerHeight: number;
  timelineGrid: TimelineGrid;
  selectedClipId: string | null;
  selectedClipIds: string[];
  /** Tactil: true si el toque cae sobre algo ya seleccionado (mover, no navegar). */
  onTouchShouldEdit?: (clientX: number, clientY: number, target: EventTarget | null) => boolean;
  /** Tactil: toque sin arrastre; selecciona el clip bajo el dedo o limpia. */
  onTouchTap?: (clientX: number, clientY: number, target: EventTarget | null) => void;
  /** Tactil: recuadro de seleccion por area (ver mobile/areaSelection). */
  touchAreaSelect?: AreaSelectGesture;
  clipPreviewSecondsRef: MutableRefObject<Record<string, number>>;
  clipPreviewTrackIdRef: MutableRefObject<Record<string, string>>;
  trackHeightForInput: number;
  canNativeZoom: boolean;
  navigationScheme: TimelineNavigationScheme;
  onNativeCameraXPreview: (cameraX: number) => number;
  onNativeCameraXCommit: (cameraX: number) => void;
  onNativeZoomPreview: (
    nextZoomLevel: number,
    anchorViewportX: number,
  ) => {
    cameraX: number;
    zoomLevel: number;
  } | null;
  onNativeZoomCommit: (view: { cameraX: number; zoomLevel: number }) => void;
  onNativeTrackHeightChange: (trackHeight: number) => void;
  /** Alt + wheel over a lane. `localY` is inside the track area; `deltaPx` is
   * how much taller the row under it should get (negative to shrink). */
  onNativeTrackRowHeightStep: (localY: number, deltaPx: number) => void;
};

/** Mete la intensidad de la rejilla en el grid y lo renueva al cambiar de
 * tema. Un objeto nuevo es justo lo que hace falta: el renderer y el ruler
 * repintan cuando cambia la identidad de `timelineGrid`, y los colores de
 * acento del canvas se leen de shared/theme en cada pintado. */
function useGridWithIntensity(grid: TimelineGrid): TimelineGrid {
  const intensity = useGridIntensity();
  const themeId = useThemeId();
  return useMemo(
    () =>
      intensity === 1 && themeId === DEFAULT_THEME_ID
        ? grid
        : { ...grid, lineIntensity: intensity },
    [grid, intensity, themeId],
  );
}

function isRenderableCanvasSize(value: number) {
  return Number.isFinite(value) && value > 0;
}

function shouldSkipCanvas2D() {
  return (
    (typeof globalThis === "object" && "__vitest_worker__" in globalThis) ||
    (typeof navigator !== "undefined" &&
      typeof navigator.userAgent === "string" &&
      navigator.userAgent.toLowerCase().includes("jsdom"))
  );
}

function setupCanvas(canvas: HTMLCanvasElement, width: number, height: number) {
  if (shouldSkipCanvas2D()) {
    return null;
  }

  const dpr = timelineCanvasPixelRatio();
  const displayWidth = Math.max(1, Math.round(width));
  const displayHeight = Math.max(1, Math.round(height));
  const nextWidth = Math.max(1, Math.round(displayWidth * dpr));
  const nextHeight = Math.max(1, Math.round(displayHeight * dpr));

  if (canvas.width !== nextWidth || canvas.height !== nextHeight) {
    canvas.width = nextWidth;
    canvas.height = nextHeight;
  }

  canvas.style.width = `${displayWidth}px`;
  canvas.style.height = `${displayHeight}px`;

  let context: CanvasRenderingContext2D | null = null;
  try {
    context = canvas.getContext("2d");
  } catch {
    return null;
  }

  if (!context) {
    return null;
  }

  context.setTransform(dpr, 0, 0, dpr, 0, 0);
  return context;
}

function safeGetCanvasContext(canvas: HTMLCanvasElement) {
  if (shouldSkipCanvas2D()) {
    return null;
  }

  try {
    return canvas.getContext("2d");
  } catch {
    return null;
  }
}

function formatClipSignatureNumber(value: number | null | undefined) {
  return (
    typeof value === "number" && Number.isFinite(value) ? value : 0
  ).toFixed(6);
}

function buildClipSceneSignature(
  clipsByTrack: Record<string, TimelineClipSummary[]>,
) {
  return Object.keys(clipsByTrack)
    .sort()
    .map(
      (trackId) =>
        `${trackId}:${(clipsByTrack[trackId] ?? [])
          .map((clip) =>
            [
              clip.id,
              clip.trackId,
              clip.waveformKey,
              clip.color ?? "",
              formatClipSignatureNumber(clip.timelineStartSeconds),
              formatClipSignatureNumber(clip.sourceStartSeconds),
              formatClipSignatureNumber(clip.sourceWindowDurationSeconds),
              formatClipSignatureNumber(clip.sourceDurationSeconds),
              formatClipSignatureNumber(clip.durationSeconds),
            ].join(":"),
          )
          .join("|")}`,
    )
    .join("#");
}

function buildWaveformCacheSignature(
  waveformCache: Record<string, WaveformSummaryDto>,
) {
  return Object.entries(waveformCache)
    .sort(([leftKey], [rightKey]) => leftKey.localeCompare(rightKey))
    .map(
      ([waveformKey, summary]) =>
        `${waveformKey}:${summary.version}:${summary.sampleRate}:${summary.lods
          .map((lod) => {
            const rawMin =
              lod.minPeaks?.[0]?.toFixed(4) ??
              lod.minPeaksBase64?.slice(0, 12) ??
              "0";
            const rawMax =
              lod.maxPeaks?.[0]?.toFixed(4) ??
              lod.maxPeaksBase64?.slice(0, 12) ??
              "0";
            return `${lod.resolutionFrames}:${lod.bucketCount}:${rawMin}:${rawMax}`;
          })
          .join(",")}`,
    )
    .join("|");
}

/**
 * Sustituye la marca arrastrada por su posición y carril de previsualización.
 * Con `copy` (Alt/Option) deja el original y añade la copia en esa posición.
 *
 * Se aplica al dibujar y no en props a propósito: la posición cambia en cada
 * `pointermove` y pasarla por React costaba un render del panel por frame
 * (144/s medidos, docs/plans/completed/ui-performance/state/01.md).
 *
 * Devuelve la MISMA lista cuando no hay arrastre, para no asignar por frame.
 */
export function applyMarkerMovePreview(
  markers: SectionMarkerSummary[],
  preview: MarkerMovePreview,
): SectionMarkerSummary[] {
  if (!preview) {
    return markers;
  }
  if (preview.group) {
    return applyGroupMovePreview(markers, preview, "section");
  }
  if (preview.copy) {
    const source = markers.find((marker) => marker.id === preview.markerId);
    if (!source) return markers;
    return withCopies(markers, [
      {
        ...source,
        id: copyPreviewId(source.id),
        startSeconds: preview.startSeconds,
        categoryOverride: preview.category,
      },
    ]);
  }
  return markers.map((marker) =>
    marker.id === preview.markerId
      ? {
          ...marker,
          startSeconds: preview.startSeconds,
          categoryOverride: preview.category,
        }
      : marker,
  );
}

/** Id de la copia previsualizada: no choca con el original ni con la seleccion. */
function copyPreviewId(id: string) {
  return `${id}::copy-preview`;
}

/** Originales intactos mas las copias, en orden de posicion como el modelo. */
function withCopies<T extends { startSeconds: number }>(markers: T[], copies: T[]): T[] {
  return [...markers, ...copies].sort((left, right) => left.startSeconds - right.startSeconds);
}

/**
 * Arrastre de GRUPO: desplaza lo mismo a cada marca de este tipo que este en
 * el grupo. Misma regla que arriba: sin grupo devuelve la MISMA lista.
 */
export function applyGroupMovePreview<T extends { id: string; startSeconds: number }>(
  markers: T[],
  preview: MarkerMovePreview,
  kind: RulerMarkerRef["kind"],
): T[] {
  const group = preview?.group;
  if (!group || group.deltaSeconds === 0) {
    return markers;
  }
  const ids = new Set(
    group.markers.filter((marker) => marker.kind === kind).map((marker) => marker.id),
  );
  if (ids.size === 0) {
    return markers;
  }
  if (preview.copy) {
    return withCopies(
      markers,
      markers
        .filter((marker) => ids.has(marker.id))
        .map((marker) => ({
          ...marker,
          id: copyPreviewId(marker.id),
          startSeconds: marker.startSeconds + group.deltaSeconds,
        })),
    );
  }
  return markers.map((marker) =>
    ids.has(marker.id)
      ? { ...marker, startSeconds: marker.startSeconds + group.deltaSeconds }
      : marker,
  );
}

export function TimelineRulerCanvas({
  width,
  height,
  trackHeight,
  cameraXRef,
  pixelsPerSecond,
  livePixelsPerSecondRef,
  timelineGrid: rawTimelineGrid,
  regions,
  markers,
  tempoMarkers,
  timeSignatureMarkers,
  selectedRegionId,
  selectedMarkerIds,
  pendingMarkerJump,
  pendingAutomationCue,
  activeVamp,
  playheadSecondsRef,
  playheadDragRef,
  markerMovePreviewRef,
  interactionContainerRef,
  canNativeZoom,
  navigationScheme,
  onNativeCameraXPreview,
  onNativeCameraXCommit,
  onNativeZoomPreview,
  onNativeZoomCommit,
  onNativeTrackHeightChange,
  children,
}: RulerCanvasProps) {
  const timelineGrid = useGridWithIntensity(rawTimelineGrid);
  useFrameGateWake();
  const baseCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const overlayContentRef = useRef<HTMLDivElement | null>(null);
  const snapshotRef = useRef({
    width,
    height,
    pixelsPerSecond,
    timelineGrid,
    regions,
    markers,
    tempoMarkers,
    timeSignatureMarkers,
    selectedRegionId,
    selectedMarkerIds,
    pendingMarkerJump,
    pendingAutomationCue,
    activeVamp,
    playheadDragRef,
    markerMovePreviewRef,
  });
  const sceneVersionRef = useRef(0);

  snapshotRef.current = {
    width,
    height,
    pixelsPerSecond,
    timelineGrid,
    regions,
    markers,
    tempoMarkers,
    timeSignatureMarkers,
    selectedRegionId,
    selectedMarkerIds,
    pendingMarkerJump,
    pendingAutomationCue,
    activeVamp,
    playheadDragRef,
    markerMovePreviewRef,
  };

  const regionsSignature = useMemo(
    () =>
      regions
        .map(
          (region) =>
            `${region.id}:${region.name}:${region.startSeconds}:${region.endSeconds}:${region.flowsIntoNext ? 1 : 0}:${region.crossfadeSeconds ?? 0}:${region.crossfadeShape ? `${region.crossfadeShape.curve}@${region.crossfadeShape.crossing}` : ""}:${region.warpEnabled ? 1 : 0}:${region.warpSourceBpm ?? 0}:${region.transposeSemitones}:${region.key ?? ""}:${(region.keyChanges ?? []).map((change) => `${change.startSeconds}=${change.key}`).join(",")}`,
        )
        .join("|"),
    [regions],
  );

  // Category is part of the signature because it picks the lane the flag is
  // painted in: dragging a marker between rows moves it without changing its
  // position, so keying on id+startSeconds alone left the canvas convinced
  // nothing had changed and the flag never repainted.
  const markersSignature = useMemo(
    () =>
      markers
        .map((m) => `${m.id}:${m.startSeconds}:${markerCategory(m)}`)
        .join("|"),
    [markers],
  );

  const selectedMarkersSignature = selectedMarkerIds.join("|");
  const tempoMarkersSignature = useMemo(
    () =>
      tempoMarkers.map((m) => `${m.id}:${m.startSeconds}:${m.bpm}`).join("|"),
    [tempoMarkers],
  );
  const timeSignatureMarkersSignature = useMemo(
    () =>
      timeSignatureMarkers
        .map((m) => `${m.id}:${m.startSeconds}:${m.signature}`)
        .join("|"),
    [timeSignatureMarkers],
  );
  const pendingJumpSignature = pendingMarkerJump
    ? `${pendingMarkerJump.targetMarkerId}:${pendingMarkerJump.executeAtSeconds}:${pendingMarkerJump.targetSeconds ?? ""}`
    : "";
  const pendingAutomationSignature = pendingAutomationCue
    ? `${pendingAutomationCue.cueId}:${pendingAutomationCue.executeAtSeconds}`
    : "";
  const activeVampSignature = activeVamp
    ? `${activeVamp.startSeconds}:${activeVamp.endSeconds}`
    : "";

  useEffect(() => {
    sceneVersionRef.current += 1;
  }, [
    height,
    regionsSignature,
    markersSignature,
    tempoMarkersSignature,
    timeSignatureMarkersSignature,
    pendingJumpSignature,
    pendingAutomationSignature,
    activeVampSignature,
    pixelsPerSecond,
    selectedRegionId,
    selectedMarkersSignature,
    timelineGrid,
    width,
  ]);

  // Espejo en refs de TODO lo que el gesto llama.
  //
  // Estas props llegan como funciones nuevas en cada render del panel de
  // transporte (son flechas escritas en el JSX), asi que un efecto que dependa
  // de ellas destruye y vuelve a crear el InputManager cada vez que el panel
  // repinta por cualquier motivo —una onda que termina de cargarse, un medidor—.
  // Si eso pasa a media pasada, el dedo sigue en la pantalla pero el gesto ya no
  // existe: el desplazamiento se para en seco hasta levantar el dedo y volver a
  // empezar. Por eso el efecto NO puede depender de ninguna de ellas.
  const gestureRef = useRef({
    onNativeCameraXPreview,
    onNativeCameraXCommit,
    onNativeZoomPreview,
    onNativeZoomCommit,
    onNativeTrackHeightChange,
  });
  gestureRef.current = {
    onNativeCameraXPreview,
    onNativeCameraXCommit,
    onNativeZoomPreview,
    onNativeZoomCommit,
    onNativeTrackHeightChange,
  };

  useEffect(() => {
    const container = interactionContainerRef.current;
    if (!container) {
      return;
    }

    const inputManager = new InputManager({
      container,
      getState: () => ({
        cameraX: cameraXRef.current,
        zoomLevel: livePixelsPerSecondRef.current / BASE_PIXELS_PER_SECOND,
        trackHeight,
        canZoom: canNativeZoom,
        navigationScheme,
      }),
      dragThresholdPx: 6,
      panCommitDelayMs: 100,
      zoomCommitDelayMs: 100,
      zoomMultiplier: 1.2,
      trackHeightStep: TRACK_HEIGHT_STEP,
      trackHeightMin: TRACK_HEIGHT_MIN,
      trackHeightMax: TRACK_HEIGHT_MAX,
      onPreviewCameraX: (cameraX) =>
        gestureRef.current.onNativeCameraXPreview(cameraX),
      onCommitCameraX: (cameraX) =>
        gestureRef.current.onNativeCameraXCommit(cameraX),
      onPreviewZoom: (zoomLevel, anchorViewportX) =>
        gestureRef.current.onNativeZoomPreview(zoomLevel, anchorViewportX),
      onCommitZoom: (view) => gestureRef.current.onNativeZoomCommit(view),
      onTrackHeightChange: (nextTrackHeight) =>
        gestureRef.current.onNativeTrackHeightChange(nextTrackHeight),
    });

    return () => {
      inputManager.destroy();
    };
  }, [
    canNativeZoom,
    cameraXRef,
    interactionContainerRef,
    livePixelsPerSecondRef,
    navigationScheme,
    trackHeight,
  ]);

  useEffect(() => {
    const baseCanvas = baseCanvasRef.current;
    const overlayCanvas = overlayCanvasRef.current;
    if (!baseCanvas || !overlayCanvas) {
      return;
    }

    let animationFrameId = 0;
    let lastBaseSceneVersion = -1;
    let lastBaseCameraX = Number.NaN;
    let lastBasePixelsPerSecond = Number.NaN;
    let lastBaseSubpixelOffsetX = Number.NaN;
    let lastFrameCameraX = Number.NaN;
    let lastOverlaySceneVersion = -1;
    let lastOverlayCameraX = Number.NaN;
    let lastOverlayPixelsPerSecond = Number.NaN;
    let lastOverlaySubpixelOffsetX = Number.NaN;
    let lastOverlayTransformCameraX = Number.NaN;
    let lastOverlayTransformScaleX = Number.NaN;
    let lastOverlayCurrentMarkerId: string | null = null;
    let lastOverlayMarkerPreviewKey = "";
    let lastOverlayPulseFrame = -1;
    let lastOverlayAutomationFeedbackVisible = false;

    const render = () => {
      const snapshot = snapshotRef.current;
      if (
        !isRenderableCanvasSize(snapshot.width) ||
        !isRenderableCanvasSize(snapshot.height)
      ) {
        animationFrameId = requestGatedFrame(render);
        return;
      }

      const cameraX = cameraXRef.current;
      const livePixelsPerSecond = livePixelsPerSecondRef.current;

      // Crisp-AND-smooth grid motion. Draw the base layer with an INTEGER
      // cameraX so every 1px grid line lands on a whole pixel (crisp, no
      // per-line antialiasing shimmer), then shift the whole canvas by the
      // sub-pixel remainder via a GPU-composited translateX. The compositor
      // slides the finished bitmap smoothly — like the waveform layer, which
      // moves cleanly — so we get neither the shimmer of a fractional draw nor
      // the 1px stepping of rounding in place. Redraw only when the integer
      // camera changes; between those the transform alone carries the motion.
      //
      // At rest the nudge is quantised to whole DEVICE pixels so the ruler
      // text stays sharp; while the camera moves it is exact, or the grid
      // steps again at DPR 1 (see canvasSubpixelOffsetX).
      const roundedCameraX = Math.round(cameraX);
      const subpixelOffsetX = canvasSubpixelOffsetX(
        cameraX,
        lastFrameCameraX,
        timelineCanvasPixelRatio(),
      );
      lastFrameCameraX = cameraX;

      try {
        if (
          lastBaseSceneVersion !== sceneVersionRef.current ||
          lastBaseCameraX !== roundedCameraX ||
          lastBasePixelsPerSecond !== livePixelsPerSecond ||
          // The song name pinned to the left edge is compensated for the
          // nudge (stickyOffsetX), so it must be redrawn whenever the nudge
          // changes or it shakes with the sub-pixel sawtooth.
          lastBaseSubpixelOffsetX !== subpixelOffsetX
        ) {
          const baseContext = setupCanvas(
            baseCanvas,
            snapshot.width,
            snapshot.height,
          );
          if (baseContext) {
            baseContext.clearRect(0, 0, snapshot.width, snapshot.height);
            drawRulerBackgroundLayer(baseContext, {
              width: snapshot.width,
              height: snapshot.height,
              cameraX: roundedCameraX,
              stickyOffsetX: subpixelOffsetX,
              pixelsPerSecond: livePixelsPerSecond,
              timelineGrid: snapshot.timelineGrid,
              regions: snapshot.regions,
              selectedRegionId: snapshot.selectedRegionId,
              activeVamp: snapshot.activeVamp,
            });
          }

          lastBaseSceneVersion = sceneVersionRef.current;
          lastBaseCameraX = roundedCameraX;
          lastBasePixelsPerSecond = livePixelsPerSecond;
          markFrameActivity();
        }

        // Apply the sub-pixel remainder as a compositor transform every frame
        // (cheap; only touches style when it actually changes).
        if (lastBaseSubpixelOffsetX !== subpixelOffsetX) {
          baseCanvas.style.transform = `translateX(${-subpixelOffsetX}px)`;
          lastBaseSubpixelOffsetX = subpixelOffsetX;
          markFrameActivity();
        }

        if (overlayContentRef.current) {
          const overlayScaleX =
            snapshot.pixelsPerSecond > 0
              ? livePixelsPerSecond / snapshot.pixelsPerSecond
              : 1;

          if (
            lastOverlayTransformCameraX !== cameraX ||
            lastOverlayTransformScaleX !== overlayScaleX
          ) {
            // Pan via a GPU-composited transform, not `left`. A fractional
            // `left` re-runs layout every frame and makes the ruler labels
            // shimmer; translateX is sub-pixel-smooth on the compositor, so the
            // camera can stay fractional (smooth motion at low zoom) without the
            // shimmer. translateX is applied before scaleX to match the old
            // `left` + `scaleX(origin 0 0)` composition.
            overlayContentRef.current.style.transform = `translateX(${-cameraX}px) scaleX(${overlayScaleX})`;
            overlayContentRef.current.style.transformOrigin = "0 0";
            // Mientras el zoom está sin confirmar, las zonas táctiles de ancho
            // fijo (banderas, tempo) se apartan por CSS en vez de contra-
            // escalarse: una variable heredada escrita aquí en cada cuadro
            // recalculaba el estilo de todos los hijos del overlay (ver
            // .is-zoom-preview en styles.css). La clase sólo cambia al empezar
            // y al acabar el gesto.
            overlayContentRef.current.classList.toggle(
              "is-zoom-preview",
              overlayScaleX !== 1,
            );
            lastOverlayTransformCameraX = cameraX;
            lastOverlayTransformScaleX = overlayScaleX;
            markFrameActivity();
          }
        }

        const overlayContext = setupCanvas(
          overlayCanvas,
          snapshot.width,
          snapshot.height,
        );
        if (overlayContext) {
          const playheadSeconds =
            snapshot.playheadDragRef.current?.currentSeconds ??
            playheadSecondsRef.current;
          const automationFeedbackVisible = Boolean(
            snapshot.pendingAutomationCue &&
              shouldShowAutomationJumpFeedback(
                playheadSeconds,
                snapshot.pendingAutomationCue.executeAtSeconds,
              ),
          );
          const pulseFrame =
            snapshot.pendingMarkerJump || automationFeedbackVisible
              ? Math.floor(performance.now() / 32)
              : 0;
          const currentMarkerId =
            snapshot.markers
              .filter((marker) => playheadSeconds >= marker.startSeconds)
              .at(-1)?.id ?? null;
          // Arrastre de marca en vuelo: se aplica AQUÍ, no en props, para que
          // seguir al puntero no cueste un render. Sólo se reconstruye la
          // lista mientras hay un arrastre, y sólo cuando el preview cambia.
          const markerPreview = snapshot.markerMovePreviewRef?.current ?? null;
          const markerPreviewKey = markerPreview
            ? `${markerPreview.markerId}:${markerPreview.startSeconds}:${markerPreview.category}:${markerPreview.group?.deltaSeconds ?? ""}:${markerPreview.copy ? 1 : 0}`
            : "";
          const shouldRedrawOverlay =
            lastOverlaySceneVersion !== sceneVersionRef.current ||
            lastOverlayCameraX !== roundedCameraX ||
            lastOverlayPixelsPerSecond !== livePixelsPerSecond ||
            lastOverlayCurrentMarkerId !== currentMarkerId ||
            lastOverlayMarkerPreviewKey !== markerPreviewKey ||
            lastOverlayAutomationFeedbackVisible !==
              automationFeedbackVisible ||
            lastOverlayPulseFrame !== pulseFrame;

          if (shouldRedrawOverlay) {
            overlayContext.clearRect(0, 0, snapshot.width, snapshot.height);

            const pulseAlpha = 0.72 + Math.sin(performance.now() / 160) * 0.18;
            // Same crisp-draw-at-integer-camera + sub-pixel transform as the
            // base layer, so the ruler marks stay pixel-crisp AND slide in
            // lockstep with the grid instead of stepping.
            drawRulerForegroundLayer(overlayContext, {
              width: snapshot.width,
              height: snapshot.height,
              cameraX: roundedCameraX,
              pixelsPerSecond: livePixelsPerSecond,
              playheadSeconds,
              markers: applyMarkerMovePreview(snapshot.markers, markerPreview),
              tempoMarkers: applyGroupMovePreview(
                snapshot.tempoMarkers,
                markerPreview,
                "tempo",
              ),
              timeSignatureMarkers: applyGroupMovePreview(
                snapshot.timeSignatureMarkers,
                markerPreview,
                "timeSignature",
              ),
              pendingMarkerJump: snapshot.pendingMarkerJump,
              pendingAutomationCue: snapshot.pendingAutomationCue,
              selectedMarkerIds: snapshot.selectedMarkerIds,
              currentMarkerId,
              pulseAlpha,
            });

            lastOverlaySceneVersion = sceneVersionRef.current;
            lastOverlayCameraX = roundedCameraX;
            lastOverlayPixelsPerSecond = livePixelsPerSecond;
            lastOverlayCurrentMarkerId = currentMarkerId;
            lastOverlayMarkerPreviewKey = markerPreviewKey;
            lastOverlayAutomationFeedbackVisible = automationFeedbackVisible;
            lastOverlayPulseFrame = pulseFrame;
            markFrameActivity();
          }

          if (lastOverlaySubpixelOffsetX !== subpixelOffsetX) {
            overlayCanvas.style.transform = `translateX(${-subpixelOffsetX}px)`;
            lastOverlaySubpixelOffsetX = subpixelOffsetX;
            markFrameActivity();
          }
        }
      } catch (error) {
        console.error("TimelineRulerCanvas render failed", error);
      }

      animationFrameId = requestGatedFrame(render);
    };

    animationFrameId = requestGatedFrame(render);

    return () => {
      cancelGatedFrame(animationFrameId);
    };
  }, [cameraXRef, livePixelsPerSecondRef, playheadSecondsRef]);

  return (
    <div
      className="lt-ruler-canvas-layer"
      style={{
        width: isRenderableCanvasSize(width) ? width : 1,
        height: isRenderableCanvasSize(height) ? height : 1,
      }}
    >
      <canvas
        className="lt-ruler-canvas"
        ref={baseCanvasRef}
        aria-hidden="true"
      />
      <canvas
        className="lt-ruler-canvas-overlay"
        ref={overlayCanvasRef}
        aria-hidden="true"
      />
      <div className="lt-ruler-overlay">
        <div
          ref={overlayContentRef}
          className="lt-ruler-overlay-content"
          style={{
            position: "absolute",
            inset: 0,
          }}
        >
          {children}
        </div>
      </div>
    </div>
  );
}

export function TimelineTrackCanvas({
  width,
  height,
  trackHeight,
  trackLayout,
  song,
  visibleTracks,
  clipsByTrack,
  waveformCache,
  cameraXRef,
  pixelsPerSecond,
  livePixelsPerSecondRef,
  scrollViewportRef,
  interactionContainerRef,
  rulerHeight,
  timelineGrid: rawTimelineGrid,
  selectedClipId,
  selectedClipIds,
  onTouchShouldEdit,
  onTouchTap,
  touchAreaSelect,
  clipPreviewSecondsRef,
  clipPreviewTrackIdRef,
  trackHeightForInput,
  canNativeZoom,
  navigationScheme,
  onNativeCameraXPreview,
  onNativeCameraXCommit,
  onNativeZoomPreview,
  onNativeZoomCommit,
  onNativeTrackHeightChange,
  onNativeTrackRowHeightStep,
}: TrackCanvasProps) {
  const timelineGrid = useGridWithIntensity(rawTimelineGrid);
  useFrameGateWake();
  const backgroundCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const tracksCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const foregroundCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const rendererRef = useRef<TimelineRenderer | null>(null);
  const snapshotRef = useRef<TrackSceneSnapshot>({
    width,
    height,
    trackHeight,
    trackLayout,
    song,
    visibleTracks,
    clipsByTrack,
    waveformCache,
    pixelsPerSecond,
    zoomLevel: livePixelsPerSecondRef.current,
    timelineGrid,
    selectedClipId,
    selectedClipIds,
    clipPreviewSecondsRef,
    clipPreviewTrackIdRef,
    cameraX: cameraXRef.current,
  });
  const trackStructureSignature = useMemo(
    () => buildTrackStructureSignature(song, visibleTracks),
    [song.tracks, visibleTracks],
  );
  const clipSceneSignature = useMemo(
    () => buildClipSceneSignature(clipsByTrack),
    [clipsByTrack],
  );
  const waveformCacheSignature = useMemo(
    () => buildWaveformCacheSignature(waveformCache),
    [waveformCache],
  );

  // Espejo en refs: el efecto que crea el InputManager no puede depender de
  // callbacks nuevos en cada render, o se recrearia el gesto a 60 fps.
  const onTouchShouldEditRef = useRef(onTouchShouldEdit);
  const onTouchTapRef = useRef(onTouchTap);
  onTouchShouldEditRef.current = onTouchShouldEdit;
  onTouchTapRef.current = onTouchTap;
  const touchAreaSelectRef = useRef(touchAreaSelect);
  touchAreaSelectRef.current = touchAreaSelect;
  // Espejo en refs de TODO lo que el gesto llama.
  //
  // Estas props llegan como funciones nuevas en cada render del panel de
  // transporte (son flechas escritas en el JSX), asi que un efecto que dependa
  // de ellas destruye y vuelve a crear el InputManager cada vez que el panel
  // repinta por cualquier motivo —una onda que termina de cargarse, un medidor—.
  // Si eso pasa a media pasada, el dedo sigue en la pantalla pero el gesto ya no
  // existe: el desplazamiento se para en seco hasta levantar el dedo y volver a
  // empezar. Por eso el efecto NO puede depender de ninguna de ellas.
  const gestureRef = useRef({
    onNativeCameraXPreview,
    onNativeCameraXCommit,
    onNativeZoomPreview,
    onNativeZoomCommit,
    onNativeTrackHeightChange,
    onNativeTrackRowHeightStep,
  });
  gestureRef.current = {
    onNativeCameraXPreview,
    onNativeCameraXCommit,
    onNativeZoomPreview,
    onNativeZoomCommit,
    onNativeTrackHeightChange,
    onNativeTrackRowHeightStep,
  };

  // El tope del desplazamiento sale del alto que ESTE componente pinta (regla +
  // escena), no de `scrollHeight`: ver timelineVerticalScroll. Las medidas se
  // leen por ref para que cambiar de zoom o anadir pistas no recree el gesto.
  const contentHeightRef = useRef(rulerHeight + height);
  contentHeightRef.current = rulerHeight + height;
  const touchVerticalScroller = useMemo(
    () =>
      createTimelineVerticalScroller(
        () => scrollViewportRef.current,
        () => contentHeightRef.current,
      ),
    [scrollViewportRef],
  );

  useEffect(() => {
    const container = interactionContainerRef.current;
    if (!container) {
      return;
    }

    const inputManager = new InputManager({
      container,
      getState: () => ({
        cameraX: cameraXRef.current,
        zoomLevel: livePixelsPerSecondRef.current / BASE_PIXELS_PER_SECOND,
        trackHeight: trackHeightForInput,
        canZoom: canNativeZoom,
        navigationScheme,
      }),
      dragThresholdPx: 6,
      panCommitDelayMs: 100,
      zoomCommitDelayMs: 100,
      zoomMultiplier: 1.2,
      trackHeightStep: TRACK_HEIGHT_STEP,
      trackHeightMin: TRACK_HEIGHT_MIN,
      trackHeightMax: TRACK_HEIGHT_MAX,
      onPreviewCameraX: (cameraX) =>
        gestureRef.current.onNativeCameraXPreview(cameraX),
      onCommitCameraX: (cameraX) =>
        gestureRef.current.onNativeCameraXCommit(cameraX),
      onPreviewZoom: (zoomLevel, anchorViewportX) =>
        gestureRef.current.onNativeZoomPreview(zoomLevel, anchorViewportX),
      onCommitZoom: (view) => gestureRef.current.onNativeZoomCommit(view),
      onTrackHeightChange: (nextTrackHeight) =>
        gestureRef.current.onNativeTrackHeightChange(nextTrackHeight),
      // Tablets may have a mouse or trackpad attached, but row-specific height
      // is intentionally a desktop-only editing affordance.
      onTrackRowHeightStep: isMobileApp
        ? undefined
        : (localY, deltaPx) =>
            gestureRef.current.onNativeTrackRowHeightStep(localY, deltaPx),
      onScrollVertical: (deltaY) => {
        const viewport = scrollViewportRef.current;
        if (!viewport) return;
        viewport.scrollTop += deltaY;
      },
      // Sin modo navegar/editar: un dedo siempre desplaza el lienzo. El gesto
      // solo se cede cuando cae sobre algo YA seleccionado, y un toque limpio
      // selecciona. Asi no se edita por accidente ni hay estado que recordar.
      mobileNavigation: isMobileApp ? {
        enabled: () => true,
        subscribe: () => () => {},
        shouldEdit: (clientX, clientY, target) =>
          onTouchShouldEditRef.current?.(clientX, clientY, target) ?? false,
        onTap: (clientX, clientY, target) =>
          onTouchTapRef.current?.(clientX, clientY, target),
        areaSelect: {
          active: () => touchAreaSelectRef.current?.active() ?? false,
          begin: (clientX, clientY) =>
            touchAreaSelectRef.current?.begin(clientX, clientY),
          update: (clientX, clientY) =>
            touchAreaSelectRef.current?.update(clientX, clientY),
          end: () => touchAreaSelectRef.current?.end(),
          cancel: () => touchAreaSelectRef.current?.cancel(),
        },
        // El dedo no puede pagar un reflujo por muestra: el gesto lleva su
        // propio objetivo de desplazamiento y solo ESCRIBE (ver
        // timelineVerticalScroll). La rueda se queda con el `+=` de arriba.
        onScrollVertical: (deltaY) => touchVerticalScroller.scrollBy(deltaY),
        onScrollVerticalSeed: () => touchVerticalScroller.seed(),
      } : undefined,
      getGestureBounds: () =>
        intersectVisibleBounds(container, scrollViewportRef.current),
    });

    return () => {
      inputManager.destroy();
    };
  }, [
    canNativeZoom,
    cameraXRef,
    interactionContainerRef,
    livePixelsPerSecondRef,
    navigationScheme,
    scrollViewportRef,
    touchVerticalScroller,
    trackHeightForInput,
  ]);

  snapshotRef.current = {
    width,
    height,
    trackHeight,
    trackLayout,
    song,
    visibleTracks,
    clipsByTrack,
    waveformCache,
    pixelsPerSecond,
    zoomLevel: livePixelsPerSecondRef.current,
    timelineGrid,
    selectedClipId,
    selectedClipIds,
    clipPreviewSecondsRef,
    clipPreviewTrackIdRef,
    cameraX: cameraXRef.current,
  };

  useEffect(() => {
    const backgroundCanvas = backgroundCanvasRef.current;
    const tracksCanvas = tracksCanvasRef.current;
    const foregroundCanvas = foregroundCanvasRef.current;
    if (!backgroundCanvas || !tracksCanvas || !foregroundCanvas) {
      return;
    }

    const backgroundContext = safeGetCanvasContext(backgroundCanvas);
    const tracksContext = safeGetCanvasContext(tracksCanvas);
    const foregroundContext = safeGetCanvasContext(foregroundCanvas);
    if (!backgroundContext || !tracksContext || !foregroundContext) {
      return;
    }

    const renderer = new TimelineRenderer(
      backgroundCanvas,
      backgroundContext,
      tracksCanvas,
      tracksContext,
      foregroundCanvas,
      foregroundContext,
      {
        getCameraState: () => ({
          cameraX: cameraXRef.current,
          zoomLevel: livePixelsPerSecondRef.current,
        }),
        getViewportMetrics: (): TimelineViewportMetrics => {
          const scrollViewport = scrollViewportRef.current;
          if (!scrollViewport) {
            return { scrollTop: 0, height: snapshotRef.current.height };
          }

          // The ruler row is sticky at the top of this same scroll viewport, so
          // the band of track lanes the user can actually see is the viewport
          // minus the ruler. Measuring the lane cell instead would report the
          // whole scene (it is CSS-stretched to its content once the tracks
          // overflow), which is exactly the full-height backing store this
          // slice exists to avoid.
          return {
            scrollTop: scrollViewport.scrollTop,
            height: timelineVisibleTrackHeight(
              scrollViewport.clientHeight,
              rulerHeight,
            ),
          };
        },
        renderBackground: (context, snapshot) => {
          drawTrackCanvasBackground(context, snapshot);
          drawGridLines(
            context,
            snapshot.timelineGrid,
            snapshot.width,
            snapshot.height,
            snapshot.cameraX,
            snapshot.zoomLevel,
          );
        },
        renderTracks: (context, snapshot, viewport) => {
          drawTrackClipsLayer(context, snapshot, viewport);
        },
        drainTileWork: () => {
          // Both run every frame: a video repaint request must not wait
          // behind a busy waveform tile queue.
          const drainedTiles = drainWaveformTileWork();
          const videoChanged = consumeVideoRepaint();
          const fadesChanged = consumeClipFadeRepaint();
          const trimChanged = consumeClipTrimRepaint();
          const volumeChanged = consumeClipVolumeRepaint();
          return drainedTiles || videoChanged || fadesChanged || trimChanged || volumeChanged;
        },
      },
    );
    rendererRef.current = renderer;
    renderer.updateState(snapshotRef.current);

    return () => {
      renderer.destroy();
      if (rendererRef.current === renderer) {
        rendererRef.current = null;
      }
    };
  }, [rulerHeight, scrollViewportRef]);

  useEffect(() => {
    snapshotRef.current = {
      ...snapshotRef.current,
      width,
      height,
      trackHeight,
      song,
      visibleTracks,
      clipsByTrack,
      waveformCache,
      pixelsPerSecond,
      timelineGrid,
      selectedClipId,
      selectedClipIds,
      clipPreviewSecondsRef,
      clipPreviewTrackIdRef,
    };
    rendererRef.current?.updateState(snapshotRef.current);
  }, [
    clipPreviewSecondsRef,
    clipPreviewTrackIdRef,
    clipSceneSignature,
    height,
    pixelsPerSecond,
    selectedClipId,
    selectedClipIds,
    song,
    timelineGrid,
    trackHeight,
    trackStructureSignature,
    visibleTracks,
    waveformCache,
    waveformCacheSignature,
    width,
    clipsByTrack,
  ]);

  return (
    <div className="lt-track-canvas-layer" style={{ width, height }}>
      <canvas
        className="lt-track-canvas-background"
        ref={backgroundCanvasRef}
        aria-hidden="true"
      />
      <canvas
        className="lt-track-canvas"
        ref={tracksCanvasRef}
        aria-hidden="true"
      />
      <canvas
        className="lt-track-canvas-overlay"
        ref={foregroundCanvasRef}
        aria-hidden="true"
      />
    </div>
  );
}
