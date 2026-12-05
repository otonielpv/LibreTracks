import type { ClipSummary, SongRegionSummary, TransportSnapshot } from "@libretracks/shared/models";
import {
  clientXToLocalX,
  clientYToLocalY,
  getElementScaleX,
  secondsToScreenX,
} from "@libretracks/shared/timelineMath";

import { updateClipWindow } from "../desktopApi";
import { resolveClipTrim, type ClipWindow } from "../setlist/lanes/laneGestures";

/**
 * Recortar un clip en la vista DAW arrastrando su borde izquierdo o derecho,
 * como en los carriles de la vista Setlist (misma regla, `resolveClipTrim`, y
 * mismo comando, `update_clip_window`). Para quitar un compás de más o
 * ajustar una pista que no viene alineada.
 *
 * Mismo patrón que los tiradores de fundido (`clipFades/clipFadeDrag`): la
 * vista previa vive en estado de módulo y el canvas la pinta sin re-render de
 * React; al soltar se manda UN comando. Los tiradores de fundido están en la
 * franja de arriba del clip y se prueban antes: el borde se coge por debajo.
 */

/** Cuántos px a cada lado del borde lo cogen (ratón / dedo). */
export const TRIM_EDGE_SLOP_PX = 6;
export const TRIM_EDGE_SLOP_TOUCH_PX = 18;
/** La franja de arriba es de los tiradores de fundido. */
export const TRIM_TOP_BAND_PX = 14;
/** En clips más estrechos que esto el borde no se coge (se movería el clip). */
export const TRIM_MIN_CLIP_WIDTH_PX = 18;
const DRAG_THRESHOLD_PX = 2;

// ── Vista previa (estado de módulo, como clipFadeCanvasState) ─────────────
const previews = new Map<string, ClipWindow>();
let repaintRequested = false;

export function setClipTrimPreview(clipId: string, window: ClipWindow | null) {
  if (window) previews.set(clipId, window);
  else previews.delete(clipId);
  repaintRequested = true;
}

/** El clip como se está recortando ahora, o el de siempre. Lo usa el dibujo. */
export function clipWithTrimPreview<T extends ClipSummary>(clip: T): T {
  const window = previews.get(clip.id);
  if (!window) return clip;
  return {
    ...clip,
    timelineStartSeconds: window.timelineStartSeconds,
    sourceStartSeconds: window.sourceStartSeconds,
    durationSeconds: window.durationSeconds,
    sourceWindowDurationSeconds: window.durationSeconds,
    // Los trozos de automatización de tempo son del clip sin recortar.
    warpPieces: undefined,
  };
}

/** Un tramo de onda que pintar mientras se recorta: `clip` ocupa
 * [left, left + width) en pantalla y sólo se ve en [fromX, toX). */
export type TrimWaveformSpan<T> = {
  clip: T;
  left: number;
  width: number;
  fromX: number;
  toX: number;
};

/**
 * Cómo pintar la onda de un clip que se está recortando, o null si no se
 * recorta.
 *
 * La caché de tiles usa el inicio en la fuente y la duración del clip en su
 * clave. Pintar el clip recortado tal cual estrenaba una clave por cada píxel
 * de arrastre, sin tiles ni vecinos, y lo que se veía era el boceto barato de
 * carga fría (los «rombos»). En vez de eso:
 *  - dentro de los límites del clip guardado, sus propios tiles (ya están);
 *  - lo que se alarga, tiles del archivo ENTERO, cuya clave no cambia en todo
 *    el arrastre: se rasterizan una vez y se reutilizan.
 * El clip guardado con estiramiento o automatización de tempo no casa con la
 * vista previa (que es 1:1), así que entonces todo sale del archivo entero.
 */
export function trimPreviewWaveformSpans<T extends ClipSummary>(
  stored: T,
  preview: T,
  previewLeft: number,
  pixelsPerSecond: number,
): TrimWaveformSpan<T>[] | null {
  if (stored === preview || pixelsPerSecond <= 0) return null;
  const previewRight = previewLeft + preview.durationSeconds * pixelsPerSecond;
  const sourceDuration = preview.sourceDurationSeconds;
  const full: TrimWaveformSpan<T> = {
    clip: {
      ...preview,
      timelineStartSeconds: preview.timelineStartSeconds - preview.sourceStartSeconds,
      sourceStartSeconds: 0,
      durationSeconds: sourceDuration,
      sourceWindowDurationSeconds: sourceDuration,
    },
    left: previewLeft - preview.sourceStartSeconds * pixelsPerSecond,
    width: sourceDuration * pixelsPerSecond,
    fromX: previewLeft,
    toX: previewRight,
  };
  const storedWindow = stored.sourceWindowDurationSeconds ?? stored.durationSeconds;
  const storedIsOneToOne =
    !stored.warpPieces?.length && Math.abs(storedWindow - stored.durationSeconds) < 1e-6;
  if (!storedIsOneToOne) return [full];

  const storedLeft =
    previewLeft + (stored.timelineStartSeconds - preview.timelineStartSeconds) * pixelsPerSecond;
  const storedWidth = stored.durationSeconds * pixelsPerSecond;
  // Las juntas en píxel entero: un recorte fraccionario se suaviza y dejaría
  // una línea tenue donde se tocan los dos tramos.
  const seamLeft = Math.round(storedLeft);
  const seamRight = Math.round(storedLeft + storedWidth);
  const spans: TrimWaveformSpan<T>[] = [];
  const push = (span: TrimWaveformSpan<T>, fromX: number, toX: number) => {
    if (toX - fromX > 0) spans.push({ ...span, fromX, toX });
  };
  push(full, previewLeft, Math.min(previewRight, seamLeft));
  push(
    { clip: stored, left: storedLeft, width: storedWidth, fromX: 0, toX: 0 },
    Math.max(previewLeft, seamLeft),
    Math.min(previewRight, seamRight),
  );
  push(full, Math.max(previewLeft, seamRight), previewRight);
  return spans;
}

/** True una vez por repintado pedido. Va al hook de trabajo del canvas. */
export function consumeClipTrimRepaint(): boolean {
  const requested = repaintRequested;
  repaintRequested = false;
  return requested;
}

export type ClipTrimEdge = "start" | "end";
export type ClipTrimHit = { clip: ClipSummary; edge: ClipTrimEdge };

/** El borde de clip bajo un punto del carril (px CSS del carril), si lo hay. */
export function hitClipTrimEdge(
  clips: ClipSummary[],
  localX: number,
  localY: number,
  cameraX: number,
  pixelsPerSecond: number,
  slop = TRIM_EDGE_SLOP_PX,
): ClipTrimHit | null {
  if (pixelsPerSecond <= 0 || localY < TRIM_TOP_BAND_PX) return null;
  let best: (ClipTrimHit & { distance: number }) | null = null;
  for (const clip of clips) {
    if ((clip as { isPending?: boolean }).isPending) continue;
    const left = secondsToScreenX(clip.timelineStartSeconds, cameraX, pixelsPerSecond);
    const width = clip.durationSeconds * pixelsPerSecond;
    if (width < TRIM_MIN_CLIP_WIDTH_PX) continue;
    for (const [edge, x] of [["start", left], ["end", left + width]] as const) {
      const distance = Math.abs(localX - x);
      if (distance <= slop && (!best || distance < best.distance)) {
        best = { clip, edge, distance };
      }
    }
  }
  return best ? { clip: best.clip, edge: best.edge } : null;
}

/** El cursor para un borde bajo el ratón («» si no hay ninguno). */
export function clipTrimCursorAt(
  event: { clientX: number; clientY: number },
  lane: HTMLElement,
  clips: ClipSummary[],
  cameraX: number,
  pixelsPerSecond: number,
): string {
  const bounds = lane.getBoundingClientRect();
  const hit = hitClipTrimEdge(
    clips,
    clientXToLocalX(event.clientX, bounds, lane.offsetWidth),
    clientYToLocalY(event.clientY, bounds, lane.offsetHeight),
    cameraX,
    pixelsPerSecond,
  );
  return hit ? "col-resize" : "";
}

export type ClipTrimDragDeps = {
  getCameraX: () => number;
  getPixelsPerSecond: () => number;
  /** Las canciones: un clip no puede salir de la suya. */
  getRegions: () => SongRegionSummary[];
  /** Ajuste a la cuadrícula (con Snap encendido y sin Mayúsculas). */
  snapSeconds: (seconds: number, allowSnap: boolean) => number;
  runAction: (action: () => Promise<void>) => Promise<unknown>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  /** Sobrescribible en pruebas. */
  updateWindow?: typeof updateClipWindow;
  target?: Pick<Window, "addEventListener" | "removeEventListener">;
};

type DragState = {
  clip: ClipSummary;
  edge: ClipTrimEdge;
  region: Pick<SongRegionSummary, "startSeconds" | "endSeconds">;
  startClientX: number;
  scaleX: number;
  moved: boolean;
  window: ClipWindow | null;
};

/** La canción que contiene el clip; sin canción, todo el timeline. */
function regionOf(clip: ClipSummary, regions: SongRegionSummary[]) {
  const middle = clip.timelineStartSeconds + clip.durationSeconds / 2;
  return (
    regions.find((region) => middle >= region.startSeconds && middle < region.endSeconds) ?? {
      startSeconds: 0,
      endSeconds: Number.POSITIVE_INFINITY,
    }
  );
}

export function createClipTrimDrag(deps: ClipTrimDragDeps) {
  const updateWindow = deps.updateWindow ?? updateClipWindow;
  const target = deps.target ?? window;
  let drag: DragState | null = null;

  const onMove = (event: PointerEvent | MouseEvent) => {
    if (!drag) return;
    const dx = (event.clientX - drag.startClientX) / drag.scaleX;
    if (!drag.moved && Math.abs(dx) < DRAG_THRESHOLD_PX) return;
    drag.moved = true;
    const pps = deps.getPixelsPerSecond();
    if (pps <= 0) return;
    const { clip, edge } = drag;
    const original = edge === "start" ? clip.timelineStartSeconds : clip.timelineStartSeconds + clip.durationSeconds;
    // Se ajusta el BORDE a la cuadrícula, no el desplazamiento.
    const snapped = deps.snapSeconds(original + dx / pps, !event.shiftKey);
    drag.window = resolveClipTrim(clip, edge, snapped - original, drag.region);
    setClipTrimPreview(clip.id, drag.window);
  };

  const finish = (commit: boolean) => {
    const ended = drag;
    drag = null;
    target.removeEventListener("pointermove", onMove as EventListener);
    target.removeEventListener("pointerup", onUp as EventListener);
    target.removeEventListener("pointercancel", onCancel as EventListener);
    if (!ended) return;
    const window = ended.window;
    const unchanged =
      !window ||
      (Math.abs(window.timelineStartSeconds - ended.clip.timelineStartSeconds) < 1e-6 &&
        Math.abs(window.durationSeconds - ended.clip.durationSeconds) < 1e-6);
    if (!commit || !ended.moved || unchanged) {
      setClipTrimPreview(ended.clip.id, null);
      return;
    }
    void deps
      .runAction(async () => {
        deps.applyPlaybackSnapshot(
          await updateWindow(
            ended.clip.id,
            window.timelineStartSeconds,
            window.sourceStartSeconds,
            window.durationSeconds,
          ),
        );
      })
      .finally(() => setClipTrimPreview(ended.clip.id, null));
  };

  const onUp = () => finish(true);
  const onCancel = () => finish(false);

  /** Empieza a recortar si la pulsación cae en un borde. Devuelve true si lo
   * hizo, para que el carril no empiece a mover el clip. */
  const tryBegin = (
    event: { clientX: number; clientY: number; preventDefault: () => void; pointerType?: string },
    lane: HTMLElement,
    clips: ClipSummary[],
  ): boolean => {
    if (drag) finish(false);
    const bounds = lane.getBoundingClientRect();
    const hit = hitClipTrimEdge(
      clips,
      clientXToLocalX(event.clientX, bounds, lane.offsetWidth),
      clientYToLocalY(event.clientY, bounds, lane.offsetHeight),
      deps.getCameraX(),
      deps.getPixelsPerSecond(),
      event.pointerType === "touch" ? TRIM_EDGE_SLOP_TOUCH_PX : TRIM_EDGE_SLOP_PX,
    );
    if (!hit) return false;
    event.preventDefault();
    drag = {
      clip: hit.clip,
      edge: hit.edge,
      region: regionOf(hit.clip, deps.getRegions()),
      startClientX: event.clientX,
      scaleX: getElementScaleX(bounds, lane.offsetWidth) || 1,
      moved: false,
      window: null,
    };
    target.addEventListener("pointermove", onMove as EventListener);
    target.addEventListener("pointerup", onUp as EventListener);
    target.addEventListener("pointercancel", onCancel as EventListener);
    return true;
  };

  return { tryBegin, cancel: () => finish(false), isDragging: () => drag !== null };
}

export type ClipTrimDrag = ReturnType<typeof createClipTrimDrag>;
